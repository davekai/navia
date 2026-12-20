//! which ids the server has for what an older Navidrome numbered ([`renewed`]): asked once per server version. from then on
//! an old id still held in memory goes out in its new form.

use std::borrow::Cow;
use std::sync::{Arc, Mutex};

use serde_json::Value;

use super::Client;
use super::account_id::renewed;
use crate::error::{Error, Result, codes};

/// the parameters that carry a library item's id.
const ID_PARAMS: [&str; 8] = ["id", "albumId", "artistId", "playlistId", "songId", "songIdToAdd", "current", "mediaId"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum IdOf {
    Song,
    Playlist,
}

/// shared by a client and its copies.
#[derive(Clone, Debug, Default)]
pub(super) struct ServerIds(Arc<Mutex<Known>>);

#[derive(Debug, Default)]
struct Known {
    /// `serverVersion` of the newest answer, from Navidrome only, as no other server writes ids anew.
    version: Option<String>,
    /// the version that was asked, and whether it has the new ids.
    asked: Option<(String, bool)>,
}

impl ServerIds {
    pub(super) fn heard(&self, answer: &Value) {
        let navidrome = answer.get("type").and_then(Value::as_str) == Some("navidrome");
        let version = answer.get("serverVersion").and_then(Value::as_str).filter(|_| navidrome);
        let mut known = self.0.lock().expect("server ids");
        if known.version.as_deref() != version {
            known.version = version.map(str::to_string);
        }
    }

    fn version(&self) -> Option<String> {
        self.0.lock().expect("server ids").version.clone()
    }

    fn renewed(&self) -> Option<bool> {
        let known = self.0.lock().expect("server ids");
        known.asked.as_ref().filter(|(version, _)| known.version.as_ref() == Some(version)).map(|(_, new)| *new)
    }

    fn learned(&self, new: bool) {
        let mut known = self.0.lock().expect("server ids");
        known.asked = known.version.clone().map(|version| (version, new));
    }

    pub(super) fn outgoing<'a>(&self, param: &str, value: &'a str) -> Cow<'a, str> {
        if ID_PARAMS.contains(&param)
            && self.renewed() == Some(true)
            && let Some(new) = renewed(value)
        {
            return Cow::Owned(new);
        }
        Cow::Borrowed(value)
    }
}

impl Client {
    /// the version Navidrome named in its newest answer.
    pub(crate) fn server_version(&self) -> Option<String> {
        self.inner.ids.version()
    }

    /// whether it's known which ids the server that answered last has.
    pub(crate) fn ids_known(&self) -> bool {
        self.inner.ids.renewed().is_some()
    }

    /// whether the server has the new ids, found out with one of its old ones. `None` when it clearly has this item under
    /// neither. an error when it can't tell.
    pub(crate) async fn ids_renewed(&self, of: IdOf, old: &str) -> Result<Option<bool>> {
        if let Some(known) = self.inner.ids.renewed() {
            return Ok(Some(known));
        }
        let Some(new) = renewed(old) else { return Ok(None) };
        let found = if self.has_item(of, old).await? {
            false
        } else if self.has_item(of, &new).await? {
            true
        } else {
            return Ok(None);
        };
        self.inner.ids.learned(found);
        Ok(Some(found))
    }

    async fn has_item(&self, of: IdOf, id: &str) -> Result<bool> {
        match of {
            IdOf::Song => match self.song(id).await {
                Ok(_) => Ok(true),
                Err(Error::Subsonic { code: codes::NOT_FOUND, .. }) => Ok(false),
                Err(e) => Err(e),
            },
            // the list, as reading a smart playlist evaluates it.
            IdOf::Playlist => Ok(self.playlists().await?.iter().any(|p| p.id == id)),
        }
    }
}
