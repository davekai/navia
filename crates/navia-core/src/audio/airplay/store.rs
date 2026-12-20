//! Pairing state: Navia's secret Ed25519 identity and each receiver's public key.
//! The secret goes to the app's [`SecretStore`], or to a file only this user can read.

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};

/// The keyring entry name for Navia's AirPlay identity.
pub const IDENTITY_KEY: &str = "airplay-identity";
const IDENTITY_FILE: &str = "airplay-identity";
/// receivers' keys under the identity that paired with each. copies of Navia with their own keyring share
/// the config folder, and a receiver only accepts the identity it paired with.
const PAIRINGS_FILE: &str = "airplay-pairings.json";
/// pairings saved before they were kept per identity. read, never written.
const LEGACY_DEVICES_FILE: &str = "airplay-devices.json";

/// identity id, then receiver id.
type Pairings = BTreeMap<String, BTreeMap<String, PairedDevice>>;

/// A place for secrets, implemented by the app with the system keyring.
/// `Err` means no keyring is usable, and the store falls back to a private file.
pub trait SecretStore: Send + Sync {
    fn get(&self, key: &str) -> std::result::Result<Option<String>, String>;
    fn set(&self, key: &str, value: &str) -> std::result::Result<(), String>;
    fn delete(&self, key: &str) -> std::result::Result<(), String>;
}

/// Navia's controller identity, as the receivers know it.
#[derive(Clone)]
pub struct Identity {
    /// The pairing identifier (a UUID string) sent in pair-setup and pair-verify.
    pub id: String,
    /// The Ed25519 seed.
    pub seed: [u8; 32],
}

/// What pairing left with us about one receiver.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct PairedDevice {
    pub name: String,
    /// The receiver's long-term Ed25519 public key, hex.
    pub ltpk: String,
    /// The receiver's pairing identifier.
    pub identifier: String,
}

enum Lookup {
    Unread,
    Absent,
    Found(Identity),
}

pub struct PairingStore {
    dir: PathBuf,
    secrets: Option<Arc<dyn SecretStore>>,
    /// read once, since the keyring may be slow. the lock also keeps file updates in order.
    identity: Mutex<Lookup>,
}

impl PairingStore {
    /// `dir` is the config directory, and `secrets` the app's keyring if it has one.
    pub fn new(dir: impl Into<PathBuf>, secrets: Option<Arc<dyn SecretStore>>) -> Self {
        Self { dir: dir.into(), secrets, identity: Mutex::new(Lookup::Unread) }
    }

    /// The identity, created and saved on first use.
    pub fn identity(&self) -> Result<Identity> {
        let mut found = self.lookup();
        if let Some(id) = self.known(&mut found) {
            return Ok(id);
        }
        let seed: [u8; 32] = rand::random();
        let id = new_uuid();
        let text = format!("{id}:{}", hex(&seed));
        // a keyring that failed to answer may still hold the real identity, so it's never overwritten.
        let keyring_answered = self.secrets.as_ref().is_some_and(|s| s.get(IDENTITY_KEY).is_ok());
        let in_keyring = keyring_answered && self.secrets.as_ref().is_some_and(|s| s.set(IDENTITY_KEY, &text).is_ok());
        if !in_keyring {
            crate::private_file::replace(&self.dir.join(IDENTITY_FILE), text.as_bytes())?;
        }
        // a new identity has paired with nothing, so older pairings are never taken as its own.
        let mut all = self.pairings();
        all.insert(id.clone(), BTreeMap::new());
        self.write_pairings(&all)?;
        let identity = Identity { id, seed };
        *found = Lookup::Found(identity.clone());
        Ok(identity)
    }

    fn lookup(&self) -> MutexGuard<'_, Lookup> {
        self.identity.lock().expect("pairing store")
    }

    /// the identity if one exists, without making one.
    fn known(&self, found: &mut Lookup) -> Option<Identity> {
        if let Lookup::Unread = found {
            *found = match self.read_identity() {
                Some(id) => {
                    self.adopt_legacy(&id.id);
                    Lookup::Found(id)
                }
                None => Lookup::Absent,
            };
        }
        match found {
            Lookup::Found(id) => Some(id.clone()),
            _ => None,
        }
    }

    fn read_identity(&self) -> Option<Identity> {
        let from_keyring = self.secrets.as_ref().and_then(|s| s.get(IDENTITY_KEY).ok().flatten());
        let text = from_keyring.or_else(|| fs::read_to_string(self.dir.join(IDENTITY_FILE)).ok())?;
        let (id, seed) = text.trim().split_once(':')?;
        let seed: [u8; 32] = unhex(seed)?.try_into().ok()?;
        Some(Identity { id: id.to_string(), seed })
    }

    /// takes the old single list as this identity's, once. a receiver that doesn't know it refuses
    /// pair-verify, and that pairing is then forgotten.
    fn adopt_legacy(&self, identity: &str) {
        let mut all = self.pairings();
        if all.contains_key(identity) {
            return;
        }
        let legacy: BTreeMap<String, PairedDevice> = fs::read(self.dir.join(LEGACY_DEVICES_FILE)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        all.insert(identity.to_string(), legacy);
        if let Err(e) = self.write_pairings(&all) {
            tracing::warn!("airplay: saving pairings: {e}");
        }
    }

    /// the pairing this identity made with a receiver.
    pub fn device(&self, id: &str) -> Option<PairedDevice> {
        let mut found = self.lookup();
        let me = self.known(&mut found)?;
        self.pairings().remove(&me.id)?.remove(id)
    }

    pub fn paired_ids(&self) -> Vec<String> {
        let mut found = self.lookup();
        let Some(me) = self.known(&mut found) else { return Vec::new() };
        self.pairings().remove(&me.id).map(|m| m.into_keys().collect()).unwrap_or_default()
    }

    pub fn save_device(&self, id: &str, device: PairedDevice) -> Result<()> {
        let mut found = self.lookup();
        let me = self.known(&mut found).ok_or_else(|| Error::AirPlay("no identity to pair with".into()))?;
        let mut all = self.pairings();
        all.entry(me.id).or_default().insert(id.to_string(), device);
        self.write_pairings(&all)
    }

    /// Forget a receiver. Pairing with it again needs a new PIN.
    pub fn forget(&self, id: &str) -> Result<()> {
        let mut found = self.lookup();
        let Some(me) = self.known(&mut found) else { return Ok(()) };
        let mut all = self.pairings();
        if all.get_mut(&me.id).and_then(|m| m.remove(id)).is_some() {
            self.write_pairings(&all)?;
        }
        Ok(())
    }

    fn pairings(&self) -> Pairings {
        fs::read(self.dir.join(PAIRINGS_FILE)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    fn write_pairings(&self, all: &Pairings) -> Result<()> {
        let json = serde_json::to_vec_pretty(all).map_err(|e| Error::AirPlay(format!("saving pairings: {e}")))?;
        Ok(crate::private_file::replace(&self.dir.join(PAIRINGS_FILE), &json)?)
    }
}

fn new_uuid() -> String {
    let b: [u8; 16] = rand::random();
    let h = hex(&b).to_uppercase();
    format!("{}-{}-4{}-{}-{}", &h[0..8], &h[8..12], &h[13..16], &h[16..20], &h[20..32])
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub(crate) fn unhex(s: &str) -> Option<Vec<u8>> {
    if s.len() % 2 != 0 {
        return None;
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    struct MemSecrets(Mutex<BTreeMap<String, String>>);
    impl SecretStore for MemSecrets {
        fn get(&self, key: &str) -> std::result::Result<Option<String>, String> {
            Ok(self.0.lock().unwrap().get(key).cloned())
        }
        fn set(&self, key: &str, value: &str) -> std::result::Result<(), String> {
            self.0.lock().unwrap().insert(key.into(), value.into());
            Ok(())
        }
        fn delete(&self, key: &str) -> std::result::Result<(), String> {
            self.0.lock().unwrap().remove(key);
            Ok(())
        }
    }
    struct NoKeyring;
    impl SecretStore for NoKeyring {
        fn get(&self, _: &str) -> std::result::Result<Option<String>, String> {
            Err("no keyring".into())
        }
        fn set(&self, _: &str, _: &str) -> std::result::Result<(), String> {
            Err("no keyring".into())
        }
        fn delete(&self, _: &str) -> std::result::Result<(), String> {
            Err("no keyring".into())
        }
    }

    #[test]
    fn identity_goes_to_the_keyring_and_stays_the_same() {
        let dir = tempfile::tempdir().unwrap();
        let secrets = Arc::new(MemSecrets(Mutex::new(BTreeMap::new())));
        let store = PairingStore::new(dir.path(), Some(secrets.clone()));
        let a = store.identity().unwrap();
        let b = PairingStore::new(dir.path(), Some(secrets.clone())).identity().unwrap();
        assert_eq!((a.id.clone(), a.seed), (b.id, b.seed));
        assert!(!dir.path().join(IDENTITY_FILE).exists(), "the secret must not land in a file when a keyring works");
        assert_eq!(a.id.len(), 36);
    }

    #[test]
    fn without_a_keyring_the_identity_is_a_private_file() {
        let dir = tempfile::tempdir().unwrap();
        let store = PairingStore::new(dir.path(), Some(Arc::new(NoKeyring)));
        let a = store.identity().unwrap();
        let path = dir.path().join(IDENTITY_FILE);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        }
        assert_eq!(PairingStore::new(dir.path(), None).identity().unwrap().seed, a.seed);
    }

    #[test]
    fn devices_are_saved_and_forgotten() {
        let dir = tempfile::tempdir().unwrap();
        let store = PairingStore::new(dir.path(), None);
        store.identity().unwrap();
        let d = PairedDevice { name: "TV".into(), ltpk: "00".repeat(32), identifier: "BC:26".into() };
        store.save_device("02:00:00:00:00:01", d.clone()).unwrap();
        assert_eq!(store.device("02:00:00:00:00:01"), Some(d));
        store.forget("02:00:00:00:00:01").unwrap();
        assert_eq!(store.device("02:00:00:00:00:01"), None);
    }

    fn keyring() -> Arc<MemSecrets> {
        Arc::new(MemSecrets(Mutex::new(BTreeMap::new())))
    }

    /// two copies of Navia share the config folder but not the keyring. a pairing made by one isn't the
    /// other's: the receiver would refuse it, and the other copy must ask for a code instead.
    #[test]
    fn a_pairing_counts_only_for_the_identity_that_made_it() {
        let dir = tempfile::tempdir().unwrap();
        let tv = PairedDevice { name: "TV".into(), ltpk: "11".repeat(32), identifier: "BC:26".into() };
        let (first_keys, other_keys) = (keyring(), keyring());
        let first = PairingStore::new(dir.path(), Some(first_keys.clone()));
        first.identity().unwrap();
        first.save_device("BC:26", tv.clone()).unwrap();

        let other = PairingStore::new(dir.path(), Some(other_keys.clone()));
        assert!(other.paired_ids().is_empty() && other.device("BC:26").is_none(), "no identity yet, nothing paired");
        other.identity().unwrap();
        assert!(other.paired_ids().is_empty() && other.device("BC:26").is_none(), "its new identity paired with nothing");

        let first = PairingStore::new(dir.path(), Some(first_keys));
        assert_eq!(first.device("BC:26"), Some(tv.clone()), "the first copy keeps its own pairing");
        let other = PairingStore::new(dir.path(), Some(other_keys));
        other.identity().unwrap();
        other.save_device("BC:26", tv.clone()).unwrap();
        other.forget("BC:26").unwrap();
        assert_eq!(first.device("BC:26"), Some(tv), "forgetting is per identity");
    }

    /// pairings from before they were kept per identity go to the identity already there, never to a new one.
    #[test]
    fn older_pairings_go_only_to_an_identity_that_already_existed() {
        let tv = PairedDevice { name: "TV".into(), ltpk: "11".repeat(32), identifier: "BC:26".into() };
        let legacy = serde_json::to_vec(&BTreeMap::from([("BC:26".to_string(), tv.clone())])).unwrap();

        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(LEGACY_DEVICES_FILE), &legacy).unwrap();
        let keys = keyring();
        let made = PairingStore::new(dir.path(), Some(keys.clone())).identity().unwrap();
        assert!(PairingStore::new(dir.path(), Some(keys)).paired_ids().is_empty(), "a new identity never takes the old list");
        assert!(dir.path().join(LEGACY_DEVICES_FILE).exists());
        assert_eq!(made.id.len(), 36);

        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(LEGACY_DEVICES_FILE), &legacy).unwrap();
        let keys = keyring();
        keys.set(IDENTITY_KEY, &format!("{}:{}", new_uuid(), "22".repeat(32))).unwrap();
        let store = PairingStore::new(dir.path(), Some(keys.clone()));
        assert_eq!(store.device("BC:26"), Some(tv));
        store.forget("BC:26").unwrap();
        assert!(PairingStore::new(dir.path(), Some(keys)).paired_ids().is_empty(), "once forgotten, the old list isn't read again");
    }

    /// a keyring that errs may still hold the identity receivers know, so a new one goes to a file instead.
    #[test]
    fn a_keyring_that_fails_to_answer_is_never_overwritten() {
        struct Flaky(Mutex<u32>);
        impl SecretStore for Flaky {
            fn get(&self, _: &str) -> std::result::Result<Option<String>, String> {
                Err("locked".into())
            }
            fn set(&self, _: &str, _: &str) -> std::result::Result<(), String> {
                *self.0.lock().unwrap() += 1;
                Ok(())
            }
            fn delete(&self, _: &str) -> std::result::Result<(), String> {
                Ok(())
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let flaky = Arc::new(Flaky(Mutex::new(0)));
        PairingStore::new(dir.path(), Some(flaky.clone())).identity().unwrap();
        assert_eq!(*flaky.0.lock().unwrap(), 0);
        assert!(dir.path().join(IDENTITY_FILE).exists());
    }
}
