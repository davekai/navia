
use navia_core::library::not_recommended::{NotRecommendedEntry, NotRecommendedKind};

use crate::core_api::NaviaCore;

#[derive(uniffi::Enum, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NotRecommendedItem {
    Song,
    Artist,
}

impl From<NotRecommendedItem> for NotRecommendedKind {
    fn from(k: NotRecommendedItem) -> Self {
        match k {
            NotRecommendedItem::Song => Self::Song,
            NotRecommendedItem::Artist => Self::Artist,
        }
    }
}

impl From<NotRecommendedKind> for NotRecommendedItem {
    fn from(k: NotRecommendedKind) -> Self {
        match k {
            NotRecommendedKind::Song => Self::Song,
            NotRecommendedKind::Artist => Self::Artist,
        }
    }
}

#[derive(uniffi::Record)]
pub struct NotRecommendedRow {
    pub kind: NotRecommendedItem,
    pub id: String,
    pub name: String,
    pub artist: String,
    pub added_at: i64,
}

impl From<NotRecommendedEntry> for NotRecommendedRow {
    fn from(e: NotRecommendedEntry) -> Self {
        Self { kind: e.kind.into(), id: e.id, name: e.name, artist: e.artist, added_at: e.added_at }
    }
}

#[uniffi::export]
impl NaviaCore {
    pub fn dont_recommend(&self, kind: NotRecommendedItem, id: String) -> bool {
        self.db.dont_recommend(kind.into(), &id).unwrap_or(false)
    }

    pub fn allow_recommending(&self, kind: NotRecommendedItem, id: String) -> bool {
        self.db.allow_recommending(kind.into(), &id).unwrap_or(false)
    }

    pub fn not_recommended(&self) -> Vec<NotRecommendedRow> {
        self.db.not_recommended().unwrap_or_default().into_iter().map(Into::into).collect()
    }
}
