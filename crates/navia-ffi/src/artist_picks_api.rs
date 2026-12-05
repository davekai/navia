
use crate::core_api::NaviaCore;
use crate::{ArtistRow, artist_row};

#[uniffi::export]
impl NaviaCore {
    pub fn artist_picks_offered(&self) -> bool {
        self.db.artist_picks_offered().unwrap_or(false)
    }

    pub fn artist_offer(&self, offset: u32, limit: u32) -> Vec<ArtistRow> {
        let popularity = navia_core::deezer::gate(&self.db).is_open();
        self.db.artist_offer_page(popularity, offset as usize, limit as usize).unwrap_or_default().into_iter().map(|(r, a)| artist_row(Some(r), a)).collect()
    }

    pub fn save_artist_picks(&self, ids: Vec<String>) {
        if let Err(e) = self.db.save_artist_picks(&ids) {
            tracing::warn!("artist picks: {e}");
        }
    }

    pub fn artist_picks_later(&self) {
        if let Err(e) = self.db.artist_picks_later() {
            tracing::warn!("artist picks: {e}");
        }
    }
}
