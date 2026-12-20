//! player events into play reports, for any shell that plays songs.

use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::audio::player::{Player, PlayerEvent, PlayerStatus};
use crate::reporting::{LiveEvent, PlayReporter, TrackPlay};

/// Feeds player events to the reporter. Listeners run on the player thread, so reports go through
/// a channel to the tokio runtime.
pub fn attach_reporting(player: &Player, reporter: Arc<PlayReporter>) {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let run_out = player.run_out();
    player.add_listener(move |event: &PlayerEvent| {
        if matches!(event, PlayerEvent::TrackChanged { .. } | PlayerEvent::Heard { .. } | PlayerEvent::QueueEnded | PlayerEvent::StatusChanged(_) | PlayerEvent::Position { .. }) {
            let _ = tx.send((Instant::now(), run_out(), event.clone()));
        }
    });
    tokio::spawn(async move {
        while let Some((at, run_out, event)) = rx.recv().await {
            // in a listening session the other side may pick what comes next, so this player is still in it
            let goes_on = run_out.is_some_and(|held| held || reporter.following());
            match event {
                PlayerEvent::TrackChanged { item, .. } => {
                    reporter.track_ended();
                    let duration = Duration::from_millis(item.duration_ms.unwrap_or(0));
                    // Stations have no length and aren't songs the server knows.
                    let id = item.duration_ms.is_some().then(|| item.id.clone());
                    reporter.track_started(TrackPlay { song_id: item.id, duration, started_at_ms: now_ms() }).await;
                    reporter.live_event_at(LiveEvent::Track(id), at).await;
                }
                PlayerEvent::Heard { since_last } => reporter.advance(since_last).await,
                PlayerEvent::QueueEnded => {
                    reporter.track_ended();
                    if !goes_on {
                        reporter.live_event_at(LiveEvent::Ended, at).await;
                    }
                }
                PlayerEvent::StatusChanged(PlayerStatus::Stopped) if goes_on => {}
                PlayerEvent::StatusChanged(status) => reporter.live_event_at(LiveEvent::Status(status), at).await,
                PlayerEvent::Position { ms } => reporter.live_event_at(LiveEvent::Position(ms), at).await,
                _ => {}
            }
        }
    });
}

use crate::lanyard::now_ms;
