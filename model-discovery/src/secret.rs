//! API keys, kept in a credential [`Store`] such as the OS keychain, then
//! in the process environment. A key is never written to a settings file,
//! a cache or a log: those hold only its [`KeyName`].
//!
//! [`Keychain`] looks a key up in its store first, and in the environment
//! variable of the same name when the store has none or cannot be read.
//! A machine with no credential store, such as a headless Linux box,
//! takes its keys from the environment alone. There is never a plaintext
//! fallback. Where a key is comes back as a [`KeyStatus`], which never
//! holds the key.

use std::fmt;

use secrecy::{ExposeSecret, SecretString};
use serde::{Deserialize, Serialize};

/// The name a key is kept under, such as `ANTHROPIC_API_KEY`: a keychain
/// entry's account and an environment variable's name.
///
/// A name is letters, digits and `_`, not starting with a digit. Keys
/// themselves have `-` in them, so a key pasted where its name belongs is
/// refused rather than written to a settings file.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct KeyName(String);

impl KeyName {
    /// The name as text.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for KeyName {
    type Error = anyhow::Error;

    fn try_from(name: String) -> anyhow::Result<Self> {
        let mut chars = name.chars();
        let valid = chars
            .next()
            .is_some_and(|first| first.is_ascii_alphabetic() || first == '_')
            && chars.all(|c| c.is_ascii_alphanumeric() || c == '_');
        if valid {
            Ok(Self(name))
        } else {
            // Not the text itself: it may be a key.
            Err(anyhow::anyhow!(
                "a key name is letters, digits and _, such as ANTHROPIC_API_KEY \
                 (is that the key itself?)"
            ))
        }
    }
}

impl std::str::FromStr for KeyName {
    type Err = anyhow::Error;

    fn from_str(name: &str) -> anyhow::Result<Self> {
        Self::try_from(name.to_string())
    }
}

impl From<KeyName> for String {
    fn from(name: KeyName) -> Self {
        name.0
    }
}

impl fmt::Display for KeyName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Where a key is. Never the key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub enum KeyStatus {
    /// In the credential store.
    InKeychain,
    /// Not in the store, but in the environment.
    InEnvironment,
    /// Nowhere.
    Missing,
    /// The store could not be read, and the environment has no key.
    Unavailable(String),
}

/// A credential store, holding one key for each [`KeyName`].
pub trait Store: Send + Sync {
    /// The key stored under `name`, or `None` when none is.
    ///
    /// # Errors
    ///
    /// When the store is unavailable or fails.
    fn read(&self, name: &KeyName) -> anyhow::Result<Option<SecretString>>;

    /// Store `key` under `name`, replacing any key stored there.
    ///
    /// # Errors
    ///
    /// When the store is unavailable or fails.
    fn write(&self, name: &KeyName, key: &SecretString) -> anyhow::Result<()>;

    /// Remove the key stored under `name`. A key not stored is removed
    /// already.
    ///
    /// # Errors
    ///
    /// When the store is unavailable or fails.
    fn delete(&self, name: &KeyName) -> anyhow::Result<()>;
}

/// Where keys come from when a request needs one.
pub trait Keys: Send + Sync {
    /// The key named `name`, or `None` when there is none.
    ///
    /// # Errors
    ///
    /// When there is no knowing: the store failed and the environment
    /// could not be read.
    fn key(&self, name: &KeyName) -> anyhow::Result<Option<SecretString>>;
}

/// The process environment: a key is the variable of its name.
#[derive(Debug, Clone, Copy, Default)]
pub struct Environment;

impl Keys for Environment {
    fn key(&self, name: &KeyName) -> anyhow::Result<Option<SecretString>> {
        Ok(std::env::var(name.as_str())
            .ok()
            .map(SecretString::from)
            .filter(present))
    }
}

/// The keys in a [`Store`], then in the process environment. An empty key
/// counts as none.
#[derive(Debug, Clone, Copy, Default)]
pub struct Keychain<S>(pub S);

impl<S: Store> Keychain<S> {
    /// Where the key named `name` is: in the store, in the environment, or
    /// nowhere. A store that fails is unavailable, unless the environment
    /// holds the key.
    pub fn status(&self, name: &KeyName) -> KeyStatus {
        match self.0.read(name) {
            Ok(Some(key)) if present(&key) => KeyStatus::InKeychain,
            _ if matches!(Environment.key(name), Ok(Some(_))) => KeyStatus::InEnvironment,
            Ok(_) => KeyStatus::Missing,
            Err(error) => KeyStatus::Unavailable(format!("{error:#}")),
        }
    }

    /// Store `key` under `name`, replacing any key stored there.
    ///
    /// # Errors
    ///
    /// When the store is unavailable or fails.
    pub fn store(&self, name: &KeyName, key: &SecretString) -> anyhow::Result<()> {
        self.0.write(name, key)
    }

    /// Remove the key stored under `name`, if there is one.
    ///
    /// # Errors
    ///
    /// When the store is unavailable or fails.
    pub fn remove(&self, name: &KeyName) -> anyhow::Result<()> {
        self.0.delete(name)
    }
}

impl<S: Store> Keys for Keychain<S> {
    /// The stored key, unless it is empty or missing or the store failed,
    /// and otherwise the environment's.
    fn key(&self, name: &KeyName) -> anyhow::Result<Option<SecretString>> {
        match self.0.read(name) {
            Ok(Some(key)) if present(&key) => Ok(Some(key)),
            _ => Environment.key(name),
        }
    }
}

/// Whether `key` counts as a key: an empty one counts as none.
fn present(key: &SecretString) -> bool {
    !key.expose_secret().is_empty()
}

/// The OS credential store: the macOS Keychain, the Windows Credential
/// Manager or the Linux Secret Service, through `keyring`. Each key is an
/// entry whose service is the application's (see [`os::Os::new`]) and
/// whose account is the key's name.
///
/// An [`os::Os`] asks the OS for each key at most once: the macOS Keychain
/// may ask the user for their password on every read, so a key that has
/// been read, written or removed is remembered, in memory only, by that
/// `Os` and its clones. A key changed by another process is seen by a new
/// `Os`.
#[cfg(feature = "os-keychain")]
pub mod os {
    use std::collections::HashMap;
    use std::fmt;
    use std::sync::{Arc, Mutex};

    use keyring::Entry;
    use secrecy::{ExposeSecret, SecretString};

    use super::{KeyName, Keychain, Store};

    /// The OS credential store, holding one application's keys. Clones
    /// share the keys already read.
    #[derive(Clone)]
    pub struct Os {
        service: String,
        /// Each key asked for so far: `None` when the store has none.
        /// Shared by clones, so that a key is asked for once however many
        /// of them read it.
        known: Arc<Mutex<HashMap<KeyName, Option<SecretString>>>>,
    }

    impl fmt::Debug for Os {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.debug_struct("Os")
                .field("service", &self.service)
                .finish_non_exhaustive()
        }
    }

    impl Os {
        /// The keys stored under `service`: the application's identifier,
        /// such as `com.example.my-app`. Applications that share a service
        /// share their keys.
        pub fn new(service: impl Into<String>) -> Self {
            Self {
                service: service.into(),
                known: Arc::default(),
            }
        }

        /// Remember that the store holds `key` under `name`.
        fn remember(&self, name: &KeyName, key: Option<SecretString>) {
            self.known
                .lock()
                .expect("the known keys are never left half-written")
                .insert(name.clone(), key);
        }

        /// The service every key's entry is stored under.
        pub fn service(&self) -> &str {
            &self.service
        }

        fn entry(&self, name: &KeyName) -> anyhow::Result<Entry> {
            Entry::new(&self.service, name.as_str()).map_err(failed)
        }
    }

    /// The keys `service` holds in the OS credential store, then the
    /// process environment.
    pub fn keychain(service: impl Into<String>) -> Keychain<Os> {
        Keychain(Os::new(service))
    }

    /// What `keyring` says went wrong, which describes the store and
    /// never the secret, with what to do if there is no store at all.
    fn failed(error: keyring::Error) -> anyhow::Error {
        let hint = matches!(
            error,
            keyring::Error::PlatformFailure(_) | keyring::Error::NoStorageAccess(_)
        )
        .then_some(
            "the OS credential store is unavailable: set the key's environment variable, \
             such as ANTHROPIC_API_KEY, instead",
        );
        let error = anyhow::Error::new(error);
        match hint {
            Some(hint) => error.context(hint),
            None => error.context("credential store error"),
        }
    }

    /// Run `act` on a thread of its own. On Linux, `keyring` talks to
    /// the Secret Service through an async runtime of its own, which
    /// panics if it is started on a thread already running one, as any
    /// caller inside an async task is. A fresh thread never is.
    fn apart<T: Send>(act: impl FnOnce() -> T + Send) -> T {
        std::thread::scope(|scope| scope.spawn(act).join()).expect("a keychain call does not panic")
    }

    impl Store for Os {
        /// The key remembered for `name`, or else the OS's, asked for
        /// once. A failed read is not remembered, so it is asked again.
        fn read(&self, name: &KeyName) -> anyhow::Result<Option<SecretString>> {
            // Held across the OS call, so that readers of the same key wait
            // for one answer rather than each ask (and each prompt).
            let mut known = self
                .known
                .lock()
                .expect("the known keys are never left half-written");
            if let Some(key) = known.get(name) {
                return Ok(key.clone());
            }
            let key = apart(|| match self.entry(name)?.get_password() {
                Ok(key) => Ok(Some(SecretString::from(key))),
                Err(keyring::Error::NoEntry) => Ok(None),
                Err(error) => Err(failed(error)),
            })?;
            known.insert(name.clone(), key.clone());
            Ok(key)
        }

        fn write(&self, name: &KeyName, key: &SecretString) -> anyhow::Result<()> {
            apart(|| {
                self.entry(name)?
                    .set_password(key.expose_secret())
                    .map_err(failed)
            })?;
            self.remember(name, Some(key.clone()));
            Ok(())
        }

        fn delete(&self, name: &KeyName) -> anyhow::Result<()> {
            apart(|| match self.entry(name)?.delete_credential() {
                Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
                Err(error) => Err(failed(error)),
            })?;
            self.remember(name, None);
            Ok(())
        }
    }

    #[cfg(test)]
    mod tests {
        use secrecy::{ExposeSecret, SecretString};

        use super::Os;
        use crate::secret::{KeyName, Store};

        /// A key one clone knows is read by another without asking the OS,
        /// which in CI has no store to ask.
        #[test]
        fn clones_share_the_keys_already_read() {
            let os = Os::new("model-discovery-test");
            let name = "MODEL_DISCOVERY_TEST_SHARED_KEY"
                .parse::<KeyName>()
                .unwrap();
            os.remember(&name, Some(SecretString::from("sk-shared")));
            let key = os.clone().read(&name).unwrap().unwrap();
            assert_eq!(key.expose_secret(), "sk-shared");
            os.remember(&name, None);
            assert!(os.clone().read(&name).unwrap().is_none());
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    /// The OS store can be asked from inside an async task. With no
    /// Secret Service (as in CI) it is unavailable, never a panic.
    #[cfg(feature = "os-keychain")]
    #[tokio::test]
    async fn the_os_store_can_be_asked_from_inside_an_async_task() {
        let name = name("MODEL_DISCOVERY_TEST_UNSET_KEY");
        let status = super::os::keychain("model-discovery-test").status(&name);
        assert!(
            matches!(status, KeyStatus::Missing | KeyStatus::Unavailable(_)),
            "{status:?}"
        );
    }

    use std::collections::HashMap;
    use std::sync::Mutex;

    use super::*;

    /// A store in memory, which fails every call once it has an error.
    #[derive(Default)]
    pub(crate) struct Fake {
        keys: Mutex<HashMap<KeyName, String>>,
        error: Mutex<Option<String>>,
    }

    impl Fake {
        fn fail(&self, error: &str) {
            *self.error.lock().unwrap() = Some(error.to_string());
        }

        fn failed(&self) -> anyhow::Result<()> {
            match self.error.lock().unwrap().clone() {
                Some(error) => Err(anyhow::anyhow!(error)),
                None => Ok(()),
            }
        }
    }

    impl Store for Fake {
        fn read(&self, name: &KeyName) -> anyhow::Result<Option<SecretString>> {
            self.failed()?;
            Ok(self
                .keys
                .lock()
                .unwrap()
                .get(name)
                .map(|key| SecretString::from(key.as_str())))
        }

        fn write(&self, name: &KeyName, key: &SecretString) -> anyhow::Result<()> {
            self.failed()?;
            let key = key.expose_secret().to_string();
            self.keys.lock().unwrap().insert(name.clone(), key);
            Ok(())
        }

        fn delete(&self, name: &KeyName) -> anyhow::Result<()> {
            self.failed()?;
            self.keys.lock().unwrap().remove(name);
            Ok(())
        }
    }

    pub(crate) fn name(name: &str) -> KeyName {
        name.parse().unwrap()
    }

    fn secret(key: &str) -> SecretString {
        SecretString::from(key)
    }

    const UNAVAILABLE: &str = "the OS credential store is unavailable: no Secret Service";

    /// A variable no test sets.
    const UNSET: &str = "MODEL_DISCOVERY_TEST_UNSET_KEY";

    #[test]
    fn a_key_name_refuses_what_looks_like_a_key_without_echoing_it() {
        assert_eq!(name("ANTHROPIC_API_KEY").as_str(), "ANTHROPIC_API_KEY");
        assert_eq!(name("_x1").as_str(), "_x1");
        for bad in ["", "1KEY", "sk-ant-api03-secret", "A B"] {
            let error = bad.parse::<KeyName>().unwrap_err().to_string();
            assert!(bad.is_empty() || !error.contains(bad), "{error}");
        }
        let refused = serde_yaml_ng::from_str::<KeyName>("sk-ant-api03-secret");
        assert!(!refused.unwrap_err().to_string().contains("secret"));
    }

    #[test]
    fn a_stored_key_comes_before_the_environment() {
        let keychain = Keychain(Fake::default());
        // Cargo sets this variable.
        let cargo = name("CARGO_PKG_NAME");
        let found = keychain.key(&cargo).unwrap().unwrap();
        assert_eq!(found.expose_secret(), env!("CARGO_PKG_NAME"));
        keychain.store(&cargo, &secret("stored")).unwrap();
        assert_eq!(
            keychain.key(&cargo).unwrap().unwrap().expose_secret(),
            "stored"
        );
    }

    #[test]
    fn an_empty_stored_key_counts_as_none() {
        let keychain = Keychain(Fake::default());
        keychain.store(&name(UNSET), &secret("")).unwrap();
        assert!(keychain.key(&name(UNSET)).unwrap().is_none());
        assert_eq!(keychain.status(&name(UNSET)), KeyStatus::Missing);
    }

    #[test]
    fn a_key_is_stored_found_and_removed() {
        let keychain = Keychain(Fake::default());
        let unset = name(UNSET);
        assert_eq!(keychain.status(&unset), KeyStatus::Missing);
        keychain.store(&unset, &secret("sk-test")).unwrap();
        assert_eq!(keychain.status(&unset), KeyStatus::InKeychain);
        keychain.remove(&unset).unwrap();
        keychain.remove(&unset).unwrap();
        assert_eq!(keychain.status(&unset), KeyStatus::Missing);
        assert_eq!(
            keychain.status(&name("CARGO_PKG_NAME")),
            KeyStatus::InEnvironment
        );
    }

    #[test]
    fn a_store_that_fails_is_unavailable_unless_the_environment_holds_the_key() {
        let keychain = Keychain(Fake::default());
        keychain.0.fail(UNAVAILABLE);
        let status = keychain.status(&name(UNSET));
        assert!(
            matches!(&status, KeyStatus::Unavailable(shown) if shown == UNAVAILABLE),
            "{status:?}"
        );
        assert_eq!(
            keychain.status(&name("CARGO_PKG_NAME")),
            KeyStatus::InEnvironment
        );
        // A failed store falls through to the environment.
        assert!(keychain.key(&name("CARGO_PKG_NAME")).unwrap().is_some());
        assert!(keychain.store(&name("A"), &secret("b")).is_err());
    }

    #[test]
    fn a_key_never_shows_in_a_status_or_debug_output() {
        let keychain = Keychain(Fake::default());
        let sentinel = "sk-test-sentinel";
        keychain.store(&name(UNSET), &secret(sentinel)).unwrap();
        let shown = [
            format!("{:?}", keychain.status(&name(UNSET))),
            format!("{:?}", keychain.key(&name(UNSET))),
            format!("{:?}", keychain.0.read(&name(UNSET))),
        ];
        for shown in shown {
            assert!(!shown.contains(sentinel), "{shown}");
        }
    }
}
