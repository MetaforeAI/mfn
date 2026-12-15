use mfn_core::v2::{bounded_json, ContractError};
use serde_json::json;

#[test]
fn serialization_rejects_oversize_during_writing_and_preserves_valid_json() {
    let value = json!({"content": "escaped\" 🧠"});
    let bytes = serde_json::to_vec(&value).unwrap();
    assert_eq!(bounded_json(&value, bytes.len()).unwrap(), bytes);
    assert_eq!(
        bounded_json(&value, bytes.len() - 1),
        Err(ContractError::PayloadTooLarge)
    );
    assert_eq!(
        bounded_json(&json!("x".repeat(100_000)), 128),
        Err(ContractError::PayloadTooLarge)
    );
}

#[test]
fn unambiguous_json_rejects_nested_and_escaped_duplicate_keys() {
    for body in [
        r#"{"id":1,"id":2}"#,
        r#"{"payload":{"id":1,"i\u0064":2}}"#,
        r#"[{"duplicate":1,"duplicate":2}]"#,
    ] {
        assert!(mfn_core::v2::strict_json::<serde_json::Value>(body.as_bytes()).is_err());
    }
    let body = br#"{"escaped":"a\nb\"c","number":18446744073709551615,"fraction":0.25,"negative":-4,"bool":true,"null":null,"array":[1]}"#;
    let actual = mfn_core::v2::strict_json::<serde_json::Value>(body).unwrap();
    assert_eq!(
        actual,
        serde_json::from_slice::<serde_json::Value>(body).unwrap()
    );
    let deep = format!("{}0{}", "[".repeat(33), "]".repeat(33));
    assert!(mfn_core::v2::strict_json::<serde_json::Value>(deep.as_bytes()).is_err());
}
