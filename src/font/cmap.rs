//! Tables that turn the codes in strings into characters.

use crate::object::{Dict, Object};
use crate::parser::{Parser, Token};
use crate::text::utf16;

/// What a code stands for.
#[derive(Clone, Debug, PartialEq)]
enum Target {
    /// The number of a character in the font.
    Number(u32),
    Text(String),
}

/// Codes from the first to the last stand for the target and those after it.
#[derive(Clone, Debug)]
struct Range {
    first: u32,
    last: u32,
    target: Target,
}

#[derive(Clone, Debug, Default)]
pub struct CMap {
    /// How codes can look: the number of bytes, and the first and the last one.
    spaces: Vec<(usize, u32, u32)>,
    /// Sorted by the first code.
    ranges: Vec<Range>,
    pub is_vertical: bool,
}

/// Reads the bytes of a code as a number.
fn code(bytes: &[u8]) -> u32 {
    bytes.iter().take(4).fold(0, |code, &byte| code << 8 | u32::from(byte))
}

impl CMap {
    /// Two bytes for each code, which is the number of the character.
    pub fn identity(is_vertical: bool) -> CMap {
        let range = Range { first: 0, last: 0xffff, target: Target::Number(0) };
        CMap { spaces: vec![(2, 0, 0xffff)], ranges: vec![range], is_vertical }
    }

    /// The codes are the text in UTF-16.
    pub fn unicode() -> CMap {
        let range = Range { first: 0, last: 0xffff, target: Target::Text("\0".into()) };
        CMap { ranges: vec![range], ..CMap::default() }
    }

    /// Reads a table out of a stream. `base` is for codes that it does not have.
    pub fn read(data: &[u8], base: Option<CMap>) -> CMap {
        let mut map = base.unwrap_or_default();
        let old = std::mem::take(&mut map.ranges);
        let mut parser = Parser::for_contents(data);
        let mut operands: Vec<Object> = Vec::new();
        while let Some(token) = parser.token() {
            let word = match token {
                Token::Object(object) => {
                    operands.push(object);
                    continue;
                }
                Token::Keyword(word) => word,
            };
            match word {
                b"endcodespacerange" => {
                    for pair in operands.as_chunks::<2>().0 {
                        if let (Some(low), Some(high)) = (pair[0].as_string(), pair[1].as_string())
                        {
                            if (1..=4).contains(&low.len()) {
                                map.spaces.push((low.len(), code(low), code(high)));
                            }
                        }
                    }
                }
                b"endcidchar" | b"endbfchar" => {
                    for pair in operands.as_chunks::<2>().0 {
                        map.add(&pair[0], &pair[0], &pair[1]);
                    }
                }
                b"endcidrange" | b"endbfrange" => {
                    for part in operands.as_chunks::<3>().0 {
                        map.add(&part[0], &part[1], &part[2]);
                    }
                }
                b"def" => {
                    if let [.., Object::Name(name), Object::Integer(value)] = &operands[..] {
                        if name == "WMode" {
                            map.is_vertical = *value == 1;
                        }
                    }
                }
                _ => {}
            }
            operands.clear();
        }
        // Sorting keeps the order of ranges with the same start, and the last one counts.
        map.ranges.splice(0..0, old);
        map.ranges.sort_by_key(|range| range.first);
        map
    }

    fn add(&mut self, first: &Object, last: &Object, target: &Object) {
        let (Some(first), Some(last)) = (first.as_string(), last.as_string()) else { return };
        let (first, last) = (code(first), code(last));
        match target {
            Object::Array(targets) => {
                for (code, target) in (first..=last).zip(targets) {
                    let Some(target) = target_of(target) else { continue };
                    self.ranges.push(Range { first: code, last: code, target });
                }
            }
            _ => {
                let Some(target) = target_of(target) else { return };
                self.ranges.push(Range { first, last, target });
            }
        }
    }

    /// Takes the next code off a string. There must be a byte.
    pub fn next_code(&self, data: &mut &[u8]) -> u32 {
        // Each byte has to be in the range.
        let fits = |value: u32, &(length, low, high): &(usize, u32, u32)| {
            (0..length).all(|i| {
                let byte = |code: u32| code >> (8 * i) & 0xff;
                (byte(low)..=byte(high)).contains(&byte(value))
            })
        };
        let length = (1..=data.len().min(4)).find(|&length| {
            let value = code(&data[..length]);
            self.spaces.iter().any(|space| space.0 == length && fits(value, space))
        });
        let shortest = || self.spaces.iter().map(|space| space.0).min().unwrap_or(1);
        let length = length.unwrap_or_else(shortest).min(data.len());
        let (bytes, rest) = data.split_at(length);
        *data = rest;
        code(bytes)
    }

    fn find(&self, code: u32) -> Option<(&Target, u32)> {
        let after = self.ranges.partition_point(|range| range.first <= code);
        let range = self.ranges[..after].last().filter(|range| code <= range.last)?;
        Some((&range.target, code - range.first))
    }

    /// The number of the character for a code.
    pub fn number(&self, code: u32) -> Option<u32> {
        match self.find(code)? {
            (Target::Number(number), offset) => number.checked_add(offset),
            _ => None,
        }
    }

    /// The text for a code.
    pub fn text(&self, code: u32) -> Option<String> {
        match self.find(code)? {
            (Target::Text(text), 0) => Some(text.clone()),
            (Target::Text(text), offset) => {
                // Only the last character changes.
                let mut text = text.clone();
                let last = u32::from(text.pop()?);
                text.push(char::from_u32(last.checked_add(offset)?)?);
                Some(text)
            }
            _ => None,
        }
    }
}

fn target_of(object: &Object) -> Option<Target> {
    match object {
        Object::Integer(number) => Some(Target::Number(u32::try_from(*number).ok()?)),
        // Some files have one byte instead of two.
        Object::String(text) if text.len() == 1 => {
            Some(Target::Text(char::from(text[0]).to_string()))
        }
        Object::String(text) => Some(Target::Text(utf16(text, u16::from_be_bytes))),
        _ => None,
    }
}

/// How the codes of the tables look that every program is expected to know.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Known {
    /// UTF-16, so the text is known as well.
    Utf16,
    /// One byte, or two if the first one is in certain ranges.
    Mixed([(u8, u8); 2]),
    TwoBytes,
}

impl Known {
    pub fn from_name(name: &str) -> Known {
        let has = |part| name.contains(part);
        if has("UTF16") || has("UCS2") {
            Known::Utf16
        } else if has("RKSJ") {
            Known::Mixed([(0x81, 0x9f), (0xe0, 0xfc)])
        } else if ["EUC", "GBK", "GBpc", "B5", "ETen", "HKscs", "KSC"].iter().any(|part| has(part))
        {
            Known::Mixed([(0x81, 0xfe), (0x81, 0xfe)])
        } else {
            Known::TwoBytes
        }
    }

    /// Takes the next code off a string. There must be a byte. Also returns its text, if known.
    pub fn next_code(self, data: &mut &[u8]) -> (u32, Option<String>) {
        let is_first = |ranges: [(u8, u8); 2]| {
            ranges.iter().any(|&(low, high)| (low..=high).contains(&data[0]))
        };
        let length = match self {
            Known::Utf16 if (0xd8..0xdc).contains(&data[0]) => 4,
            Known::Mixed(ranges) if !is_first(ranges) => 1,
            _ => 2,
        };
        let (bytes, rest) = data.split_at(length.min(data.len()));
        *data = rest;
        let text = match self {
            Known::Utf16 => Some(utf16(bytes, u16::from_be_bytes)),
            Known::Mixed(_) if bytes[0] < 0x80 && length == 1 => {
                Some(char::from(bytes[0]).to_string())
            }
            _ => None,
        };
        (code(bytes), text)
    }
}

/// Whether the dictionary of a stream with a table says that text goes from top to bottom.
pub fn is_vertical(dict: &Dict) -> bool {
    dict.get("WMode").as_integer() == Some(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tables() {
        let data = b"/WMode 1 def 2 begincodespacerange <00> <7f> <8140> <9ffc> endcodespacerange
            2 beginbfchar <01> <00660069> <8141> <d83dde00> endbfchar
            2 beginbfrange <20> <22> <0041> <8150> <8152> [<3042> <3044>] endbfrange
            1 begincidrange <30> <39> 100 endcidrange";
        let map = CMap::read(data, None);
        assert!(map.is_vertical);
        let mut string = &b"\x01\x81\x41\x22\x81\x51\x35\x81\x52"[..];
        let mut codes = Vec::new();
        while !string.is_empty() {
            codes.push(map.next_code(&mut string));
        }
        assert_eq!(codes, [1, 0x8141, 0x22, 0x8151, 0x35, 0x8152]);
        let texts: Vec<_> = codes.iter().map(|&code| map.text(code).unwrap_or_default()).collect();
        assert_eq!(texts, ["fi", "😀", "C", "い", "", ""]);
        assert_eq!(map.number(0x35), Some(105));
    }

    #[test]
    fn known_tables() {
        let mut string = &b"A\x82\xa0"[..];
        let known = Known::from_name("90ms-RKSJ-H");
        assert_eq!(known.next_code(&mut string), (0x41, Some("A".into())));
        assert_eq!(known.next_code(&mut string), (0x82a0, None));
        let known = Known::from_name("UniJIS-UTF16-H");
        assert_eq!(known.next_code(&mut &b"\x30\x42"[..]).1.unwrap(), "あ");
    }
}
