use super::*;
use tempfile::TempDir;

#[test]
fn empty_password_key_matches_chromium_constant() {
  // Locks the constant against the value Chromium hardcodes in encryptor.cc.
  assert_eq!(derive_key(b"", POSIX_ITERATIONS), EMPTY_PASSWORD_KEY);
}

#[test]
fn peanuts_key_matches_known_vector() {
  // PBKDF2-HMAC-SHA1("peanuts", "saltysalt", 1, 16). Any drift here silently
  // breaks every Linux `--password-store=basic` import.
  assert_eq!(
    derive_key(POSIX_FALLBACK_PASSWORD, POSIX_ITERATIONS),
    [
      0xfd, 0x62, 0x1f, 0xe5, 0xa2, 0xb4, 0x02, 0x53, 0x9d, 0xfa, 0x14, 0x7c, 0xa9, 0x27, 0x27,
      0x78
    ]
  );
  assert_eq!(
    derive_key(POSIX_FALLBACK_PASSWORD, POSIX_ITERATIONS),
    POSIX_FALLBACK_KEY
  );
}

fn key_bytes(key: &CryptoKey) -> Vec<u8> {
  match key {
    CryptoKey::Aes128Cbc(k) => k.to_vec(),
    CryptoKey::Aes256Gcm(k) => k.to_vec(),
  }
}

#[test]
fn the_key_file_format_and_the_tag_choose_the_key_on_every_host() {
  let raw = [0x42u8; GCM_KEY_LEN];
  let password = b"bG9jYWwtcGFzc3dvcmQhIQ==";

  assert!(matches!(key_for_tag(&raw, b"v10"), Some(CryptoKey::Aes256Gcm(k)) if k == raw));
  assert!(matches!(
    key_for_tag(password, b"v10"),
    Some(CryptoKey::Aes128Cbc(k)) if k == derive_key(password, MAC_ITERATIONS)
  ));
  assert!(matches!(
    key_for_tag(password, b"v11"),
    Some(CryptoKey::Aes128Cbc(k)) if k == derive_key(password, POSIX_ITERATIONS)
  ));
  assert!(matches!(
    key_for_tag(&raw, b"v11"),
    Some(CryptoKey::Aes128Cbc(k)) if k == derive_key(&raw, POSIX_ITERATIONS)
  ));
  // One byte short of a raw key is a password.
  assert!(matches!(
    key_for_tag(&raw[..31], b"v10"),
    Some(CryptoKey::Aes128Cbc(_))
  ));
  assert!(key_for_tag(&raw, b"v20").is_none());
  assert!(key_for_tag(b"", b"v10").is_none());
}

#[test]
fn every_key_carries_chromiums_fallbacks() {
  let cbc = CryptoKey::Aes128Cbc([1u8; 16]);
  let keys: Vec<Vec<u8>> = cbc.with_fallbacks().iter().map(key_bytes).collect();
  assert_eq!(
    keys,
    vec![
      vec![1u8; 16],
      EMPTY_PASSWORD_KEY.to_vec(),
      POSIX_FALLBACK_KEY.to_vec()
    ]
  );
  // A raw key file's v10 records can be AES-128-CBC under PBKDF2 of the raw
  // bytes, or under Linux's fixed password.
  let raw = [1u8; 32];
  let keys: Vec<Vec<u8>> = CryptoKey::Aes256Gcm(raw)
    .with_fallbacks()
    .iter()
    .map(key_bytes)
    .collect();
  assert_eq!(
    keys,
    vec![
      raw.to_vec(),
      derive_key(&raw, MAC_ITERATIONS).to_vec(),
      POSIX_FALLBACK_KEY.to_vec()
    ]
  );
}

#[test]
fn a_key_file_from_another_os_is_kept_and_written_with() {
  // Both Chromium formats, on whichever host runs this: a profile synced from
  // another OS must keep its key, or every record it already holds is lost.
  let raw = vec![0x42u8; GCM_KEY_LEN];
  let password = b"bG9jYWwtcGFzc3dvcmQhIQ==".to_vec();
  for contents in [raw, password] {
    let dir = TempDir::new().unwrap();
    std::fs::write(dir.path().join(KEY_FILE_NAME), &contents).unwrap();

    let target = TargetKey::ensure(dir.path()).expect("an existing key file is usable");
    assert_eq!(
      std::fs::read(dir.path().join(KEY_FILE_NAME)).unwrap(),
      contents,
      "an existing key file must never be replaced"
    );

    let sealed = target.encrypt(b"value").expect("encrypt");
    let (tag, body) = sealed.split_at(3);
    assert_eq!(tag, TargetKey::host_tag());
    let key = key_for_tag(&contents, tag).expect("the tag is served");
    assert_eq!(key.decrypt(body).expect("decrypt"), b"value");
  }
}

#[test]
fn an_empty_key_file_is_replaced_with_a_new_one() {
  let dir = TempDir::new().unwrap();
  std::fs::write(dir.path().join(KEY_FILE_NAME), b"").unwrap();
  TargetKey::ensure(dir.path()).expect("mint");
  assert!(!std::fs::read(dir.path().join(KEY_FILE_NAME))
    .unwrap()
    .is_empty());
}

#[test]
fn cbc_round_trip() {
  let key = CryptoKey::Aes128Cbc(derive_key(b"hunter2", MAC_ITERATIONS));
  let sealed = key.encrypt(b"session-token").expect("encrypt");
  assert_eq!(key.decrypt(&sealed).expect("decrypt"), b"session-token");
}

#[test]
fn cbc_round_trip_empty_plaintext() {
  let key = CryptoKey::Aes128Cbc(derive_key(b"hunter2", MAC_ITERATIONS));
  let sealed = key.encrypt(b"").expect("encrypt");
  // PKCS7 always emits a full padding block, so this must not be empty.
  assert_eq!(sealed.len(), 16);
  assert!(key.decrypt(&sealed).expect("decrypt").is_empty());
}

#[test]
fn gcm_round_trip_with_fresh_nonce_each_time() {
  let key = CryptoKey::Aes256Gcm([7u8; 32]);
  let a = key.encrypt(b"session-token").expect("encrypt");
  let b = key.encrypt(b"session-token").expect("encrypt");
  assert_ne!(a, b, "nonce must be random per call");
  assert_eq!(key.decrypt(&a).expect("decrypt"), b"session-token");
  assert_eq!(key.decrypt(&b).expect("decrypt"), b"session-token");
}

#[test]
fn gcm_rejects_tampered_ciphertext() {
  let key = CryptoKey::Aes256Gcm([7u8; 32]);
  let mut sealed = key.encrypt(b"session-token").expect("encrypt");
  let last = sealed.len() - 1;
  sealed[last] ^= 0xff;
  assert!(key.decrypt(&sealed).is_none());
}

#[test]
fn target_key_is_stable_across_calls() {
  let dir = TempDir::new().unwrap();
  let first = TargetKey::ensure(dir.path()).expect("mint");
  let sealed = first.encrypt(b"value").expect("encrypt");

  let second = TargetKey::ensure(dir.path()).expect("reuse");
  // Re-running import over the same directory must not orphan what the
  // previous run wrote.
  let key_file = std::fs::read(dir.path().join(KEY_FILE_NAME)).unwrap();
  let reloaded = TargetKey::from_file_contents(&key_file).expect("reload");
  assert_eq!(
    reloaded.encrypt(b"probe").map(|v| v[..3].to_vec()),
    second.encrypt(b"probe").map(|v| v[..3].to_vec())
  );

  let mut keyring = SourceKeyring::default();
  let contents = std::fs::read(dir.path().join(KEY_FILE_NAME)).unwrap();
  install_host_key(&mut keyring, &contents);
  match keyring.decrypt(&sealed) {
    Decrypted::Value(v) => assert_eq!(v, b"value"),
    _ => panic!("target key must round-trip through the source keyring"),
  }
}

#[test]
fn minted_key_matches_wayfern_file_format() {
  let dir = TempDir::new().unwrap();
  TargetKey::ensure(dir.path()).expect("mint");
  let contents = std::fs::read(dir.path().join(KEY_FILE_NAME)).unwrap();

  assert_eq!(
    contents.len(),
    32,
    "Fury's key provider takes a 32-byte key on every OS"
  );

  #[cfg(unix)]
  {
    use std::os::unix::fs::PermissionsExt;
    let mode = std::fs::metadata(dir.path().join(KEY_FILE_NAME))
      .unwrap()
      .permissions()
      .mode();
    assert_eq!(mode & 0o777, 0o600);
  }
}

#[test]
fn unknown_tag_is_treated_as_plaintext_not_as_loss() {
  let keyring = SourceKeyring::default();
  assert!(matches!(
    keyring.decrypt(b"plain cookie value"),
    Decrypted::NotEncrypted
  ));
}

#[test]
fn app_bound_records_are_flagged_unrecoverable() {
  let keyring = SourceKeyring::default();
  let mut sealed = b"v20".to_vec();
  sealed.extend_from_slice(&[0u8; 40]);
  assert!(matches!(keyring.decrypt(&sealed), Decrypted::Unrecoverable));
  assert!(
    keyring.saw_app_bound.get(),
    "v20 must be reported to the user, not silently dropped"
  );
}

#[test]
fn missing_key_for_known_tag_is_unrecoverable() {
  let keyring = SourceKeyring::default();
  let mut sealed = b"v10".to_vec();
  sealed.extend_from_slice(&[0u8; 32]);
  assert!(matches!(keyring.decrypt(&sealed), Decrypted::Unrecoverable));
}

#[test]
fn empty_password_fallback_recovers_the_record() {
  // A record sealed with the empty-password key must still open when the
  // keyring holds a different primary key, mirroring Chromium.
  let sealed_body = CryptoKey::Aes128Cbc(EMPTY_PASSWORD_KEY)
    .encrypt(b"legacy")
    .unwrap();
  let mut stored = b"v10".to_vec();
  stored.extend_from_slice(&sealed_body);

  let keyring = SourceKeyring {
    v10: Some(CryptoKey::Aes128Cbc(derive_key(b"a different key", 1003))),
    ..Default::default()
  };
  match keyring.decrypt(&stored) {
    Decrypted::Value(v) => assert_eq!(v, b"legacy"),
    _ => panic!("empty-password fallback must be attempted"),
  }
}

#[test]
fn peanuts_fallback_recovers_the_record() {
  let sealed_body = CryptoKey::Aes128Cbc(POSIX_FALLBACK_KEY)
    .encrypt(b"linux")
    .unwrap();
  let mut stored = b"v10".to_vec();
  stored.extend_from_slice(&sealed_body);

  let keyring = SourceKeyring {
    v10: Some(CryptoKey::Aes128Cbc(derive_key(b"a different key", 1003))),
    ..Default::default()
  };
  match keyring.decrypt(&stored) {
    Decrypted::Value(v) => assert_eq!(v, b"linux"),
    _ => panic!("peanuts fallback must be attempted"),
  }
}

/// Load the host-format key into a keyring under the host tag, for tests
/// that need to verify what we wrote is what Fury will read.
fn install_host_key(keyring: &mut SourceKeyring, contents: &[u8]) {
  keyring.f10 = Some(CryptoKey::Aes256Gcm(fury_key(contents)));
}

#[test]
fn rekey_seals_old_cookies_again_for_fury_and_leaves_foreign_rows() {
  use sha2::{Digest, Sha256};
  let dir = TempDir::new().unwrap();
  let db = dir.path().join("Cookies");
  let raw = [0x42u8; GCM_KEY_LEN];
  let conn = rusqlite::Connection::open(&db).unwrap();
  conn
    .execute_batch("CREATE TABLE cookies (host_key TEXT, encrypted_value BLOB)")
    .unwrap();
  let mut plain = Sha256::digest(b".example.com").to_vec();
  plain.extend_from_slice(b"kept");
  let mut ours = b"v10".to_vec();
  ours.extend(CryptoKey::Aes256Gcm(raw).encrypt(&plain).unwrap());
  let mut foreign = b"v10".to_vec();
  foreign.extend(CryptoKey::Aes256Gcm([9u8; 32]).encrypt(&plain).unwrap());
  for value in [&ours, &foreign] {
    conn
      .execute(
        "INSERT INTO cookies VALUES ('.example.com', ?1)",
        rusqlite::params![value],
      )
      .unwrap();
  }
  drop(conn);

  assert_eq!(rekey_cookies(&db, &raw).unwrap(), 1);
  let conn = rusqlite::Connection::open(&db).unwrap();
  let values: Vec<Vec<u8>> = conn
    .prepare("SELECT encrypted_value FROM cookies ORDER BY rowid")
    .unwrap()
    .query_map([], |row| row.get(0))
    .unwrap()
    .map(Result::unwrap)
    .collect();
  assert_eq!(&values[0][..3], FURY_TAG);
  let key = key_for_tag(&raw, FURY_TAG).unwrap();
  assert_eq!(key.decrypt(&values[0][3..]).unwrap(), plain);
  assert_eq!(values[1], foreign, "a row the key file does not open stays");
  assert_eq!(rekey_cookies(&db, &raw).unwrap(), 0, "already f10");
}

#[test]
fn fury_key_is_the_raw_file_or_a_stretched_password() {
  let raw = [7u8; GCM_KEY_LEN];
  assert_eq!(fury_key(&raw), raw);
  let password = b"bG9jYWwtcGFzc3dvcmQhIQ==";
  assert_ne!(fury_key(password), [0u8; 32]);
  assert_eq!(fury_key(password), fury_key(password));
  use sha2::{Digest, Sha256};
  let plain_hash: [u8; 32] = Sha256::digest(password).into();
  assert_ne!(fury_key(password), plain_hash, "stretched, not a bare hash");
}

#[test]
fn rekey_seals_saved_passwords_again_only_for_a_raw_key() {
  let dir = TempDir::new().unwrap();
  let db = dir.path().join("Login Data");
  let raw = [0x24u8; GCM_KEY_LEN];
  let conn = rusqlite::Connection::open(&db).unwrap();
  conn
    .execute_batch("CREATE TABLE logins (password_value BLOB)")
    .unwrap();
  let mut old = b"v10".to_vec();
  old.extend(CryptoKey::Aes256Gcm(raw).encrypt(b"s3cret").unwrap());
  conn
    .execute("INSERT INTO logins VALUES (?1)", rusqlite::params![old])
    .unwrap();
  drop(conn);
  assert_eq!(rekey_logins(&db, b"a password key file").unwrap(), 0);
  assert_eq!(rekey_logins(&db, &raw).unwrap(), 1);
  let value: Vec<u8> = rusqlite::Connection::open(&db)
    .unwrap()
    .query_row("SELECT password_value FROM logins", [], |row| row.get(0))
    .unwrap();
  assert_eq!(&value[..3], FURY_TAG);
  let key = key_for_tag(&raw, FURY_TAG).unwrap();
  assert_eq!(key.decrypt(&value[3..]).unwrap(), b"s3cret");
}
