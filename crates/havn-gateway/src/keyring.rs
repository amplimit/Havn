//! Credential encryption-at-rest (spec §13 Phase 3).
//!
//! Single passphrase from the `HAVN_AGE_KEY` environment variable,
//! age symmetric encryption (scrypt-based passphrase mode). Operator
//! owns the lifecycle of the key — havn never persists it.
//!
//! Design notes:
//!
//! - **Symmetric passphrase, not X25519 keypair.** Asymmetric would
//!   let encryption happen on a separate machine without the decrypt
//!   key; we don't have that use case (gateway both encrypts on
//!   write and decrypts on use). One env var is the simplest
//!   operator UX.
//! - **Key in env, ciphertext on disk.** Spec §1.6 design philosophy:
//!   "havn reads `HAVN_AGE_KEY` from env, encrypts/decrypts; never
//!   persists the key." So an attacker who steals only the SQLite
//!   file (backup leak / stolen disk image) has useless ciphertext;
//!   they need the gateway's `/proc/<pid>/environ` too.
//! - **Fail-closed boot.** If the env is missing AND credentials
//!   exist, the gateway refuses to start (better visible breakage
//!   than silent fallback to plaintext). If the env is missing AND
//!   no credentials exist (fresh install), boot OK with a warn so
//!   the operator can install the env before the first
//!   `credential add`.
//! - **Detection-by-header.** age ciphertexts begin with the magic
//!   `age-encryption.org/v1\n` line; plaintext API keys never do.
//!   That's enough to distinguish an unencrypted (legacy) row from
//!   an encrypted one without a separate state column.
//! - **Rotation deferred.** Spec doesn't require it. If we need it
//!   later, the path is a `havn credential migrate-key OLD NEW`
//!   subcommand that decrypts with OLD and re-encrypts with NEW.
//! - **Decrypted once.** age makes scrypt take about a second on the
//!   machine that encrypts, and a credential is used on every model
//!   call, so [`KeyRing::open`] keeps what it decrypted in memory, by
//!   its ciphertext, until [`KeyRing::forget`] (issue #363). A
//!   credential's key cannot be changed, only the credential removed.
//!   Agent secrets and OAuth grants keep their own values and use
//!   [`KeyRing::read`], which keeps nothing.
//! - **One at a time.** Each scrypt takes about 512 MiB at the work
//!   factor age writes, so [`KeyRing::open`], [`KeyRing::read`] and
//!   [`KeyRing::seal`] run it on a blocking thread in the ring's turn:
//!   many agents starting together decrypt one value after another, not
//!   all at once (issue #412). A credential's key, which a model call
//!   waits for, goes ahead of the rest: those wait one at a time in a
//!   lane of their own before the turn.

use age::secrecy::SecretString;
use secrecy::{ExposeSecret as _, SecretSlice};
use sha2::{Digest as _, Sha256};
use std::collections::{HashMap, HashSet};
use std::io::{Read as _, Write as _};
use std::sync::{Arc, Mutex, PoisonError};
use thiserror::Error;

fn digest(ciphertext: &[u8]) -> [u8; 32] {
    Sha256::digest(ciphertext).into()
}

/// The fixed prefix every age ciphertext begins with. We use it to
/// detect whether a stored credential row is already encrypted.
pub const AGE_HEADER: &[u8] = b"age-encryption.org/v1\n";

/// Env var name the operator uses to provide the passphrase. Held
/// here as a const so tests + the boot guard agree.
pub const ENV_VAR: &str = "HAVN_AGE_KEY";

/// The highest scrypt work factor (`N = 2^22`) decrypted. age otherwise
/// accepts at most 4 above the one it measures on the machine decrypting,
/// so a database restored on a much slower machine, or read while the
/// machine is very busy, could not be decrypted. age writes the factor
/// that takes about a second where it encrypts (19 on a current desktop),
/// and 2^22 takes 4 GiB of memory.
const MAX_WORK_FACTOR: u8 = 22;

/// How many decrypted values a key ring keeps; past it, it starts over.
const MAX_KEPT: usize = 1024;

#[derive(Debug, Error)]
#[non_exhaustive]
pub enum KeyringError {
    #[error("encryption: {0}")]
    Encrypt(String),
    #[error("decryption: {0}")]
    Decrypt(String),
    #[error("env var {ENV_VAR} not set — see deployment guide")]
    MissingEnv,
}

/// In-memory handle to the operator's passphrase, and to what
/// [`Self::open`] decrypted, which its clones share. Constructed once
/// at gateway startup; passed by reference into encrypt/decrypt
/// sites. Wraps `SecretString` so the bytes don't get logged via
/// stray `Debug` derives.
#[derive(Clone)]
pub struct KeyRing {
    passphrase: SecretString,
    opened: Arc<Opened>,
}

#[derive(Default)]
struct Opened {
    values: Mutex<Values>,
    /// Held while one value is encrypted or decrypted, by the thread
    /// doing it: scrypt at work factor 19 takes 512 MiB, so callers that
    /// all find nothing kept, as after a restart, decrypt one after
    /// another, and each value once, also when a caller stops waiting.
    turn: Arc<tokio::sync::Mutex<()>>,
    /// Held by a [`KeyRing::read`] or [`KeyRing::seal`] until it has the
    /// turn: one of them waits for the turn at a time, so an
    /// [`KeyRing::open`] waits behind at most one of them.
    lane: tokio::sync::Mutex<()>,
    #[cfg(test)]
    runs: std::sync::atomic::AtomicUsize,
    #[cfg(test)]
    running: std::sync::atomic::AtomicUsize,
    #[cfg(test)]
    most_running: std::sync::atomic::AtomicUsize,
}

#[derive(Default)]
struct Values {
    /// What each ciphertext decrypted to, or why it did not: the same
    /// ciphertext and passphrase always give the same.
    kept: HashMap<[u8; 32], Result<SecretSlice<u8>, String>>,
    /// Removed credentials' ciphertexts, not kept again by a decryption
    /// that was under way or a call still retrying.
    forgotten: HashSet<[u8; 32]>,
}

impl std::fmt::Debug for KeyRing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Never leak even the length — that's a side-channel hint
        // about the operator's key strength.
        f.debug_struct("KeyRing")
            .field("passphrase", &"<redacted>")
            .finish()
    }
}

impl KeyRing {
    /// Build from a raw passphrase. Useful in tests + when the
    /// operator passes one explicitly (e.g. a future
    /// `havn credential migrate-key`).
    pub fn from_passphrase(passphrase: impl Into<String>) -> Self {
        Self {
            passphrase: SecretString::from(passphrase.into()),
            opened: Arc::default(),
        }
    }

    /// Read `HAVN_AGE_KEY` from the process environment. Returns
    /// `MissingEnv` if unset OR set-but-empty (an empty passphrase
    /// would silently produce trivially crackable ciphertext, so we
    /// treat it the same as missing).
    pub fn load_from_env() -> Result<Self, KeyringError> {
        let raw = std::env::var(ENV_VAR).map_err(|_| KeyringError::MissingEnv)?;
        if raw.is_empty() {
            return Err(KeyringError::MissingEnv);
        }
        Ok(Self::from_passphrase(raw))
    }

    /// Encrypt `plaintext` to age ciphertext bytes. Output begins
    /// with [`AGE_HEADER`] so `is_age_ciphertext` can distinguish
    /// it from legacy plaintext rows.
    pub fn encrypt(&self, plaintext: &[u8]) -> Result<Vec<u8>, KeyringError> {
        let encryptor = age::Encryptor::with_user_passphrase(self.passphrase.clone());
        let mut out = Vec::with_capacity(plaintext.len() + 256);
        let mut writer = encryptor
            .wrap_output(&mut out)
            .map_err(|e| KeyringError::Encrypt(e.to_string()))?;
        writer
            .write_all(plaintext)
            .map_err(|e| KeyringError::Encrypt(e.to_string()))?;
        writer
            .finish()
            .map_err(|e| KeyringError::Encrypt(e.to_string()))?;
        Ok(out)
    }

    /// Decrypt age ciphertext bytes back to plaintext. Wrong-key
    /// errors and corrupted-ciphertext errors both surface as
    /// `Decrypt` — we deliberately don't distinguish them at the
    /// API surface (an attacker with access to error messages
    /// shouldn't get a "key was wrong" oracle).
    ///
    /// It runs scrypt each time, on the caller's thread, and keeps
    /// nothing; [`Self::read`] runs it in the ring's turn, [`Self::open`]
    /// also keeps.
    pub fn decrypt(&self, ciphertext: &[u8]) -> Result<Vec<u8>, KeyringError> {
        let decryptor =
            age::Decryptor::new(ciphertext).map_err(|e| KeyringError::Decrypt(e.to_string()))?;
        let mut identity = age::scrypt::Identity::new(self.passphrase.clone());
        identity.set_max_work_factor(MAX_WORK_FACTOR);
        let mut reader = decryptor
            .decrypt(std::iter::once(&identity as &dyn age::Identity))
            .map_err(|e| KeyringError::Decrypt(e.to_string()))?;
        let mut out = Vec::with_capacity(ciphertext.len());
        reader
            .read_to_end(&mut out)
            .map_err(|e| KeyringError::Decrypt(e.to_string()))?;
        Ok(out)
    }

    /// A credential's key: what was decrypted of `ciphertext` before, or
    /// [`Self::decrypt`] on a blocking thread, one value at a time. The
    /// value, or the failure, is kept until [`Self::forget`].
    pub async fn open(&self, ciphertext: &[u8]) -> Result<Vec<u8>, KeyringError> {
        let key = digest(ciphertext);
        if let Some(opened) = self.kept(&key) {
            return opened;
        }
        let turn = Arc::clone(&self.opened.turn).lock_owned().await;
        if let Some(opened) = self.kept(&key) {
            return opened;
        }
        let ciphertext = ciphertext.to_vec();
        self.in_turn(turn, KeyringError::Decrypt, move |ring| {
            let opened = ring.decrypt(&ciphertext);
            ring.keep(key, &opened);
            opened
        })
        .await
    }

    /// [`Self::decrypt`] on a blocking thread, in the ring's turn; nothing
    /// is kept. For values kept by their owner, which may change: an
    /// agent's secrets, its MCP servers' OAuth.
    pub async fn read(&self, ciphertext: &[u8]) -> Result<Vec<u8>, KeyringError> {
        let turn = self.turn_after_lane().await;
        let ciphertext = ciphertext.to_vec();
        self.in_turn(turn, KeyringError::Decrypt, move |ring| {
            ring.decrypt(&ciphertext)
        })
        .await
    }

    /// [`Self::encrypt`] on a blocking thread, in the ring's turn.
    pub async fn seal(&self, plaintext: &[u8]) -> Result<Vec<u8>, KeyringError> {
        let turn = self.turn_after_lane().await;
        let plaintext = SecretSlice::from(plaintext.to_vec());
        self.in_turn(turn, KeyringError::Encrypt, move |ring| {
            ring.encrypt(plaintext.expose_secret())
        })
        .await
    }

    /// The turn, waited for in the lane (see [`Opened::lane`]).
    async fn turn_after_lane(&self) -> tokio::sync::OwnedMutexGuard<()> {
        let _lane = self.opened.lane.lock().await;
        Arc::clone(&self.opened.turn).lock_owned().await
    }

    /// Run `work`, which runs scrypt, on a blocking thread holding `turn`
    /// until it ends, also when the caller stops waiting; `fail` says why
    /// the thread could not run it.
    async fn in_turn(
        &self,
        turn: tokio::sync::OwnedMutexGuard<()>,
        fail: fn(String) -> KeyringError,
        work: impl FnOnce(&Self) -> Result<Vec<u8>, KeyringError> + Send + 'static,
    ) -> Result<Vec<u8>, KeyringError> {
        let ring = self.clone();
        match tokio::task::spawn_blocking(move || {
            let _turn = turn;
            #[cfg(test)]
            ring.count_run();
            let done = work(&ring);
            #[cfg(test)]
            ring.opened
                .running
                .fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
            done
        })
        .await
        {
            Ok(done) => done,
            Err(e) if e.is_panic() => std::panic::resume_unwind(e.into_panic()),
            Err(e) => Err(fail(e.to_string())),
        }
    }

    #[cfg(test)]
    fn count_run(&self) {
        use std::sync::atomic::Ordering;
        self.opened.runs.fetch_add(1, Ordering::Relaxed);
        let running = self.opened.running.fetch_add(1, Ordering::SeqCst) + 1;
        self.opened
            .most_running
            .fetch_max(running, Ordering::SeqCst);
    }

    /// Drop what [`Self::open`] kept of `ciphertext`, and keep nothing of
    /// it again, for a credential that is removed.
    pub fn forget(&self, ciphertext: &[u8]) {
        let key = digest(ciphertext);
        let mut values = self.values();
        values.kept.remove(&key);
        if values.forgotten.len() >= MAX_KEPT {
            values.forgotten.clear();
        }
        values.forgotten.insert(key);
    }

    fn values(&self) -> std::sync::MutexGuard<'_, Values> {
        self.opened
            .values
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn kept(&self, key: &[u8; 32]) -> Option<Result<Vec<u8>, KeyringError>> {
        self.values().kept.get(key).map(|opened| match opened {
            Ok(plaintext) => Ok(plaintext.expose_secret().to_vec()),
            Err(e) => Err(KeyringError::Decrypt(e.clone())),
        })
    }

    fn keep(&self, key: [u8; 32], opened: &Result<Vec<u8>, KeyringError>) {
        let mut values = self.values();
        if values.forgotten.contains(&key) {
            return;
        }
        if values.kept.len() >= MAX_KEPT {
            values.kept.clear();
        }
        let opened = match opened {
            Ok(plaintext) => Ok(SecretSlice::from(plaintext.clone())),
            Err(e) => Err(e.to_string()),
        };
        values.kept.insert(key, opened);
    }

    #[cfg(test)]
    fn runs(&self) -> usize {
        self.opened.runs.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Cheap unit-equality for tests that want to assert two
    /// `KeyRing` instances were built from the same passphrase
    /// without exposing the bytes. Constant-time would be nicer
    /// but timing oracles on test code don't matter.
    #[cfg(test)]
    fn passphrase_str(&self) -> &str {
        self.passphrase.expose_secret()
    }
}

/// Returns true iff `bytes` looks like an age ciphertext (starts
/// with the magic header). Used by the startup migration to skip
/// rows that are already encrypted. False for both legacy plaintext
/// rows AND for empty/short rows — the migration treats those as
/// "encrypt me" which is the right behaviour either way (a 0-byte
/// row is malformed; we'd rather fix it than leave it).
pub fn is_age_ciphertext(bytes: &[u8]) -> bool {
    bytes.starts_with(AGE_HEADER)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used, clippy::unwrap_used)]

    use super::*;
    use std::time::Duration;

    #[test]
    fn round_trip_recovers_plaintext() {
        let ring = KeyRing::from_passphrase("a-test-passphrase-for-havn-tests");
        let pt = b"sk-ant-api03-redacted-1234567890";
        let ct = ring.encrypt(pt).expect("encrypt");
        assert_ne!(ct, pt, "ciphertext must differ from plaintext");
        assert!(is_age_ciphertext(&ct), "ciphertext should carry age header");
        let recovered = ring.decrypt(&ct).expect("decrypt");
        assert_eq!(recovered, pt);
    }

    #[test]
    fn what_age_0_11_encrypted_still_decrypts() {
        // Made by age 0.11.5 with a passphrase, as stored credentials and agent
        // secrets are, so an upgrade of age that cannot read them fails here;
        // with scrypt's work factor at 10 (2^10) rather than the one age
        // measures on the machine, which a slower machine refuses to decrypt.
        const CIPHERTEXT: &[u8] = b"age-encryption.org/v1\n-> scrypt C8J5fhqOieJm9XkCw0Wxog 10\nuUw/Byix5lakM2DrPWj69zxSf6FUgT6k+OTN/3Hunr4\n--- 0EBQPcQBdsAi9ygE+cZA/bJD7PuZS2PHiQGmQyeq0gM\n|%\x8d\xb6\x03hj\x00\x17\xde\xb15L\xda\xcd\xfa\xfe\xe9\xf8z\xa0l^\xa2t\x97\xc0\xb4W\xf9\x16\x86\x9ff\xa9ZRW]T\x01)AW\xba\xb1\n\x02\xa5w\xa4";
        let ring = KeyRing::from_passphrase("fixture passphrase");
        assert_eq!(
            ring.decrypt(CIPHERTEXT).expect("decrypt"),
            b"sk-made-by-age-0.11"
        );
    }

    #[test]
    fn encrypt_and_decrypt_keep_nothing() {
        let ring = KeyRing::from_passphrase("nothing");
        let ct = ring.encrypt(b"v1").expect("encrypt");
        assert!(ring.kept(&digest(&ct)).is_none());
        assert_eq!(ring.decrypt(&ct).expect("decrypt"), b"v1");
        assert!(ring.kept(&digest(&ct)).is_none());
    }

    #[tokio::test]
    async fn open_decrypts_once_until_forgotten() {
        let ring = KeyRing::from_passphrase("open");
        let ct = ring.encrypt(b"sk-open").expect("encrypt");
        let clone = ring.clone();
        let (a, b) = tokio::join!(ring.open(&ct), clone.open(&ct));
        assert_eq!(a.expect("open"), b"sk-open");
        assert_eq!(b.expect("open"), b"sk-open");
        assert_eq!(ring.open(&ct).await.expect("kept"), b"sk-open");
        assert_eq!(ring.runs(), 1, "two at once and one after: one scrypt");
        clone.forget(&ct);
        assert!(ring.kept(&digest(&ct)).is_none());
        assert_eq!(ring.open(&ct).await.expect("open"), b"sk-open");
        assert_eq!(ring.runs(), 2);
        assert!(
            ring.kept(&digest(&ct)).is_none(),
            "a forgotten value is not kept again"
        );
    }

    #[tokio::test]
    async fn read_and_seal_run_scrypt_one_at_a_time_and_keep_nothing() {
        let ring = KeyRing::from_passphrase("turns");
        let ct = ring.encrypt(b"sk-turns").expect("encrypt");
        let other = ring.clone();
        let (a, b, c, sealed) = tokio::join!(
            ring.read(&ct),
            other.read(&ct),
            ring.open(&ct),
            ring.seal(b"sk-sealed"),
        );
        assert_eq!(a.expect("read"), b"sk-turns");
        assert_eq!(b.expect("read"), b"sk-turns");
        assert_eq!(c.expect("open"), b"sk-turns");
        let sealed = sealed.expect("seal");
        assert_eq!(ring.runs(), 4);
        assert_eq!(
            ring.opened
                .most_running
                .load(std::sync::atomic::Ordering::SeqCst),
            1,
            "one scrypt at a time"
        );
        assert!(ring.kept(&digest(&sealed)).is_none());
        assert_eq!(ring.read(&sealed).await.expect("read"), b"sk-sealed");
        assert!(ring.kept(&digest(&sealed)).is_none(), "read keeps nothing");
        assert_eq!(ring.runs(), 5);
    }

    #[tokio::test]
    async fn a_credential_s_key_goes_ahead_of_secrets_waiting() {
        let ring = KeyRing::from_passphrase("ahead");
        let secret = ring.encrypt(b"a secret").expect("encrypt");
        let key = ring.encrypt(b"sk-ahead").expect("encrypt");
        let done = Arc::new(Mutex::new(Vec::new()));
        let mut reads = Vec::new();
        for n in 0..4 {
            let (ring, secret, done) = (ring.clone(), secret.clone(), Arc::clone(&done));
            reads.push(tokio::spawn(async move {
                ring.read(&secret).await.expect("read");
                done.lock().unwrap().push(format!("read {n}"));
            }));
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(ring.open(&key).await.expect("open"), b"sk-ahead");
        done.lock().unwrap().push("open".to_string());
        for read in reads {
            read.await.expect("read");
        }
        let done = done.lock().unwrap().clone();
        let at = done.iter().position(|d| d == "open").expect("open");
        assert!(
            at <= 2,
            "behind the one running and the one in the lane: {done:?}"
        );
    }

    #[tokio::test]
    async fn a_caller_that_stops_waiting_keeps_the_turn_until_scrypt_ends() {
        let ring = KeyRing::from_passphrase("cut");
        let ct = ring.encrypt(b"sk-cut").expect("encrypt");
        let cut = tokio::time::timeout(Duration::from_millis(1), ring.open(&ct)).await;
        assert!(cut.is_err(), "the first open is dropped while it decrypts");
        assert_eq!(ring.open(&ct).await.expect("open"), b"sk-cut");
        assert_eq!(ring.runs(), 1, "the second waited and found it kept");
    }

    #[tokio::test]
    async fn a_value_forgotten_while_it_is_decrypted_is_not_kept() {
        let ring = KeyRing::from_passphrase("forget");
        let ct = ring.encrypt(b"sk-gone").expect("encrypt");
        let cut = tokio::time::timeout(Duration::from_millis(1), ring.open(&ct)).await;
        assert!(cut.is_err());
        ring.forget(&ct);
        drop(Arc::clone(&ring.opened.turn).lock_owned().await);
        assert!(ring.kept(&digest(&ct)).is_none());
    }

    #[tokio::test]
    async fn open_keeps_a_failure() {
        let ct = KeyRing::from_passphrase("right")
            .encrypt(b"x")
            .expect("encrypt");
        let wrong = KeyRing::from_passphrase("wrong");
        assert!(matches!(
            wrong.open(&ct).await,
            Err(KeyringError::Decrypt(_))
        ));
        assert!(matches!(
            wrong.open(&ct).await,
            Err(KeyringError::Decrypt(_))
        ));
        assert_eq!(wrong.runs(), 1, "the same ciphertext fails the same way");
    }

    #[test]
    fn ciphertexts_are_non_deterministic() {
        // age uses random salt + nonce per encryption; same plaintext
        // under same passphrase MUST yield different ciphertext bytes.
        // If this ever fails, the crate has regressed catastrophically.
        let ring = KeyRing::from_passphrase("k");
        let pt = b"hello";
        let a = ring.encrypt(pt).expect("a");
        let b = ring.encrypt(pt).expect("b");
        assert_ne!(a, b, "age ciphertexts MUST be non-deterministic");
    }

    #[test]
    fn wrong_passphrase_fails() {
        let writer = KeyRing::from_passphrase("correct");
        let reader = KeyRing::from_passphrase("wrong");
        let ct = writer.encrypt(b"secret").expect("encrypt");
        let r = reader.decrypt(&ct);
        assert!(matches!(r, Err(KeyringError::Decrypt(_))));
    }

    #[test]
    fn corrupt_ciphertext_fails() {
        let ring = KeyRing::from_passphrase("k");
        let mut ct = ring.encrypt(b"data").expect("encrypt");
        // Flip a byte deep in the ciphertext (past the header).
        let i = ct.len() - 4;
        ct[i] ^= 0xff;
        let r = ring.decrypt(&ct);
        assert!(matches!(r, Err(KeyringError::Decrypt(_))));
    }

    #[test]
    fn legacy_plaintext_does_not_look_like_age_ciphertext() {
        // The header detection is the linchpin of the startup
        // migration: any realistic plaintext API key must NOT begin
        // with the age magic. Sample a few common provider key
        // prefixes to be safe.
        for k in [
            &b"sk-ant-api03-..."[..],
            &b"sk-..."[..],
            &b"sk-or-..."[..], // openrouter
            &b"AKIA..."[..],   // aws-style (unrelated, just paranoia)
        ] {
            assert!(
                !is_age_ciphertext(k),
                "plaintext {:?} must not look like ciphertext",
                std::str::from_utf8(k).unwrap_or("?")
            );
        }
    }

    #[test]
    fn header_constant_matches_actual_output() {
        // Defends against a future age version silently changing the
        // header — would break our migration detection.
        let ring = KeyRing::from_passphrase("k");
        let ct = ring.encrypt(b"x").expect("encrypt");
        assert!(
            ct.starts_with(AGE_HEADER),
            "AGE_HEADER constant out of sync with the age crate"
        );
    }

    #[test]
    fn debug_does_not_leak_passphrase() {
        let ring = KeyRing::from_passphrase("super-secret-do-not-leak");
        let dbg = format!("{ring:?}");
        assert!(!dbg.contains("super-secret-do-not-leak"));
        assert!(dbg.contains("redacted"));
    }

    #[test]
    fn load_from_env_missing_returns_missing_env() {
        // Use a definitely-unset name (env::remove_var semantics differ
        // across test orderings; safest is to load a name we control
        // for this test that we KNOW is unset).
        // SAFETY: single-threaded test; env mutation OK.
        unsafe {
            std::env::remove_var(ENV_VAR);
        }
        let r = KeyRing::load_from_env();
        assert!(matches!(r, Err(KeyringError::MissingEnv)));
    }

    #[test]
    fn passphrase_str_round_trips_for_test_assertion() {
        let ring = KeyRing::from_passphrase("abc");
        assert_eq!(ring.passphrase_str(), "abc");
    }
}
