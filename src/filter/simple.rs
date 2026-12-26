//! The small filters: `ASCIIHexDecode`, `ASCII85Decode`, `RunLengthDecode` and `LZWDecode`.

use super::{check_size, Output};
use crate::error::Result;
use crate::parser::{hex_digit, is_space};

pub fn hex(data: &[u8]) -> Output {
    let end = data.iter().position(|&byte| byte == b'>').unwrap_or(data.len());
    let digits: Vec<u8> = data[..end].iter().copied().filter_map(hex_digit).collect();
    let pair = |pair: &[u8]| pair[0] << 4 | pair.get(1).copied().unwrap_or(0);
    let is_damaged = data[..end].iter().any(|&b| hex_digit(b).is_none() && !is_space(b));
    Output { data: digits.chunks(2).map(pair).collect(), is_damaged }
}

pub fn ascii85(data: &[u8]) -> Output {
    let mut out = Vec::with_capacity(data.len() / 5 * 4);
    let mut is_damaged = false;
    let mut group = 0u32;
    let mut count = 0;
    // Some files have this mark, which belongs to another variant.
    let start = data.iter().position(|&byte| !is_space(byte)).unwrap_or(0);
    let data = data[start..].strip_prefix(b"<~").unwrap_or(&data[start..]);
    for &byte in data {
        match byte {
            b'~' => break,
            b'z' if count == 0 => out.extend([0; 4]),
            b'!'..=b'u' => {
                group = group.wrapping_mul(85).wrapping_add(u32::from(byte - b'!'));
                count += 1;
                if count == 5 {
                    out.extend(group.to_be_bytes());
                    (group, count) = (0, 0);
                }
            }
            _ => is_damaged |= !is_space(byte),
        }
    }
    if count > 1 {
        for _ in count..5 {
            group = group.wrapping_mul(85).wrapping_add(84);
        }
        out.extend(&group.to_be_bytes()[..count - 1]);
    }
    Output { data: out, is_damaged }
}

pub fn run_length(mut data: &[u8], limit: usize) -> Result<Output> {
    let mut out = Vec::new();
    while let Some((&length, rest)) = data.split_first() {
        let length = usize::from(length);
        match length {
            0..128 => {
                let (part, rest) = rest.split_at(rest.len().min(length + 1));
                out.extend(part);
                data = rest;
            }
            128 => break,
            _ => {
                let Some((&byte, rest)) = rest.split_first() else {
                    return Ok(Output { data: out, is_damaged: true });
                };
                out.resize(out.len() + 257 - length, byte);
                data = rest;
            }
        }
        check_size(out.len(), limit)?;
    }
    Ok(Output { data: out, is_damaged: false })
}

/// `early` is whether codes get longer one code earlier than they need to.
pub fn lzw(data: &[u8], early: bool, limit: usize) -> Result<Output> {
    const CLEAR: usize = 256;
    const END: usize = 257;
    const MAX_CODES: usize = 4096;
    let mut out: Vec<u8> = Vec::new();
    // Where in `out` the text of each code from 258 on starts, and how long it is.
    let mut texts: Vec<(usize, usize)> = Vec::new();
    let mut last: Option<(usize, usize)> = None;
    let mut is_damaged = false;
    let (mut buffer, mut count) = (0u32, 0);
    let mut width = 9;
    for &byte in data {
        buffer = buffer << 8 | u32::from(byte);
        count += 8;
        if count < width {
            continue;
        }
        count -= width;
        let code = (buffer >> count) as usize & ((1 << width) - 1);
        if code == END {
            return Ok(Output { data: out, is_damaged });
        }
        if code == CLEAR {
            texts.clear();
            last = None;
            width = 9;
            continue;
        }
        let start = out.len();
        // Each code adds a text: the last one and the byte that follows.
        if let Some((start, length)) = last.filter(|_| texts.len() + 258 < MAX_CODES) {
            texts.push((start, length + 1));
        }
        if code < CLEAR {
            out.push(code as u8);
        } else if let Some(&(from, length)) = texts.get(code - 258) {
            check_size(start + length, limit)?;
            // The text may go on into what is being written.
            if from + length <= start {
                out.extend_from_within(from..from + length);
            } else {
                for i in from..from + length {
                    out.push(out[i]);
                }
            }
        } else {
            is_damaged = true;
            break;
        }
        check_size(out.len(), limit)?;
        last = Some((start, out.len() - start));
        let next = texts.len() + 259 + usize::from(early);
        width = match next {
            0..=512 => 9,
            513..=1024 => 10,
            1025..=2048 => 11,
            _ => 12,
        };
    }
    Ok(Output { data: out, is_damaged })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_filters() {
        assert_eq!(hex(b"43 61 6C\n7> rest").data, b"Calp");
        assert_eq!(ascii85(b"<~87cURD]i,\"Ebo80~>").data, b"Hello World!");
        assert_eq!(ascii85(b"z87cUR\nDZ~>").data, b"\0\0\0\0Hello");
        assert!(ascii85(b"87\x7fcUR").is_damaged);
    }

    #[test]
    fn run_lengths() {
        assert_eq!(
            run_length(&[2, b'a', b'b', b'c', 254, b'd', 128, 9], 99).unwrap().data,
            b"abcddd"
        );
        assert!(run_length(&[129, 0], 10).is_err());
    }

    #[test]
    fn lzw_example() {
        // From the specification.
        let data = [0x80, 0x0b, 0x60, 0x50, 0x22, 0x0c, 0x0c, 0x85, 0x01];
        let expected = [45, 45, 45, 45, 45, 65, 45, 45, 45, 66];
        assert_eq!(lzw(&data, true, 99).unwrap().data, expected);
    }
}
