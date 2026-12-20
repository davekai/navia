//! the server's live events: Navidrome's server-sent event stream at `/api/events` on the native API. it tells a
//! user's other clients about stars, ratings and plays, and every client about scans.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use serde_json::Value;

use super::Client;
use crate::error::{Error, Result};

const ENDPOINT: &str = "api/events";
/// the server sends `keepAlive` every 15 s, so this much silence means the connection is gone.
const SILENCE_LIMIT: Duration = Duration::from_secs(45);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// headers come with the first event, which the server writes as soon as the stream opens.
const OPEN_TIMEOUT: Duration = Duration::from_secs(30);
/// how often a waiting read looks at the offline switch.
const SWITCH_CHECK: Duration = Duration::from_secs(2);

/// the server leaves a change out of the events sent to the client that made it, by this id.
pub(crate) const CLIENT_ID_HEADER: &str = "x-nd-client-unique-id";

/// this process's id for [`CLIENT_ID_HEADER`], on its event stream and its own changes.
pub(crate) fn instance_id() -> &'static str {
    static ID: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    ID.get_or_init(|| format!("navia-{:032x}", rand::random::<u128>()))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ServerEvent {
    Refresh(Refresh),
    Scan { scanning: bool },
    /// sent first on every connection.
    ServerStart { start_time: Option<String> },
    /// after every playback report of anyone on the server, with how many sessions there are.
    NowPlayingCount { count: u64 },
    KeepAlive,
    Other(String),
}

/// what a `refreshResource` names, by resource (`song`, `album`, `artist`, `playlist`, `library`...).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Refresh {
    /// `{"*":"*"}`: anything may have changed.
    pub all: bool,
    pub resources: HashMap<String, Vec<String>>,
}

impl ServerEvent {
    pub fn parse(name: &str, data: &str) -> Self {
        let value: Value = serde_json::from_str(data).unwrap_or(Value::Null);
        match name {
            "refreshResource" => {
                let mut refresh = Refresh::default();
                if let Value::Object(map) = value {
                    for (resource, ids) in map {
                        if resource == "*" {
                            refresh.all = true;
                            continue;
                        }
                        let ids = match ids {
                            Value::Array(ids) => ids.into_iter().filter_map(|v| v.as_str().map(str::to_string)).collect(),
                            Value::String(id) => vec![id],
                            _ => Vec::new(),
                        };
                        refresh.resources.insert(resource, ids);
                    }
                }
                ServerEvent::Refresh(refresh)
            }
            "scanStatus" => ServerEvent::Scan { scanning: value.get("scanning").and_then(Value::as_bool).unwrap_or(false) },
            "serverStart" => ServerEvent::ServerStart { start_time: value.get("startTime").and_then(Value::as_str).map(str::to_string) },
            "keepAlive" => ServerEvent::KeepAlive,
            "nowPlayingCount" => ServerEvent::NowPlayingCount { count: value.get("count").and_then(Value::as_u64).unwrap_or(0) },
            other => ServerEvent::Other(other.to_string()),
        }
    }
}

/// an open event stream. read it with [`EventStream::next`].
pub struct EventStream {
    response: reqwest::Response,
    offline: super::OfflineSwitch,
    buf: Vec<u8>,
    event: String,
    data: String,
}

impl EventStream {
    /// the next event, or `None` once the server closed the stream. errors when the connection
    /// went silent or the offline switch came on.
    pub async fn next(&mut self) -> Result<Option<ServerEvent>> {
        let mut heard = Instant::now();
        loop {
            while let Some(end) = self.buf.iter().position(|&b| b == b'\n') {
                let line: Vec<u8> = self.buf.drain(..=end).collect();
                let line = String::from_utf8_lossy(&line);
                let line = line.trim_end_matches(['\n', '\r']);
                if line.is_empty() {
                    if self.event.is_empty() && self.data.is_empty() {
                        continue;
                    }
                    let event = ServerEvent::parse(if self.event.is_empty() { "message" } else { &self.event }, &self.data);
                    self.event.clear();
                    self.data.clear();
                    return Ok(Some(event));
                }
                if line.starts_with(':') {
                    continue;
                }
                let (field, value) = line.split_once(':').map_or((line, ""), |(f, v)| (f, v.strip_prefix(' ').unwrap_or(v)));
                match field {
                    "event" => self.event = value.to_string(),
                    "data" => {
                        if !self.data.is_empty() {
                            self.data.push('\n');
                        }
                        self.data.push_str(value);
                    }
                    _ => {}
                }
            }
            self.offline.check()?;
            if heard.elapsed() >= SILENCE_LIMIT {
                return Err(Error::Network("the event stream went silent".to_string()));
            }
            // a read cut short by the timeout loses nothing: a chunk is only taken once it's ready.
            match tokio::time::timeout(SWITCH_CHECK, self.response.chunk()).await {
                Err(_) => {}
                Ok(chunk) => match chunk? {
                    Some(bytes) => {
                        heard = Instant::now();
                        self.buf.extend_from_slice(&bytes);
                    }
                    None => return Ok(None),
                },
            }
        }
    }
}

impl Client {
    /// opens Navidrome's event stream as this user, with the native API's token. a 404 means the
    /// server has none to offer: another server, or Navidrome with `DevActivityPanel` off, which
    /// its public page says without a try.
    pub async fn server_events(&self) -> Result<EventStream> {
        let missing = || Error::HttpStatus { status: 404, endpoint: ENDPOINT.to_string() };
        if !self.is_navidrome().await? {
            return Err(missing());
        }
        if crate::capabilities::ServerSettings::detect(self).await.and_then(|s| s.live_events) == Some(false) {
            return Err(missing());
        }
        let url = format!("{}/{ENDPOINT}", self.config().base_url.trim_end_matches('/'));
        // the shared client's overall timeout would cut the stream, so this one only bounds each read.
        let http = super::keep_alive(reqwest::Client::builder()).no_gzip().connect_timeout(CONNECT_TIMEOUT).read_timeout(SILENCE_LIMIT).user_agent(super::user_agent()).build()?;
        for attempt in 0..2 {
            let token = self.session_token().await?;
            let request = http
                .get(&url)
                .header("x-nd-authorization", format!("Bearer {token}"))
                .header(CLIENT_ID_HEADER, instance_id())
                .header(reqwest::header::ACCEPT, "text/event-stream")
                // the server would gzip the stream, and a decoder may hold events back.
                .header(reqwest::header::ACCEPT_ENCODING, "identity");
            self.offline_switch().check()?;
            self.form_post().check_login(ENDPOINT)?;
            // sent outside the native backoff, so a dropped stream's retries don't hold other native requests.
            let response = tokio::time::timeout(OPEN_TIMEOUT, request.send()).await.map_err(|_| Error::Network("the event stream didn't open".to_string()))??;
            let status = response.status();
            if status == reqwest::StatusCode::UNAUTHORIZED && attempt == 0 {
                self.forget_token(&token);
                continue;
            }
            if !status.is_success() {
                return Err(Error::HttpStatus { status: status.as_u16(), endpoint: ENDPOINT.to_string() });
            }
            if !super::content_type(response.headers()).starts_with("text/event-stream") {
                return Err(missing());
            }
            self.keep_refreshed_token(&response);
            return Ok(EventStream { response, offline: self.offline_switch(), buf: Vec::new(), event: String::new(), data: String::new() });
        }
        Err(Error::HttpStatus { status: 401, endpoint: ENDPOINT.to_string() })
    }
}

