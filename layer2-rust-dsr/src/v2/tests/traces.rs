//! Finding an embedding in stored bytes: as little-endian f32 values at any
//! byte offset (within a cosine of it, so a rounded or rescaled copy is
//! found too), or as the decimal text of two of its values in a row.

/// A stored copy this close (cosine) to a vector counts as that vector.
const CLOSE: f64 = 0.999;

/// The forms of inputs `x_1..x_n` (in learning order) a mapping could
/// keep: each input, and each input minus the running mean of the first
/// `k` inputs (every `k`), at unit length, as the centre it was placed by.
pub(crate) fn forms(inputs: &[Vec<f32>]) -> Vec<Vec<f32>> {
    let dimensions = inputs.first().map_or(0, Vec::len);
    let mut out: Vec<Vec<f32>> = inputs.iter().map(|x| unit(x)).collect();
    let mut mean = vec![0.0f64; dimensions];
    for (count, input) in inputs.iter().enumerate() {
        let rate = 1.0 / (count + 1) as f64;
        for (m, &x) in mean.iter_mut().zip(input) {
            *m += (f64::from(x) - *m) * rate;
        }
        for other in inputs {
            let centred: Vec<f32> = other
                .iter()
                .zip(&mean)
                .map(|(&x, m)| (f64::from(x) - m) as f32)
                .collect();
            if centred.iter().any(|&value| value != 0.0) {
                out.push(unit(&centred));
            }
        }
    }
    out
}

fn unit(values: &[f32]) -> Vec<f32> {
    let length = values
        .iter()
        .map(|&v| f64::from(v) * f64::from(v))
        .sum::<f64>()
        .sqrt();
    values
        .iter()
        .map(|&v| (f64::from(v) / length) as f32)
        .collect()
}

/// The values at `offset`, if every one is finite and not all are zero (a
/// window starting with a zero is skipped at once: no component of a
/// stored direction is exactly zero, and empty pages are long).
fn window(bytes: &[u8], offset: usize, length: usize) -> Option<Vec<f64>> {
    let at = |offset: usize| {
        let chunk = [
            bytes[offset],
            bytes[offset + 1],
            bytes[offset + 2],
            bytes[offset + 3],
        ];
        f32::from_le_bytes(chunk)
    };
    let first = at(offset);
    if first == 0.0 || !first.is_finite() || first.abs() > 1e6 {
        return None;
    }
    let mut values = Vec::with_capacity(length);
    for index in 0..length {
        let value = at(offset + 4 * index);
        if !value.is_finite() || value.abs() > 1e6 {
            return None;
        }
        values.push(f64::from(value));
    }
    values.iter().any(|&v| v != 0.0).then_some(values)
}

fn close(values: &[f64], target: &[f32]) -> bool {
    let dot: f64 = values
        .iter()
        .zip(target)
        .map(|(a, &b)| a * f64::from(b))
        .sum();
    let length = values.iter().map(|v| v * v).sum::<f64>().sqrt();
    dot / length > CLOSE
}

/// The first byte offset at which `bytes` holds one of `targets` (all of
/// one length) as little-endian f32 values.
pub(crate) fn binary_copy(bytes: &[u8], targets: &[Vec<f32>]) -> Option<usize> {
    let length = targets.first()?.len();
    let last = bytes.len().checked_sub(4 * length)?;
    (0..=last).find(|&offset| {
        window(bytes, offset, length)
            .is_some_and(|values| targets.iter().any(|target| close(&values, target)))
    })
}

/// Whether `bytes` holds two consecutive values of one of `targets` as the
/// decimal text a JSON writer gives them.
pub(crate) fn text_copy(bytes: &[u8], targets: &[Vec<f32>]) -> bool {
    let text = String::from_utf8_lossy(bytes);
    targets.iter().any(|target| {
        (target.windows(2)).any(|pair| text.contains(&format!("{},{}", pair[0], pair[1])))
    })
}

fn base64_symbol(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'+' || byte == b'/' || byte == b'='
}

/// Every run of at least 12 base64 symbols in `bytes`, decoded (a run cut
/// to a whole number of 4-symbol groups; one that does not decode is left
/// out): what a JSON journal carries as base64 strings.
pub(crate) fn decoded(bytes: &[u8]) -> Vec<u8> {
    use base64::{engine::general_purpose::STANDARD, Engine as _};
    let runs = bytes.split(|&byte| !base64_symbol(byte));
    let runs = runs.filter(|run| run.len() >= 12);
    runs.flat_map(|run| {
        STANDARD
            .decode(&run[..run.len() / 4 * 4])
            .unwrap_or_default()
    })
    .collect()
}

#[test]
fn a_stored_copy_is_found_at_any_offset_and_as_text() {
    let target = unit(&[0.3, -0.2, 0.9, 0.1]);
    let mut bytes = vec![7u8, 1, 2];
    bytes.extend(target.iter().flat_map(|v| (v * 2.0).to_le_bytes()));
    assert_eq!(binary_copy(&bytes, std::slice::from_ref(&target)), Some(3));
    let other = unit(&[0.3, 0.2, -0.9, 0.1]);
    assert_eq!(binary_copy(&bytes, std::slice::from_ref(&other)), None);
    let text = format!("[{},{},{}]", target[0], target[1], target[2]);
    assert!(text_copy(text.as_bytes(), std::slice::from_ref(&target)));
    assert!(!text_copy(text.as_bytes(), &[other]));
    use base64::{engine::general_purpose::STANDARD, Engine as _};
    let journal = format!("{{\"value\":\"{}\"}}", STANDARD.encode(&bytes));
    assert_eq!(
        binary_copy(&decoded(journal.as_bytes()), &[target]),
        Some(3)
    );
}
