//! A frame body is admitted by its writer exactly when the strict reader accepts it:
//! `frame_json` and `strict_json` share one parse and one set of bounds.
use mfn_core::v2::{
    frame_json, strict_json, ContractError, MAX_FRAME_BYTES, MAX_JSON_ARRAY, MAX_JSON_DEPTH,
    MAX_JSON_NODES, MAX_JSON_OBJECT, MAX_VECTOR_DIMENSION,
};
use serde_json::{json, Value};

fn array(length: usize) -> Value {
    json!({ "values": vec![0; length] })
}

fn object(entries: usize) -> Value {
    Value::Object((0..entries).map(|i| (i.to_string(), json!(0))).collect())
}

fn nested(depth: u32) -> Value {
    (1..depth).fold(json!([]), |inner, _| json!([inner]))
}

/// A root array of full arrays then one of `rest`: `1 + full * 8193 + 1 + rest` nodes.
fn nodes(total: usize) -> Value {
    let full = (total - 2) / (MAX_JSON_ARRAY + 1);
    let rest = total - 2 - full * (MAX_JSON_ARRAY + 1);
    let mut rows = vec![json!(vec![0; MAX_JSON_ARRAY]); full];
    rows.push(json!(vec![0; rest]));
    Value::Array(rows)
}

fn text(bytes: usize) -> Value {
    json!("x".repeat(bytes - 2))
}

/// Each bound, the largest value inside it and the smallest past it.
fn bounds() -> [(&'static str, Value, Value); 5] {
    [
        ("array", array(MAX_JSON_ARRAY), array(MAX_JSON_ARRAY + 1)),
        (
            "object",
            object(MAX_JSON_OBJECT),
            object(MAX_JSON_OBJECT + 1),
        ),
        ("depth", nested(MAX_JSON_DEPTH), nested(MAX_JSON_DEPTH + 1)),
        ("nodes", nodes(MAX_JSON_NODES), nodes(MAX_JSON_NODES + 1)),
        ("bytes", text(MAX_FRAME_BYTES), text(MAX_FRAME_BYTES + 1)),
    ]
}

#[test]
fn the_writer_admits_a_frame_exactly_when_the_strict_reader_accepts_it() {
    for (bound, inside, past) in bounds() {
        let body = frame_json(&inside).unwrap_or_else(|e| panic!("{bound}: {e}"));
        assert_eq!(body, serde_json::to_vec(&inside).unwrap(), "{bound}");
        assert_eq!(strict_json::<Value>(&body).unwrap(), inside, "{bound}");
        assert_eq!(
            frame_json(&past),
            Err(ContractError::PayloadTooLarge),
            "{bound}"
        );
        assert!(
            strict_json::<Value>(&serde_json::to_vec(&past).unwrap()).is_err(),
            "{bound}: the reader accepts what the writer refuses"
        );
    }
}

#[test]
fn the_reader_still_answers_a_collection_past_its_bound_as_invalid_json() {
    let past = serde_json::to_vec(&array(MAX_JSON_ARRAY + 1)).unwrap();
    assert_eq!(strict_json::<Value>(&past), Err(ContractError::InvalidJson));
    let past = serde_json::to_vec(&nodes(MAX_JSON_NODES + 1)).unwrap();
    assert_eq!(strict_json::<Value>(&past), Err(ContractError::InvalidJson));
    let past = serde_json::to_vec(&text(MAX_FRAME_BYTES + 1)).unwrap();
    assert_eq!(
        strict_json::<Value>(&past),
        Err(ContractError::PayloadTooLarge)
    );
}

/// "Raw arrays to 8192": an array of 8192 elements is inside the bound and an
/// embedding of the largest dimension a pool may have is one such array.
#[test]
fn an_embedding_of_the_largest_dimension_is_one_admissible_array() {
    assert_eq!(MAX_JSON_ARRAY, MAX_VECTOR_DIMENSION);
    let values: Vec<f32> = (0..MAX_VECTOR_DIMENSION)
        .map(|i| (i as f32 * 0.618_034).sin() / 91.0)
        .collect();
    let request = json!({"embedding": {"space_id": "max", "values": values}});
    let body = frame_json(&request).unwrap();
    let back: Value = strict_json(&body).unwrap();
    let read: Vec<f32> = serde_json::from_value(back["embedding"]["values"].clone()).unwrap();
    assert_eq!(read, values);
}
