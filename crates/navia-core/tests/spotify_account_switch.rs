use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use navia_core::audio::airplay::SecretStore;
use navia_core::engine::spotify_src;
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

fn open(keyring: &Arc<Keyring>, dir: &std::path::Path, account: &str) -> (Library, Arc<SpotifyLibrary>) {
    let db = Library::open(&LibraryConfig { path: dir.join(format!("{account}.sqlite")) }).unwrap();
    let connection = Arc::new(SpotifyAccount::new(ACCOUNTS, Some(keyring.clone()), account));
    let reader = Arc::new(SpotifyLibrary::new(connection, ACCOUNTS, ACCOUNTS, Some(db.clone())));
    (db, reader)
}

#[test]
fn switching_accounts_leaves_nothing_of_the_old_connection() {
    let dir = tempfile::tempdir().unwrap();
    let keyring = Arc::new(Keyring::default());
    keyring.set(REFRESH_KEY, "old").unwrap();

    let (db_a, reader_a) = open(&keyring, dir.path(), "acct-a");
    spotify_src::set_reader(Some(reader_a.clone()));
    assert!(spotify_src::usable(&db_a, spotify_src::reader().as_deref()), "the account open at the update takes the old connection");
    assert_eq!(keyring.get(&refresh_key("acct-a")).unwrap().as_deref(), Some("old"));
    assert_eq!(keyring.get(REFRESH_KEY).unwrap(), None);

    spotify_src::release(&reader_a);
    assert!(spotify_src::reader().is_none());
    let (db_b, reader_b) = open(&keyring, dir.path(), "acct-b");
    spotify_src::set_reader(Some(reader_b.clone()));
    let now = spotify_src::reader().unwrap();
    assert!(Arc::ptr_eq(&now, &reader_b));
    assert!(!spotify_src::usable(&db_b, Some(&now)), "the new account has no connection of its own");

    spotify_src::release(&reader_a);
    assert!(spotify_src::reader().is_some_and(|r| Arc::ptr_eq(&r, &reader_b)), "a late close of the old account leaves the new reader");

    spotify_src::release(&reader_b);
    let (db_a, reader_a) = open(&keyring, dir.path(), "acct-a");
    spotify_src::set_reader(Some(reader_a));
    assert!(spotify_src::usable(&db_a, spotify_src::reader().as_deref()), "back on the first account, its connection is there");
}
