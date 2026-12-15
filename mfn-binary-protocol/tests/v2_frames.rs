use mfn_binary_protocol::v2::*;
use mfn_core::v2::{ContractError, MAX_FRAME_BYTES, MAX_JSON_ARRAY};
use serde_json::{json, Value};
use std::io::{Cursor, Read};

fn hex(text: &str) -> Vec<u8> {
    text.as_bytes()
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
        .collect()
}

#[test]
fn language_neutral_ping_fixture_has_exact_framing() {
    let fixture: Value =
        serde_json::from_str(include_str!("../../docs/contracts/v2-golden.json")).unwrap();
    let frame = hex(fixture["ping_frame_hex"].as_str().unwrap());
    assert_eq!(encode_frame(&fixture["ping"]).unwrap(), frame);
    let request: Request = decode_frame(&frame).unwrap();
    for layer in 1..=5 {
        request
            .validate(layer, mfn_core::current_timestamp())
            .unwrap();
    }
}

struct Fragmented {
    bytes: Cursor<Vec<u8>>,
}

impl Read for Fragmented {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        let length = buffer.len().min(1);
        self.bytes.read(&mut buffer[..length])
    }
}

#[test]
fn fragmented_and_coalesced_unicode_frames_preserve_boundaries() {
    let first = json!({"quoted": "\"escaped\\\n", "unicode": "memory 🧠", "braces": "[{}]"});
    let second = json!({"different": true});
    let frames = [
        encode_frame(&first).unwrap(),
        encode_frame(&second).unwrap(),
    ]
    .concat();
    let mut reader = Fragmented {
        bytes: Cursor::new(frames),
    };
    assert_eq!(read_frame::<_, Value>(&mut reader).unwrap(), first);
    assert_eq!(read_frame::<_, Value>(&mut reader).unwrap(), second);
}

/// What a sender encodes, the receiver's strict reader accepts: the same bounds on both
/// sides, so an oversize frame is refused where it is built and not by a closed connection.
#[test]
fn a_frame_the_reader_would_refuse_is_not_encoded() {
    let widest = json!({"values": vec![0_u8; MAX_JSON_ARRAY]});
    let frame = encode_frame(&widest).unwrap();
    assert_eq!(decode_frame::<Value>(&frame).unwrap(), widest);
    let too_wide = json!({"values": vec![0_u8; MAX_JSON_ARRAY + 1]});
    let nine_legal_arrays = json!({"vectors": vec![vec![0_u8; MAX_JSON_ARRAY]; 9]});
    for refused in [too_wide, nine_legal_arrays] {
        assert!(matches!(
            encode_frame(&refused),
            Err(ProtocolError::Contract(ContractError::PayloadTooLarge))
        ));
    }
}

#[test]
fn bounds_are_checked_before_payload_allocation() {
    for size in [0, MAX_FRAME_BYTES + 1, u32::MAX as usize] {
        let mut reader = Cursor::new((size as u32).to_le_bytes());
        assert!(matches!(
            read_frame::<_, Value>(&mut reader),
            Err(ProtocolError::InvalidLength(_))
        ));
    }
    let frame = encode_frame(&json!({"ok": 1})).unwrap();
    for length in 0..frame.len() {
        assert!(decode_frame::<Value>(&frame[..length]).is_err());
    }
    assert!(decode_frame::<Value>(&[frame.as_slice(), &[0]].concat()).is_err());
}

#[test]
fn depth_and_utf8_limits_are_not_bypassed_by_string_escaping() {
    let deep = format!("{}0{}", "[".repeat(33), "]".repeat(33));
    let frame = [
        (deep.len() as u32).to_le_bytes().to_vec(),
        deep.into_bytes(),
    ]
    .concat();
    assert!(matches!(
        decode_frame::<Value>(&frame),
        Err(ProtocolError::Contract(ContractError::InvalidJson))
    ));
    let malformed = [1_u32.to_le_bytes().to_vec(), vec![255]].concat();
    assert!(decode_frame::<Value>(&malformed).is_err());
    let escaped = json!({"content": "\\\"[[[[{{{"});
    assert_eq!(
        decode_frame::<Value>(&encode_frame(&escaped).unwrap()).unwrap(),
        escaped
    );
}

#[tokio::test]
async fn async_frames_handle_bytewise_delivery_and_truncation() {
    use tokio::io::AsyncWriteExt;
    let expected = json!({"v2": "fragmented"});
    let frame = encode_frame(&expected).unwrap();
    let (mut sender, mut receiver) = tokio::io::duplex(1);
    let writer = tokio::spawn(async move {
        for byte in frame {
            sender.write_all(&[byte]).await.unwrap();
        }
    });
    assert_eq!(
        read_frame_async::<_, Value>(&mut receiver).await.unwrap(),
        expected
    );
    writer.await.unwrap();
    assert!(read_frame_async::<_, Value>(&mut receiver).await.is_err());
}
