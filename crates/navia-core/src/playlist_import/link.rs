//! reading a pasted playlist link: which service, and the playlist's id.

use std::time::Duration;

use super::{ImportError, Service};
use crate::client::user_agent;

/// what a pasted text points at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Link {
    Playlist { service: Service, id: String },
    /// someone's profile, to list their public playlists.
    Profile { service: Service, id: String },
    /// a short link, read once it redirects to the full one.
    Short { service: Service, url: url::Url },
}

impl Link {
    pub fn service(&self) -> Service {
        match self {
            Link::Playlist { service, .. } | Link::Profile { service, .. } | Link::Short { service, .. } => *service,
        }
    }

    /// whether it points at someone's profile rather than a playlist. a short link counts as a playlist until read.
    pub fn is_profile(&self) -> bool {
        matches!(self, Link::Profile { .. })
    }
}

/// what a link points at once a short link is followed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Resolved {
    Playlist { service: Service, id: String },
    Profile { service: Service, id: String },
}

/// reads a pasted link, following a short link to its full form.
pub async fn resolve(text: &str) -> Result<Resolved, ImportError> {
    match parse(text)? {
        Link::Playlist { service, id } => Ok(Resolved::Playlist { service, id }),
        Link::Profile { service, id } => Ok(Resolved::Profile { service, id }),
        Link::Short { service, url } => follow(&url, service).await,
    }
}

const SHORT_TIMEOUT: Duration = Duration::from_secs(8);
const MAX_REDIRECTS: usize = 5;

/// a Deezer or Spotify playlist link, a short link, a `spotify:playlist:` URI, or a bare Deezer id.
pub fn parse(text: &str) -> Result<Link, ImportError> {
    let raw = text.trim();
    if raw.is_empty() {
        return Err(ImportError::BadLink);
    }
    if !raw.is_empty() && raw.len() <= 20 && raw.bytes().all(|b| b.is_ascii_digit()) {
        return Ok(Link::Playlist { service: Service::Deezer, id: raw.trim_start_matches('0').to_string() }).and_then(non_zero);
    }
    if let Some(id) = raw.strip_prefix("spotify:playlist:").or_else(|| raw.strip_prefix("spotify:user:").and_then(|r| r.split_once(":playlist:").map(|(_, id)| id))) {
        return spotify_id(id).map(|id| Link::Playlist { service: Service::Spotify, id });
    }
    if let Some(user) = raw.strip_prefix("spotify:user:") {
        return user_id(user).map(|id| Link::Profile { service: Service::Spotify, id });
    }
    let with_scheme = if raw.contains("://") { raw.to_string() } else { format!("https://{raw}") };
    let url = url::Url::parse(&with_scheme).map_err(|_| ImportError::BadLink)?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(ImportError::BadLink);
    }
    read_url(&url)
}

fn non_zero(link: Link) -> Result<Link, ImportError> {
    match &link {
        Link::Playlist { id, .. } if id.is_empty() => Err(ImportError::BadLink),
        _ => Ok(link),
    }
}

fn host(url: &url::Url) -> String {
    url.host_str().unwrap_or_default().trim_start_matches("www.").to_ascii_lowercase()
}

/// a full link's playlist, or a short link to follow.
pub(crate) fn read_url(url: &url::Url) -> Result<Link, ImportError> {
    let host = host(url);
    let segments: Vec<&str> = url.path_segments().map(|s| s.filter(|p| !p.is_empty()).collect()).unwrap_or_default();
    match host.as_str() {
        "deezer.com" => {
            // /playlist/<id>, or with a language first: /en/playlist/<id>.
            let at = segments.iter().position(|s| s.eq_ignore_ascii_case("playlist")).filter(|at| *at <= 1).ok_or(ImportError::BadLink)?;
            let id = segments.get(at + 1).filter(|_| segments.len() == at + 2).ok_or(ImportError::BadLink)?;
            if id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit()) {
                return Err(ImportError::BadLink);
            }
            non_zero(Link::Playlist { service: Service::Deezer, id: id.trim_start_matches('0').to_string() })
        }
        "deezer.page.link" | "link.deezer.com" if !segments.is_empty() => Ok(Link::Short { service: Service::Deezer, url: url.clone() }),
        "open.spotify.com" | "play.spotify.com" => {
            // /playlist/<id>, /embed/playlist/<id>, /intl-de/playlist/<id>, /user/<name>/playlist/<id>, /user/<name> is a profile.
            if let Some(id) = segments.iter().position(|s| s.eq_ignore_ascii_case("playlist")).and_then(|at| segments.get(at + 1).copied()) {
                return spotify_id(id).map(|id| Link::Playlist { service: Service::Spotify, id });
            }
            let at = segments.iter().position(|s| s.eq_ignore_ascii_case("user")).ok_or(ImportError::BadLink)?;
            match &segments[at + 1..] {
                [user] => user_id(user).map(|id| Link::Profile { service: Service::Spotify, id }),
                _ => Err(ImportError::BadLink),
            }
        }
        "spotify.link" | "spotify.app.link" if !segments.is_empty() => Ok(Link::Short { service: Service::Spotify, url: url.clone() }),
        _ => Err(ImportError::BadLink),
    }
}

/// Spotify ids are 22 base-62 characters.
fn spotify_id(id: &str) -> Result<String, ImportError> {
    let id = id.split(['?', '#', '/']).next().unwrap_or_default();
    if id.len() == 22 && id.bytes().all(|b| b.is_ascii_alphanumeric()) { Ok(id.to_string()) } else { Err(ImportError::BadLink) }
}

/// a Spotify user name or id as it appears in a link: letters, digits, `.`, `_`, `-`, or escapes.
fn user_id(id: &str) -> Result<String, ImportError> {
    let id = id.split(['?', '#', '/']).next().unwrap_or_default();
    let ok = !id.is_empty() && id.len() <= 128 && id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'%'));
    if ok { Ok(id.to_string()) } else { Err(ImportError::BadLink) }
}

/// follows a short link's redirects until one names a playlist, without opening the page itself.
pub(crate) async fn follow(url: &url::Url, service: Service) -> Result<Resolved, ImportError> {
    let http = reqwest::Client::builder().user_agent(user_agent()).redirect(reqwest::redirect::Policy::none()).timeout(SHORT_TIMEOUT).build().map_err(|e| ImportError::Connection(e.to_string()))?;
    let mut at = url.clone();
    for _ in 0..MAX_REDIRECTS {
        let response = http.get(at.clone()).send().await.map_err(|e| ImportError::Connection(e.without_url().to_string()))?;
        if !response.status().is_redirection() {
            return Err(ImportError::NotFound);
        }
        let location = response.headers().get(reqwest::header::LOCATION).and_then(|l| l.to_str().ok()).ok_or(ImportError::NotFound)?;
        let next = at.join(location).map_err(|_| ImportError::NotFound)?;
        match read_url(&next) {
            Ok(Link::Playlist { service: found, id }) if found == service => return Ok(Resolved::Playlist { service: found, id }),
            Ok(Link::Profile { service: found, id }) if found == service => return Ok(Resolved::Profile { service: found, id }),
            Ok(Link::Short { .. }) => at = next,
            // a redirect to a home or error page: the link is gone.
            _ if host(&next) != host(&at) => return Err(ImportError::NotFound),
            _ => at = next,
        }
    }
    Err(ImportError::NotFound)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(text: &str) -> Option<(Service, String)> {
        match parse(text) {
            Ok(Link::Playlist { service, id }) => Some((service, id)),
            _ => None,
        }
    }

    #[test]
    fn deezer_links() {
        let want = Some((Service::Deezer, "867825522".to_string()));
        for text in [
            "https://www.deezer.com/playlist/867825522",
            "https://www.deezer.com/en/playlist/867825522",
            "https://www.deezer.com/pt-br/playlist/867825522?utm_source=deezer",
            "deezer.com/playlist/867825522",
            "  www.deezer.com/fr/playlist/867825522/  ",
            "http://deezer.com/playlist/867825522#top",
            "867825522",
        ] {
            assert_eq!(id(text), want, "{text}");
        }
        for text in ["https://www.deezer.com/album/116670", "https://www.deezer.com/playlist/abc", "https://www.deezer.com/playlist/", "deezer.com/en/playlist/1/tracks", "https://example.com/playlist/867825522", "0", "", "ftp://deezer.com/playlist/1", "not a link"] {
            assert_eq!(parse(text).err(), Some(ImportError::BadLink), "{text}");
        }
        assert!(matches!(parse("https://deezer.page.link/AbCdEf"), Ok(Link::Short { service: Service::Deezer, .. })));
        assert!(matches!(parse("link.deezer.com/s/30pbVQ6cnu7"), Ok(Link::Short { service: Service::Deezer, .. })));
        assert_eq!(parse("https://deezer.page.link/").err(), Some(ImportError::BadLink));
    }

    #[test]
    fn spotify_links() {
        let want = Some((Service::Spotify, "37i9dQZF1DXb57FjYWz00c".to_string()));
        for text in [
            "https://open.spotify.com/playlist/37i9dQZF1DXb57FjYWz00c",
            "https://open.spotify.com/playlist/37i9dQZF1DXb57FjYWz00c?si=abc123&pi=x",
            "open.spotify.com/intl-de/playlist/37i9dQZF1DXb57FjYWz00c",
            "https://open.spotify.com/embed/playlist/37i9dQZF1DXb57FjYWz00c",
            "https://open.spotify.com/user/spotify/playlist/37i9dQZF1DXb57FjYWz00c",
            "spotify:playlist:37i9dQZF1DXb57FjYWz00c",
            "spotify:user:spotify:playlist:37i9dQZF1DXb57FjYWz00c",
        ] {
            assert_eq!(id(text), want, "{text}");
        }
        let profile = |text: &str| match parse(text) {
            Ok(Link::Profile { service: Service::Spotify, id }) => Some(id),
            _ => None,
        };
        assert_eq!(profile("https://open.spotify.com/user/spotify?si=x").as_deref(), Some("spotify"));
        assert_eq!(profile("open.spotify.com/intl-fr/user/31qz5kxw7ru2dn4oyna3vhtmwe7a").as_deref(), Some("31qz5kxw7ru2dn4oyna3vhtmwe7a"));
        assert_eq!(profile("spotify:user:some.one_2").as_deref(), Some("some.one_2"));
        assert_eq!(parse("https://open.spotify.com/user/a/b").err(), Some(ImportError::BadLink));
        assert_eq!(parse("https://open.spotify.com/user/bad!name").err(), Some(ImportError::BadLink));
        for text in ["https://open.spotify.com/album/37i9dQZF1DXb57FjYWz00c", "https://open.spotify.com/playlist/short", "spotify:playlist:", "spotify:track:37i9dQZF1DXb57FjYWz00c"] {
            assert_eq!(parse(text).err(), Some(ImportError::BadLink), "{text}");
        }
        assert!(matches!(parse("https://spotify.link/AbCdEfGh"), Ok(Link::Short { service: Service::Spotify, .. })));
    }

    #[tokio::test]
    async fn short_links_follow_redirects_to_the_playlist() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let server = MockServer::start().await;
        Mock::given(method("GET")).and(path("/hop")).respond_with(ResponseTemplate::new(302).insert_header("location", "/s/final")).mount(&server).await;
        Mock::given(method("GET")).and(path("/s/final")).respond_with(ResponseTemplate::new(301).insert_header("location", "https://www.deezer.com/fr/playlist/867825522?utm=1")).mount(&server).await;
        Mock::given(method("GET")).and(path("/gone")).respond_with(ResponseTemplate::new(302).insert_header("location", "https://www.deezer.com/deezer-links-404")).mount(&server).await;
        Mock::given(method("GET")).and(path("/missing")).respond_with(ResponseTemplate::new(404)).mount(&server).await;
        let at = |p: &str| url::Url::parse(&format!("{}{p}", server.uri())).unwrap();
        assert_eq!(follow(&at("/hop"), Service::Deezer).await, Ok(Resolved::Playlist { service: Service::Deezer, id: "867825522".to_string() }));
        assert_eq!(follow(&at("/gone"), Service::Deezer).await, Err(ImportError::NotFound));
        assert_eq!(follow(&at("/missing"), Service::Deezer).await, Err(ImportError::NotFound));
        assert_eq!(follow(&at("/s/final"), Service::Spotify).await, Err(ImportError::NotFound), "a Spotify short link landing on Deezer");
        // the playlist page itself is never opened.
        let asked: Vec<String> = server.received_requests().await.unwrap().iter().map(|r| r.url.path().to_string()).collect();
        assert!(!asked.iter().any(|p| p.contains("playlist")), "{asked:?}");
    }
}
