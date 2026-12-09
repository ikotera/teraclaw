#![allow(clippy::unwrap_used)]

use serde_json::Value;
use teraclaw_core::{
    SecretString,
    credentials::{CredentialStore, MemoryCredentials},
};
use teraclaw_zeroclaw::{
    config::GatewayAuth,
    pairing::{PairError, interpret_pair_response},
};

#[test]
fn environment_precedes_storage_and_is_not_written() {
    let store = MemoryCredentials::default();
    let auth = GatewayAuth::from_lookup(|key| match key {
        "TERACLAW_ZEROCLAW_TOKEN" => Some("override".into()),
        _ => None,
    })
    .unwrap();
    assert_eq!(store.get(&auth.account()).unwrap(), None);
    store
        .set(&auth.account(), &SecretString::new("stored"))
        .unwrap();
    assert_eq!(
        auth.resolve(&store).unwrap(),
        Some(SecretString::new("override"))
    );
    let no_env = GatewayAuth::from_lookup(|_| None).unwrap();
    assert_eq!(
        no_env.resolve(&store).unwrap(),
        Some(SecretString::new("stored"))
    );
    store.delete(&auth.account()).unwrap();
    assert_eq!(no_env.resolve(&store).unwrap(), None);
}

#[test]
fn environment_override_bypasses_a_denied_store() {
    use teraclaw_core::credentials::CredentialError;
    struct Denied;
    impl CredentialStore for Denied {
        fn get(&self, _: &str) -> Result<Option<SecretString>, CredentialError> {
            Err(CredentialError)
        }
        fn set(&self, _: &str, _: &SecretString) -> Result<(), CredentialError> {
            Err(CredentialError)
        }
        fn delete(&self, _: &str) -> Result<(), CredentialError> {
            Err(CredentialError)
        }
    }
    let without = GatewayAuth::from_lookup(|_| None).unwrap();
    assert_eq!(without.resolve(&Denied), Err(CredentialError));
    let with =
        GatewayAuth::from_lookup(|key| (key == "TERACLAW_ZEROCLAW_TOKEN").then(|| "test".into()))
            .unwrap();
    assert_eq!(with.resolve(&Denied), Ok(Some(SecretString::new("test"))));
}

#[test]
fn recorded_pair_responses_and_untrusted_errors() {
    let response = |record: &str| {
        let v: Value = serde_json::from_str(record).unwrap();
        let r = &v["response"];
        interpret_pair_response(
            r["status"].as_u64().unwrap() as u16,
            &r["body"].to_string(),
            None,
        )
    };
    assert_eq!(
        response(include_str!(
            "../../../docs/s0/zeroclaw/recordings/rest_02_pair_wrong_code_403.json"
        )),
        Err(PairError::InvalidCode)
    );
    assert_eq!(
        response(include_str!(
            "../../../docs/s0/zeroclaw/recordings/rest_03_admin_paircode_new.json"
        )),
        Err(PairError::InvalidResponse)
    );
    let secret = response(include_str!(
        "../../../docs/s0/zeroclaw/recordings/rest_04_pair_ok.json"
    ))
    .unwrap();
    assert_eq!(secret.expose(), "<REDACTED>");
    assert!(!format!("{secret:?}").contains(secret.expose()));
    assert_eq!(
        interpret_pair_response(429, r#"{"retry_after":17}"#, None),
        Err(PairError::RateLimited(Some(17)))
    );
    let err = interpret_pair_response(200, "sensitive-server-body", None).unwrap_err();
    assert!(!format!("{err:?} {err}").contains("sensitive-server-body"));
}
