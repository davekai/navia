use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use navia_core::audio::airplay::SecretStore;
use navia_core::library::{Library, LibraryConfig};
use navia_core::playlist_import::spotify_library::SpotifyLibrary;
use navia_core::spotify_connect::{ACCOUNTS, REFRESH_KEY, SpotifyAccount, refresh_key};

#[derive(Default)]
struct Keyring(Mutex<BTreeMap<String, String>>);

impl SecretStore for Keyring {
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

fn open(keyring: &Arc<Keyring>, dir: &std::path::Path, account: &str) -> SpotifyLibrary {
    let db = Library::open(&LibraryConfig { path: dir.join(format!("{account}.sqlite")) }).unwrap();
    let connection = Arc::new(SpotifyAccount::new(ACCOUNTS, Some(keyring.clone()), account));
    SpotifyLibrary::new(connection, ACCOUNTS, ACCOUNTS, Some(db))
}

#[test]
fn switching_accounts_leaves_nothing_of_the_old_connection() {
    let dir = tempfile::tempdir().unwrap();
    let keyring = Arc::new(Keyring::default());
    keyring.set(REFRESH_KEY, "old").unwrap();

    let reader_a = open(&keyring, dir.path(), "acct-a");
    assert!(reader_a.signed_in(), "the account open at the update takes the old connection");
    assert_eq!(keyring.get(&refresh_key("acct-a")).unwrap().as_deref(), Some("old"));
    assert_eq!(keyring.get(REFRESH_KEY).unwrap(), None);

    let reader_b = open(&keyring, dir.path(), "acct-b");
    assert!(!reader_b.signed_in(), "the new account has no connection of its own");

    let reader_a = open(&keyring, dir.path(), "acct-a");
    assert!(reader_a.signed_in(), "back on the first account, its connection is there");
}
