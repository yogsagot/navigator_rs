//! Base64, the standard alphabet with padding: what OSC 52 carries, and what
//! a shell's `base64` reads and writes.  Python's `base64` module; std has
//! none, and two functions are all that is needed.

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// `data` in base64, padded to a multiple of four.
pub fn encode(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let bytes = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let group = u32::from(bytes[0]) << 16 | u32::from(bytes[1]) << 8 | u32::from(bytes[2]);
        for (index, shift) in [18, 12, 6, 0].into_iter().enumerate() {
            if index <= chunk.len() {
                out.push(ALPHABET[(group >> shift & 0x3F) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// What `text` encodes, read the way Python's `b64decode(validate=False)`
/// reads it: anything outside the alphabet is passed over, and the padding
/// ends it.  `None` when what is left cannot be base64 -- a single character
/// over a multiple of four.
pub fn decode(text: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() / 4 * 3);
    let (mut group, mut count) = (0u32, 0);
    for &byte in text {
        if byte == b'=' {
            break;
        }
        let Some(value) = ALPHABET.iter().position(|&letter| letter == byte) else {
            continue;
        };
        group = group << 6 | value as u32;
        count += 1;
        if count == 4 {
            out.extend([(group >> 16) as u8, (group >> 8) as u8, group as u8]);
            (group, count) = (0, 0);
        }
    }
    match count {
        0 => {}
        2 => out.push((group >> 4) as u8),
        3 => out.extend([(group >> 10) as u8, (group >> 2) as u8]),
        _ => return None,
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_round_trips_every_length() {
        let data: Vec<u8> = (0..=255).collect();
        for length in 0..40 {
            assert_eq!(
                decode(encode(&data[..length]).as_bytes()).unwrap(),
                &data[..length]
            );
        }
    }

    #[test]
    fn it_reads_what_python_writes() {
        assert_eq!(encode("héllo".as_bytes()), "aMOpbGxv");
        assert_eq!(encode(b"hi"), "aGk=");
        assert_eq!(decode(b"aGk=").unwrap(), b"hi");
        assert_eq!(decode(b"aG\nk=").unwrap(), b"hi");
        assert_eq!(decode(b"a"), None);
    }
}
