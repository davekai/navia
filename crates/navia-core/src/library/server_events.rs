//! follows the server's live events and brings in what they name, so stars, plays and scans from
//! elsewhere show within seconds. Navidrome only. the periodic refresh stays the fallback.

use std::time::Duration;

use tokio::sync::mpsc;
use tokio::time::Instant;

use super::sync::{OnChange, Parts, Syncer};
use crate::client::events::ServerEvent;
use crate::error::Error;

/// a burst of events (a 500-song unstar, a scan's last two) becomes one refresh after this much quiet.
const QUIET: Duration = Duration::from_millis(500);
/// how long a steady trickle of events can hold a refresh back.
const MOST_WAIT: Duration = Duration::from_secs(2);
const RETRY_FIRST: Duration = Duration::from_secs(2);
/// short, so the stream is back within seconds of the server: a try is one small request.
const RETRY_CAP: Duration = Duration::from_secs(15);
/// a stream that stayed up this long drops back to the first retry step.
const HEALTHY_AFTER: Duration = Duration::from_secs(60);
/// the server has no stream for this user, or refused it: asked again only this rarely.
const MISSING_RETRY: Duration = Duration::from_secs(60 * 60);
const IDLE_CHECK: Duration = Duration::from_secs(2);
/// right after a scan the server can still report it running, so the library is asked again.
const SCAN_RETRY: Duration = Duration::from_secs(5);
const SCAN_TRIES: usize = 3;
/// a stream that keeps dropping (a proxy cutting long requests) runs the full check after a
/// reconnect at most this often. what the gaps missed waits until then.
const CATCH_UP_EVERY: Duration = Duration::from_secs(5 * 60);

/// runs until dropped, or returns at once on a server that isn't Navidrome.
pub(crate) async fn follow(syncer: Syncer, on_change: Option<OnChange>) {
    let (tx, rx) = mpsc::unbounded_channel();
    tokio::select! {
        _ = listen(&syncer, tx) => {}
        _ = bring_in(&syncer, rx, on_change) => {}
    }
}

async fn listen(syncer: &Syncer, tx: mpsc::UnboundedSender<Parts>) {
    let client = syncer.client();
    let mut retry = RETRY_FIRST;
    // events may have been missed: a stream ended, or one couldn't open.
    let mut missed = false;
    let mut caught_up: Option<Instant> = None;
    loop {
        if client.is_offline() || client.login_refused() {
            tokio::time::sleep(IDLE_CHECK).await;
            continue;
        }
        match client.is_navidrome().await {
            Ok(false) => return,
            Ok(true) => {}
            Err(_) => {
                tokio::time::sleep(retry).await;
                retry = (retry * 2).min(RETRY_CAP);
                continue;
            }
        }
        let mut stream = match client.server_events().await {
            Ok(stream) => stream,
            Err(Error::HttpStatus { status: 401 | 403 | 404 | 405 | 501, .. }) => {
                tracing::info!("live events: not offered for this login, asking again in an hour");
                tokio::time::sleep(MISSING_RETRY).await;
                continue;
            }
            Err(e) => {
                missed = true;
                let wait = client.native_retry_in().unwrap_or_default().max(retry);
                tracing::info!("live events: couldn't connect ({e}), retrying in {} s", wait.as_secs());
                tokio::time::sleep(wait).await;
                retry = (retry * 2).min(RETRY_CAP);
                continue;
            }
        };
        tracing::info!("live events: connected");
        let _open = OpenStream::new(client.listen_channel());
        let opened = Instant::now();
        let mut scanning = false;
        let mut owed: Option<Instant> = None;
        let end = loop {
            let next = tokio::select! {
                next = stream.next() => next,
                _ = tokio::time::sleep_until(owed.unwrap_or_else(Instant::now)), if owed.is_some() => {
                    owed = None;
                    caught_up = Some(Instant::now());
                    if tx.send(Parts::ALL).is_err() {
                        return;
                    }
                    continue;
                }
            };
            match next {
                Ok(Some(ServerEvent::ServerStart { .. })) if std::mem::take(&mut missed) => match caught_up.map(|at| at + CATCH_UP_EVERY).filter(|due| *due > Instant::now()) {
                    Some(due) => owed = Some(due),
                    None => {
                        caught_up = Some(Instant::now());
                        if tx.send(Parts::ALL).is_err() {
                            return;
                        }
                    }
                },
                Ok(Some(ServerEvent::NowPlayingCount { .. })) => client.listen_channel().ring(),
                Ok(Some(event)) => {
                    let parts = parts_for(&event, &mut scanning);
                    if parts.any() && tx.send(parts).is_err() {
                        return;
                    }
                }
                Ok(None) => break "closed by the server".to_string(),
                Err(e) => break e.to_string(),
            }
        };
        missed = true;
        drop(_open);
        if opened.elapsed() >= HEALTHY_AFTER || client.is_offline() {
            retry = RETRY_FIRST;
        }
        if client.is_offline() {
            tracing::info!("live events: closed for the offline switch");
            continue;
        }
        tracing::info!("live events: {end}, reconnecting in {} s", retry.as_secs());
        tokio::time::sleep(retry).await;
        retry = (retry * 2).min(RETRY_CAP);
    }
}

/// marks the stream open for listen-along while it lives, also when the task is dropped mid-stream.
struct OpenStream<'a>(&'a crate::listen_channel::ListenChannel);

impl<'a> OpenStream<'a> {
    fn new(channel: &'a crate::listen_channel::ListenChannel) -> Self {
        channel.set_connected(true);
        Self(channel)
    }
}

impl Drop for OpenStream<'_> {
    fn drop(&mut self) {
        self.0.set_connected(false);
    }
}

/// what to read again for one event.
fn parts_for(event: &ServerEvent, scanning: &mut bool) -> Parts {
    match event {
        ServerEvent::Refresh(r) if r.all => Parts::ALL,
        ServerEvent::Refresh(r) => {
            let mut parts = Parts::default();
            for (resource, ids) in &r.resources {
                let named = match resource.as_str() {
                    "song" => &mut parts.named.songs,
                    "album" => &mut parts.named.albums,
                    "artist" => &mut parts.named.artists,
                    "playlist" => {
                        parts.playlists = true;
                        continue;
                    }
                    "library" | "user" => {
                        parts.add(Parts::ALL);
                        continue;
                    }
                    _ => continue,
                };
                if ids.iter().any(|id| id == "*") {
                    parts.annotations = true;
                } else {
                    named.extend(ids.iter().cloned());
                }
            }
            parts
        }
        ServerEvent::Scan { scanning: now } => {
            let ended = *scanning && !now;
            *scanning = *now;
            Parts { library: ended, ..Default::default() }
        }
        _ => Parts::default(),
    }
}

async fn bring_in(syncer: &Syncer, mut rx: mpsc::UnboundedReceiver<Parts>, on_change: Option<OnChange>) {
    while let Some(first) = rx.recv().await {
        let mut parts = first;
        let started = Instant::now();
        loop {
            let deadline = (Instant::now() + QUIET).min(started + MOST_WAIT);
            match tokio::time::timeout_at(deadline, rx.recv()).await {
                Ok(Some(more)) => parts.add(more),
                Ok(None) => return,
                Err(_) => break,
            }
        }
        for attempt in 0..SCAN_TRIES {
            match syncer.check_parts(&parts, &|_| {}).await {
                Ok(changes) => {
                    tracing::debug!("live events: {parts:?} brought in {changes:?}");
                    if changes.any()
                        && let Some(on_change) = &on_change
                    {
                        on_change(changes);
                    }
                    if !changes.server_scanning || attempt + 1 == SCAN_TRIES {
                        break;
                    }
                    parts = Parts { library: true, ..Default::default() };
                    tokio::time::sleep(SCAN_RETRY).await;
                }
                Err(e) => {
                    tracing::warn!("live events: refresh failed: {e}");
                    break;
                }
            }
        }
    }
}
