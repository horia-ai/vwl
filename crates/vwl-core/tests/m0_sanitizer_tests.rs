use vwl_core::sanitizer::{Sanitizer, SecretKind};

// Fake credentials assembled at runtime so this file itself carries no scannable secrets.
fn gh() -> String {
    format!("{}_{}", "ghp", "A1b2C3d4E5f6G7h8I9j0K1l2M3n4O5p6Q7r8")
}
fn aws() -> String {
    format!("{}{}", "AKIA", "IOSFODNN7EXAMPLE")
}
fn stripe() -> String {
    format!("{}_{}_{}", "sk", "live", "4eC39HqLyjWDarjtT1zdp7dc")
}
fn pem() -> String {
    format!(
        "-----BEGIN {} KEY-----\nMIIEvQIBADANBgkqhkiG9w0BAQEFAASC\nabc123==\n-----END {} KEY-----",
        "RSA PRIVATE", "RSA PRIVATE"
    )
}

#[test]
fn test_known_credential_formats_are_redacted_and_reported() {
    let s = Sanitizer::new();
    let input = format!(
        "token={} aws {} stripe {}\n{}\nAuthorization: Bearer abcdef0123456789abcdef\n",
        gh(),
        aws(),
        stripe(),
        pem()
    );
    let out = s.sanitize(&input);
    for secret in [
        gh(),
        aws(),
        stripe(),
        "MIIEvQIBADANBgkqhkiG9w0BAQEFAASC".to_string(),
        "abcdef0123456789abcdef".to_string(),
    ] {
        assert!(!out.text.contains(&secret), "leaked {secret}: {}", out.text);
    }
    let kinds: Vec<_> = out.findings.iter().map(|f| f.kind).collect();
    for k in [
        SecretKind::GithubToken,
        SecretKind::AwsAccessKey,
        SecretKind::ProviderApiKey,
        SecretKind::PrivateKeyBlock,
        SecretKind::AuthorizationHeader,
    ] {
        assert!(kinds.contains(&k), "missing {:?} in {:?}", k, kinds);
    }
    assert!(out.text.contains("[REDACTED:"));
}

#[test]
fn test_key_value_secrets_are_redacted_but_digests_are_kept() {
    let s = Sanitizer::new();
    let key_hex = "9f".repeat(32);
    let digest = "sha256:".to_string() + &"ab".repeat(32);
    let out = s.sanitize(&format!(
        "signing_key = {key_hex}\ndigest {digest}\nnote: seed: ok"
    ));
    assert!(!out.text.contains(&key_hex));
    assert!(
        out.text.contains(&digest),
        "digests must survive: {}",
        out.text
    );
}

#[test]
fn test_seed_phrase_after_context_is_redacted() {
    let s = Sanitizer::new();
    let phrase =
        "abandon ability able about above absent absorb abstract absurd abuse access accident";
    let out = s.sanitize(&format!("recovery phrase: {phrase}"));
    assert!(!out.text.contains("abandon ability"), "{}", out.text);
    assert!(out
        .findings
        .iter()
        .any(|f| f.kind == SecretKind::SeedPhrase));
}

#[test]
fn test_registered_runtime_secrets_are_redacted_exactly_even_if_unformatted() {
    let mut s = Sanitizer::new();
    s.register_secret("correct-horse-battery-staple");
    s.register_secret("x"); // too short to register safely
    let out = s.sanitize("passphrase was correct-horse-battery-staple and x marks");
    assert!(!out.text.contains("correct-horse-battery-staple"));
    assert!(out.text.contains("x marks"));
    assert!(out
        .findings
        .iter()
        .any(|f| f.kind == SecretKind::RegisteredSecret));
}

#[test]
fn test_home_paths_are_pseudonymized() {
    let s = Sanitizer::new();
    let out = s.sanitize("error at /Users/alice/projects/x/src/main.rs and /home/bob/.config/y");
    assert!(
        !out.text.contains("alice") && !out.text.contains("bob"),
        "{}",
        out.text
    );
    assert!(out.text.contains("~/projects/x/src/main.rs"));
}

#[test]
fn test_assert_clean_refuses_disclosure_of_secrets_and_allows_clean_text() {
    let s = Sanitizer::new();
    assert!(s.assert_clean("plain diagnostics, exit=1").is_ok());
    let err = s
        .assert_clean(&format!("leak {}", gh()))
        .unwrap_err()
        .to_string();
    assert!(err.contains("SECRET_DETECTED"), "{err}");
}

#[test]
fn test_sanitize_is_idempotent_and_self_test_passes() {
    let s = Sanitizer::new();
    let once = s.sanitize(&format!("x {}", gh()));
    let twice = s.sanitize(&once.text);
    assert_eq!(once.text, twice.text);
    assert!(Sanitizer::self_test().is_ok());
}
