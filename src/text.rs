//! The encodings of text outside of pages.

/// What `PDFDocEncoding` has from 0x18 on.
const LOW: [char; 8] = ['˘', 'ˇ', 'ˆ', '˙', '˝', '˛', '˚', '˜'];

/// The same from 0x80 on. The rest is Latin-1.
const HIGH: [char; 33] = [
    '•', '†', '‡', '…', '—', '–', 'ƒ', '⁄', '‹', '›', '−', '‰', '„', '“', '”', '‘', '’', '‚', '™',
    'ﬁ', 'ﬂ', 'Ł', 'Œ', 'Š', 'Ÿ', 'Ž', 'ı', 'ł', 'œ', 'š', 'ž', '\u{fffd}', '€',
];

/// Reads the text of a string that is meant for people, such as a title.
///
/// This is not for strings in the contents of pages, whose encoding depends on the font.
pub fn text_string(data: &[u8]) -> String {
    if let Some(data) = data.strip_prefix(b"\xfe\xff") {
        without_languages(&utf16(data, u16::from_be_bytes))
    } else if let Some(data) = data.strip_prefix(b"\xff\xfe") {
        without_languages(&utf16(data, u16::from_le_bytes))
    } else if let Some(data) = data.strip_prefix(b"\xef\xbb\xbf") {
        without_languages(&String::from_utf8_lossy(data))
    } else {
        let char = |&byte: &u8| match byte {
            0x18..0x20 => LOW[usize::from(byte - 0x18)],
            0x80..=0xa0 => HIGH[usize::from(byte - 0x80)],
            _ => char::from(byte),
        };
        data.iter().map(char).collect()
    }
}

pub(crate) fn utf16(data: &[u8], unit: fn([u8; 2]) -> u16) -> String {
    let units = data.as_chunks().0.iter().map(|&bytes| unit(bytes));
    char::decode_utf16(units).map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER)).collect()
}

/// Leaves out the codes for languages, which are between two escape characters.
fn without_languages(text: &str) -> String {
    text.split('\u{1b}').step_by(2).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodings() {
        assert_eq!(text_string(b"Caf\xe9 \x84 \xa0"), "Café — €");
        assert_eq!(text_string(b"\xfe\xff\x30\x42\xd8\x3d\xde\x00"), "あ😀");
        assert_eq!(text_string(b"\xff\xfe\x42\x30"), "あ");
        assert_eq!(text_string(b"\xef\xbb\xbf\xe3\x81\x82"), "あ");
        assert_eq!(text_string(b"\xfe\xff\0\x1b\0e\0n\0\x1b\0A"), "A");
    }
}
