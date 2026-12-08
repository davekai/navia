
use std::sync::Arc;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::Mutex;
use tokio::time::Instant;

use crate::audio::airplay::SecretStore;
use crate::client::user_agent;

pub const DESKTOP_CLIENT_ID: &str = "65b708073fc0480ea92a077233ca87bd";
pub const ACCOUNTS: &str = "https://accounts.spotify.com";
pub const REDIRECT_PORT: u16 = 8898;
pub const SCOPES: &[&str] = &["playlist-read-private", "playlist-read-collaborative", "playlist-modify-private", "playlist-modify-public", "user-library-read"];
/// where builds before per-account connections kept the one refresh token.
pub const REFRESH_KEY: &str = "spotify-refresh-token";
const SIGN_IN_WAIT: Duration = Duration::from_secs(300);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
const RENEW_MARGIN: Duration = Duration::from_secs(60);
const RESULT_PAGE: &str = include_str!("spotify_connect_page.html");

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ConnectError {
    #[error("signing in was canceled or refused: {0}")]
    Refused(String),
    #[error("the sign-in didn't come back in time")]
    TimedOut,
    #[error("couldn't listen for the sign-in on 127.0.0.1:{0}")]
    Port(u16),
    #[error("not signed in to Spotify")]
    SignedOut,
    #[error("couldn't reach Spotify: {0}")]
    Connection(String),
    #[error("Spotify answered HTTP {0}")]
    Http(u16),
    #[error("Spotify asked to wait {0} s")]
    Busy(u64),
}

pub struct Pkce {
    verifier: String,
    pub challenge: String,
}

impl std::fmt::Debug for Pkce {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Pkce(..)")
    }
}

impl Pkce {
    pub fn new() -> Self {
        let bytes: [u8; 48] = rand::random();
        Self::from_verifier(URL_SAFE_NO_PAD.encode(bytes))
    }

    fn from_verifier(verifier: String) -> Self {
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
        Self { verifier, challenge }
    }
}

impl Default for Pkce {
    fn default() -> Self {
        Self::new()
    }
}

pub fn redirect_uri(port: u16) -> String {
    format!("http://127.0.0.1:{port}/login")
}

pub fn authorize_url(accounts: &str, port: u16, pkce: &Pkce, state: &str) -> String {
    let mut url = url::Url::parse(&format!("{accounts}/authorize")).expect("accounts address");
    url.query_pairs_mut()
        .append_pair("client_id", DESKTOP_CLIENT_ID)
        .append_pair("response_type", "code")
        .append_pair("redirect_uri", &redirect_uri(port))
        .append_pair("scope", &SCOPES.join(" "))
        .append_pair("code_challenge_method", "S256")
        .append_pair("code_challenge", &pkce.challenge)
        .append_pair("state", state);
    url.to_string()
}

pub async fn wait_for_code(listener: tokio::net::TcpListener, state: &str) -> Result<String, ConnectError> {
    let wait = async {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                tokio::time::sleep(Duration::from_millis(50)).await;
                continue;
            };
            let mut buf = vec![0u8; 8192];
            let n = match tokio::time::timeout(Duration::from_secs(5), socket.read(&mut buf)).await {
                Ok(Ok(n)) => n,
                _ => continue,
            };
            let head = String::from_utf8_lossy(&buf[..n]);
            let Some(target) = head.lines().next().and_then(|l| l.split(' ').nth(1)) else { continue };
            let Ok(url) = url::Url::parse(&format!("http://127.0.0.1{target}")) else { continue };
            if url.path() != "/login" {
                let _ = socket.write_all(b"HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\nconnection: close\r\n\r\n").await;
                continue;
            }
            let get = |k: &str| url.query_pairs().find(|(name, _)| name == k).map(|(_, v)| v.into_owned());
            let answer = if get("state").as_deref() != Some(state) {
                Err(ConnectError::Refused("the answer didn't match this sign-in".into()))
            } else if let Some(code) = get("code") {
                Ok(code)
            } else {
                Err(ConnectError::Refused(match get("error").as_deref() {
                    Some("access_denied") => "access was denied".into(),
                    Some(e) => e.chars().take(60).collect(),
                    None => "no sign-in code came back".into(),
                }))
            };
            let page = result_page(&answer);
            let reply = format!("HTTP/1.1 200 OK\r\ncontent-type: text/html; charset=utf-8\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{page}", page.len());
            let _ = socket.write_all(reply.as_bytes()).await;
            let _ = socket.shutdown().await;
            return answer;
        }
    };
    tokio::time::timeout(SIGN_IN_WAIT, wait).await.map_err(|_| ConnectError::TimedOut)?
}

fn result_page(answer: &Result<String, ConnectError>) -> String {
    let heading = match answer {
        Ok(_) => "Connected to Spotify".to_string(),
        Err(ConnectError::Refused(why)) => format!("Couldn\u{2019}t connect: {why}"),
        Err(e) => format!("Couldn\u{2019}t connect: {e}"),
    };
    let escaped = heading.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;");
    RESULT_PAGE.replace("{{heading}}", &escaped)
}

#[derive(Deserialize)]
struct TokenAnswer {
    access_token: String,
    #[serde(default)]
    refresh_token: Option<String>,
    #[serde(default)]
    expires_in: Option<u64>,
    #[serde(default)]
    scope: Option<String>,
}

pub struct PendingSignIn {
    pub link: String,
    listener: std::net::TcpListener,
    pkce: Pkce,
    state: String,
    port: u16,
}

impl std::fmt::Debug for PendingSignIn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PendingSignIn").field("port", &self.port).finish_non_exhaustive()
    }
}

#[derive(Clone)]
struct Access {
    token: String,
    good_until: Instant,
}

impl std::fmt::Debug for Access {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Access(..)")
    }
}

/// the secret name of a server account's refresh token, `account` being its `Credentials::account_key`.
pub fn refresh_key(account: &str) -> String {
    format!("{REFRESH_KEY}:{account}")
}

pub struct SpotifyAccount {
    accounts: String,
    http: reqwest::Client,
    secrets: Option<Arc<dyn SecretStore>>,
    key: String,
    /// whether the token kept before per-account connections was looked for.
    adopted: std::sync::Mutex<bool>,
    held_refresh: std::sync::Mutex<Option<String>>,
    access: Mutex<Option<Access>>,
    offline: crate::client::OfflineSwitch,
}

impl std::fmt::Debug for SpotifyAccount {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SpotifyAccount").field("accounts", &self.accounts).finish_non_exhaustive()
    }
}

impl SpotifyAccount {
    /// `account` is the server account's `Credentials::account_key`.
    pub fn new(accounts: &str, secrets: Option<Arc<dyn SecretStore>>, account: &str) -> Self {
        let http = reqwest::Client::builder().user_agent(user_agent()).timeout(REQUEST_TIMEOUT).build().unwrap_or_default();
        Self { accounts: accounts.trim_end_matches('/').to_string(), http, secrets, key: refresh_key(account), adopted: std::sync::Mutex::new(false), held_refresh: std::sync::Mutex::new(None), access: Mutex::new(None), offline: Default::default() }
    }

    /// the server client's offline switch: while it's on, nothing goes to Spotify either.
    pub fn with_offline(mut self, offline: crate::client::OfflineSwitch) -> Self {
        self.offline = offline;
        self
    }

    pub fn offline(&self) -> bool {
        self.offline.is_on()
    }

    fn refresh_token(&self) -> Option<String> {
        let Some(s) = &self.secrets else { return self.held_refresh.lock().unwrap().clone() };
        self.adopt_global(s.as_ref());
        s.get(&self.key).ok().flatten().or_else(|| self.held_refresh.lock().unwrap().clone())
    }

    /// the token kept for the whole app moves to the first account that looks, and the old secret goes.
    fn adopt_global(&self, s: &dyn SecretStore) {
        let mut adopted = self.adopted.lock().unwrap();
        if std::mem::replace(&mut *adopted, true) {
            return;
        }
        let Ok(Some(token)) = s.get(REFRESH_KEY) else { return };
        if !matches!(s.get(&self.key), Ok(Some(_))) && s.set(&self.key, &token).is_err() {
            return;
        }
        let _ = s.delete(REFRESH_KEY);
    }

    fn keep_refresh(&self, token: &str) {
        let in_keyring = self.secrets.as_ref().is_some_and(|s| s.set(&self.key, token).is_ok());
        *self.held_refresh.lock().unwrap() = (!in_keyring).then(|| token.to_string());
    }

    pub fn signed_in(&self) -> bool {
        self.refresh_token().is_some()
    }

    pub fn begin_sign_in(&self, port: u16) -> Result<PendingSignIn, ConnectError> {
        let listener = std::net::TcpListener::bind(("127.0.0.1", port)).map_err(|_| ConnectError::Port(port))?;
        listener.set_nonblocking(true).map_err(|_| ConnectError::Port(port))?;
        let pkce = Pkce::new();
        let state = URL_SAFE_NO_PAD.encode(rand::random::<[u8; 16]>());
        let link = authorize_url(&self.accounts, port, &pkce, &state);
        Ok(PendingSignIn { link, listener, pkce, state, port })
    }

    pub async fn finish_sign_in(&self, pending: PendingSignIn) -> Result<Vec<String>, ConnectError> {
        let PendingSignIn { listener, pkce, state, port, .. } = pending;
        let listener = tokio::net::TcpListener::from_std(listener).map_err(|_| ConnectError::Port(port))?;
        let code = wait_for_code(listener, &state).await?;
        let form = [("grant_type", "authorization_code"), ("code", code.as_str()), ("redirect_uri", &redirect_uri(port)), ("client_id", DESKTOP_CLIENT_ID), ("code_verifier", pkce.verifier.as_str())];
        let answer = self.token_request(&form).await.map_err(|e| match e {
            ConnectError::SignedOut => ConnectError::Refused("Spotify didn't accept the sign-in code".into()),
            e => e,
        })?;
        let scopes = answer.scope.clone().unwrap_or_default().split(' ').filter(|s| !s.is_empty()).map(str::to_string).collect();
        let access = self.take(answer);
        *self.access.lock().await = Some(access);
        crate::playlist_import::public::forget();
        Ok(scopes)
    }

    pub async fn sign_in(&self, port: u16, open: impl FnOnce(&str)) -> Result<Vec<String>, ConnectError> {
        let pending = self.begin_sign_in(port)?;
        open(&pending.link);
        self.finish_sign_in(pending).await
    }

    async fn token_request(&self, form: &[(&str, &str)]) -> Result<TokenAnswer, ConnectError> {
        let body = url::form_urlencoded::Serializer::new(String::new()).extend_pairs(form.iter().copied()).finish();
        let response = self
            .http
            .post(format!("{}/api/token", self.accounts))
            .header(reqwest::header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(body)
            .send()
            .await
            .map_err(|e| ConnectError::Connection(e.without_url().to_string()))?;
        let status = response.status().as_u16();
        if status == 429 {
            return Err(ConnectError::Busy(retry_after_secs(&response)));
        }
        if status == 400 || status == 401 {
            return Err(ConnectError::SignedOut);
        }
        if status != 200 {
            return Err(ConnectError::Http(status));
        }
        response.json::<TokenAnswer>().await.map_err(|e| ConnectError::Connection(e.without_url().to_string()))
    }

    fn take(&self, answer: TokenAnswer) -> Access {
        if let Some(refresh) = answer.refresh_token.as_deref().filter(|r| !r.is_empty()) {
            self.keep_refresh(refresh);
        }
        let life = Duration::from_secs(answer.expires_in.unwrap_or(3600));
        Access { token: answer.access_token, good_until: Instant::now() + life }
    }

    fn forget_refresh(&self) {
        if let Some(s) = &self.secrets {
            let _ = s.delete(&self.key);
        }
        *self.held_refresh.lock().unwrap() = None;
    }

    /// every signed-in request starts here, so the offline switch stops them all.
    pub async fn access_token(&self) -> Result<String, ConnectError> {
        if self.offline() {
            return Err(ConnectError::Connection(crate::client::OFFLINE.into()));
        }
        // held through the renewal: Spotify may rotate the refresh token, so a second renewal
        // racing with the old one would be refused and sign out.
        let mut held = self.access.lock().await;
        if let Some(a) = held.as_ref().filter(|a| Instant::now() + RENEW_MARGIN < a.good_until) {
            return Ok(a.token.clone());
        }
        *held = None;
        let refresh = self.refresh_token().ok_or(ConnectError::SignedOut)?;
        match self.token_request(&[("grant_type", "refresh_token"), ("refresh_token", refresh.as_str()), ("client_id", DESKTOP_CLIENT_ID)]).await {
            Ok(answer) => {
                let access = self.take(answer);
                let token = access.token.clone();
                *held = Some(access);
                Ok(token)
            }
            Err(ConnectError::SignedOut) => {
                self.forget_refresh();
                Err(ConnectError::SignedOut)
            }
            Err(e) => Err(e),
        }
    }

    pub async fn forget_access(&self) {
        *self.access.lock().await = None;
    }

    pub async fn sign_out(&self) {
        let mut held = self.access.lock().await;
        self.forget_refresh();
        *held = None;
        crate::playlist_import::public::forget();
    }
}

pub(crate) fn retry_after_secs(response: &reqwest::Response) -> u64 {
    response.headers().get(reqwest::header::RETRY_AFTER).and_then(|v| v.to_str().ok()).and_then(|v| v.trim().parse().ok()).unwrap_or(60)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use wiremock::matchers::{body_string_contains, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    struct MemSecrets(std::sync::Mutex<BTreeMap<String, String>>);

    impl SecretStore for MemSecrets {
        fn get(&self, key: &str) -> Result<Option<String>, String> {
            Ok(self.0.lock().unwrap().get(key).cloned())
        }
        fn set(&self, key: &str, value: &str) -> Result<(), String> {
            self.0.lock().unwrap().insert(key.into(), value.into());
            Ok(())
        }
        fn delete(&self, key: &str) -> Result<(), String> {
            self.0.lock().unwrap().remove(key);
            Ok(())
        }
    }

    #[test]
    fn the_challenge_is_the_verifiers_sha256() {
        // the RFC 7636 example pair.
        let p = Pkce::from_verifier("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk".into());
        assert_eq!(p.challenge, "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");
        assert_eq!(format!("{p:?}"), "Pkce(..)");
        let url = authorize_url(ACCOUNTS, 8898, &p, "st");
        assert!(url.starts_with("https://accounts.spotify.com/authorize?client_id=65b708073fc0480ea92a077233ca87bd&response_type=code&redirect_uri=http%3A%2F%2F127.0.0.1%3A8898%2Flogin"), "{url}");
        assert!(url.contains("code_challenge_method=S256") && url.contains("state=st") && url.contains("user-library-read"));
    }

    async fn come_back(port: u16, query: &str) -> String {
        let mut s = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        s.write_all(format!("GET /login?{query} HTTP/1.1\r\nhost: 127.0.0.1\r\n\r\n").as_bytes()).await.unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).await.unwrap();
        out
    }

    #[tokio::test]
    async fn the_loopback_takes_only_our_state() {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let wait = tokio::spawn(async move { wait_for_code(listener, "good").await });
        let page = come_back(port, "code=abc&state=good").await;
        assert!(page.contains("Connected to Spotify") && page.contains("go back to Navia"));
        assert_eq!(wait.await.unwrap(), Ok("abc".to_string()));
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let wait = tokio::spawn(async move { wait_for_code(listener, "good").await });
        let page = come_back(port, "code=abc&state=forged").await;
        assert!(page.contains("connect: the answer didn"), "{page}");
        assert!(matches!(wait.await.unwrap(), Err(ConnectError::Refused(_))));
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let wait = tokio::spawn(async move { wait_for_code(listener, "good").await });
        let page = come_back(port, "error=%3Cscript%3E&state=good").await;
        assert!(page.contains("&lt;script&gt;") && !page.contains("<script>"), "the reason is escaped");
        assert!(wait.await.unwrap().is_err());
    }

    #[tokio::test]
    async fn sign_in_keeps_the_refresh_token_and_renews_from_it() {
        let server = MockServer::start().await;
        Mock::given(method("POST")).and(path("/api/token")).and(body_string_contains("grant_type=authorization_code")).and(body_string_contains("code_verifier="))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"access_token": "a1", "refresh_token": "r1", "expires_in": 3600, "scope": "playlist-read-private user-library-read"})))
            .mount(&server).await;
        Mock::given(method("POST")).and(path("/api/token")).and(body_string_contains("refresh_token=r1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"access_token": "a2", "refresh_token": "r2", "expires_in": 3600})))
            .mount(&server).await;
        Mock::given(method("POST")).and(path("/api/token")).and(body_string_contains("refresh_token=r2"))
            .respond_with(ResponseTemplate::new(400).set_body_json(serde_json::json!({"error": "invalid_grant"})))
            .mount(&server).await;
        let secrets = Arc::new(MemSecrets(std::sync::Mutex::new(BTreeMap::new())));
        let account = SpotifyAccount::new(&server.uri(), Some(secrets.clone()), "a");
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        let (tx, rx) = tokio::sync::oneshot::channel::<String>();
        let back = tokio::spawn(async move {
            let link = rx.await.unwrap();
            let url = url::Url::parse(&link).unwrap();
            let state = url.query_pairs().find(|(k, _)| k == "state").unwrap().1.into_owned();
            come_back(port, &format!("code=c1&state={state}")).await
        });
        let scopes = account.sign_in(port, move |link| tx.send(link.to_string()).unwrap()).await.unwrap();
        back.await.unwrap();
        assert_eq!(scopes, ["playlist-read-private", "user-library-read"]);
        assert_eq!(secrets.get(&refresh_key("a")).unwrap().as_deref(), Some("r1"));
        assert_eq!(account.access_token().await.unwrap(), "a1");
        account.forget_access().await;
        assert_eq!(account.access_token().await.unwrap(), "a2", "renewed");
        assert_eq!(secrets.get(&refresh_key("a")).unwrap().as_deref(), Some("r2"), "a rotated refresh token is kept");
        account.forget_access().await;
        assert_eq!(account.access_token().await, Err(ConnectError::SignedOut), "a refused refresh signs out");
        assert!(!account.signed_in());
        assert!(!format!("{account:?}").contains("a2") && !format!("{account:?}").contains("r2"));
    }

    fn mem() -> Arc<MemSecrets> {
        Arc::new(MemSecrets(std::sync::Mutex::new(BTreeMap::new())))
    }

    #[tokio::test]
    async fn callers_at_once_share_one_renewal() {
        let server = MockServer::start().await;
        Mock::given(method("POST")).and(path("/api/token")).and(body_string_contains("refresh_token=r1"))
            .respond_with(ResponseTemplate::new(200).set_delay(Duration::from_millis(100)).set_body_json(serde_json::json!({"access_token": "a2", "refresh_token": "r2", "expires_in": 3600})))
            .expect(1)
            .mount(&server).await;
        let secrets = mem();
        secrets.set(&refresh_key("a"), "r1").unwrap();
        let account = Arc::new(SpotifyAccount::new(&server.uri(), Some(secrets.clone()), "a"));
        let calls: Vec<_> = (0..4).map(|_| { let a = account.clone(); tokio::spawn(async move { a.access_token().await }) }).collect();
        for c in calls {
            assert_eq!(c.await.unwrap().unwrap(), "a2");
        }
        assert_eq!(secrets.get(&refresh_key("a")).unwrap().as_deref(), Some("r2"));
    }

    #[tokio::test]
    async fn a_busy_answer_keeps_the_sign_in() {
        let server = MockServer::start().await;
        Mock::given(method("POST")).and(path("/api/token"))
            .respond_with(ResponseTemplate::new(429).insert_header("retry-after", "7"))
            .mount(&server).await;
        let secrets = mem();
        secrets.set(&refresh_key("a"), "r1").unwrap();
        let account = SpotifyAccount::new(&server.uri(), Some(secrets.clone()), "a");
        assert_eq!(account.access_token().await, Err(ConnectError::Busy(7)));
        assert!(account.signed_in());
    }

    #[tokio::test]
    async fn a_refused_code_is_not_a_sign_out() {
        let server = MockServer::start().await;
        Mock::given(method("POST")).and(path("/api/token"))
            .respond_with(ResponseTemplate::new(400).set_body_json(serde_json::json!({"error": "invalid_grant"})))
            .mount(&server).await;
        let account = SpotifyAccount::new(&server.uri(), Some(mem()), "a");
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        let (tx, rx) = tokio::sync::oneshot::channel::<String>();
        let back = tokio::spawn(async move {
            let link = rx.await.unwrap();
            let url = url::Url::parse(&link).unwrap();
            let state = url.query_pairs().find(|(k, _)| k == "state").unwrap().1.into_owned();
            come_back(port, &format!("code=c1&state={state}")).await
        });
        let got = account.sign_in(port, move |link| tx.send(link.to_string()).unwrap()).await;
        back.await.unwrap();
        assert!(matches!(got, Err(ConnectError::Refused(_))), "{got:?}");
        assert!(!account.signed_in());
    }

    #[tokio::test]
    async fn each_account_keeps_its_own_token_and_the_old_one_moves_to_the_first() {
        let secrets = mem();
        secrets.set(REFRESH_KEY, "old").unwrap();
        let a = SpotifyAccount::new(ACCOUNTS, Some(secrets.clone()), "a");
        let b = SpotifyAccount::new(ACCOUNTS, Some(secrets.clone()), "b");
        assert!(a.signed_in());
        assert_eq!(secrets.get(&refresh_key("a")).unwrap().as_deref(), Some("old"));
        assert_eq!(secrets.get(REFRESH_KEY).unwrap(), None, "the app-wide secret is gone");
        assert!(!b.signed_in(), "a second account doesn't get it");
        b.keep_refresh("rb");
        assert_eq!(secrets.get(&refresh_key("a")).unwrap().as_deref(), Some("old"));
        a.sign_out().await;
        assert!(!a.signed_in() && b.signed_in(), "a disconnect leaves the other account's token");
    }
}
