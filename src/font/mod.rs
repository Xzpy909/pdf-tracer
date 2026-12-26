//! Fonts, as far as they are needed to read text: which characters the codes in strings stand for,
//! and how wide they are.

mod cmap;
mod encoding;

use std::collections::HashMap;

use crate::document::Pdf;
use crate::object::{Dict, Object};
use cmap::{CMap, Known};
use encoding::{text_of_name, Encoding};

#[derive(Debug)]
pub struct Font {
    /// Without the letters in front that tell apart parts of the same font.
    pub name: String,
    pub is_vertical: bool,
    to_text: Option<CMap>,
    kind: Kind,
}

#[derive(Debug)]
enum Kind {
    /// Each byte is a character. The size of the lists is 256.
    Simple {
        texts: Vec<String>,
        widths: Vec<f64>,
    },
    Composite {
        codes: Codes,
        widths: HashMap<u32, f64>,
        default_width: f64,
    },
}

#[derive(Debug)]
enum Codes {
    Table(CMap),
    Known(Known),
}

/// A character in a string.
#[derive(Debug)]
pub struct Char {
    /// `None` if the file does not tell.
    pub text: Option<String>,
    /// How far the next one is, if the size is 1. That is downwards in vertical text.
    pub advance: f64,
    /// Whether the distance between words applies.
    pub is_space: bool,
}

/// Fonts that everyone is expected to have, with an encoding of their own.
fn has_symbols(name: &str) -> bool {
    ["Symbol", "ZapfDingbats", "Wingdings", "Webdings"].iter().any(|font| name.starts_with(font))
}

impl Font {
    pub fn read(pdf: &Pdf, dict: &Dict) -> Font {
        let name = pdf.get(dict, "BaseFont").as_name().unwrap_or("").to_owned();
        let is_part = name.as_bytes().get(6) == Some(&b'+');
        let name = if is_part { name[7..].to_owned() } else { name };
        let to_text = match &*pdf.get(dict, "ToUnicode") {
            Object::Stream(stream) => {
                pdf.stream_data(stream).ok().map(|data| CMap::read(&data.data, None))
            }
            Object::Name(name) if name.starts_with("Identity") => Some(CMap::unicode()),
            _ => None,
        };
        let subtype = pdf.get(dict, "Subtype");
        let (kind, is_vertical) = if subtype.as_name() == Some("Type0") {
            composite(pdf, dict)
        } else {
            let texts = simple_texts(pdf, dict, &name);
            let widths = simple_widths(pdf, dict, subtype.as_name() == Some("Type3"), &name);
            (Kind::Simple { texts, widths }, false)
        };
        Font { name, is_vertical, to_text, kind }
    }

    /// Takes a string apart.
    pub fn chars(&self, mut string: &[u8], mut each: impl FnMut(Char)) {
        while let Some(&byte) = string.first() {
            let before = string.len();
            let (code, text, advance) = match &self.kind {
                Kind::Simple { texts, widths } => {
                    string = &string[1..];
                    let index = usize::from(byte);
                    let text = Some(&texts[index]).filter(|text| !text.is_empty());
                    (u32::from(byte), text.cloned(), widths[index])
                }
                Kind::Composite { codes, widths, default_width } => {
                    let (code, number, text) = match codes {
                        Codes::Table(map) => {
                            let code = map.next_code(&mut string);
                            (code, map.number(code).unwrap_or(0), None)
                        }
                        Codes::Known(known) => {
                            let (code, text) = known.next_code(&mut string);
                            (code, code, text)
                        }
                    };
                    (code, text, *widths.get(&number).unwrap_or(default_width))
                }
            };
            let better = self.to_text.as_ref().and_then(|map| map.text(code));
            // Some tables have zeros for characters that they do not know.
            let better = better.filter(|text| !text.is_empty() && text != "\0");
            let is_space = code == 0x20 && before - string.len() == 1;
            each(Char { text: better.or(text), advance, is_space });
        }
    }
}

fn simple_texts(pdf: &Pdf, dict: &Dict, name: &str) -> Vec<String> {
    let encoding = pdf.get(dict, "Encoding");
    let base = match &*encoding {
        Object::Name(name) => Encoding::from_name(name),
        Object::Dict(dict) => pdf.get(dict, "BaseEncoding").as_name().and_then(Encoding::from_name),
        _ => None,
    };
    let mut texts = match base {
        Some(base) => base.texts(),
        None if has_symbols(name) => vec![String::new(); 256],
        None if pdf.get(dict, "Subtype").as_name() == Some("TrueType") => Encoding::Windows.texts(),
        None => Encoding::Standard.texts(),
    };
    let differences = encoding.as_dict().map(|dict| pdf.get(dict, "Differences"));
    let windows = Encoding::Windows.texts();
    let mut code = 0;
    for part in differences.iter().filter_map(|d| d.as_array()).flatten() {
        match &*pdf.resolve(part) {
            Object::Name(name) => {
                if let Some(text) = texts.get_mut(code) {
                    // Some programs name characters by their code, such as `a65`.
                    let is_code = name.trim_start_matches(char::is_alphabetic).parse() == Ok(code);
                    *text = text_of_name(name)
                        .or_else(|| is_code.then(|| windows.get(code).cloned())?)
                        .unwrap_or_default();
                }
                code = code.saturating_add(1);
            }
            number => code = number.as_integer().unwrap_or(0) as usize,
        }
    }
    texts
}

fn simple_widths(pdf: &Pdf, dict: &Dict, is_type3: bool, name: &str) -> Vec<f64> {
    let scale = match pdf.get_numbers(dict, "FontMatrix") {
        Some(matrix) if is_type3 && !matrix.is_empty() => matrix[0].abs(),
        _ => 0.001,
    };
    let descriptor = pdf.get_dict(dict, "FontDescriptor");
    let missing = pdf.get(&descriptor, "MissingWidth").as_number().unwrap_or(0.0);
    let array = pdf.get(dict, "Widths");
    let Some(array) = array.as_array() else {
        // The widths of the standard fonts are not in the file, so this is a guess.
        return vec![if name.starts_with("Courier") { 0.6 } else { 0.5 }; 256];
    };
    let first = pdf.get(dict, "FirstChar").as_integer().unwrap_or(0);
    let mut widths = vec![missing * scale; 256];
    for (i, width) in array.iter().enumerate().take(256) {
        let index = usize::try_from(first.saturating_add(i as i64));
        if let Some(place) = index.ok().and_then(|index| widths.get_mut(index)) {
            *place = pdf.resolve(width).as_number().unwrap_or(0.0) * scale;
        }
    }
    widths
}

/// Reads a font with more than 256 characters. Also returns whether its text is vertical.
fn composite(pdf: &Pdf, dict: &Dict) -> (Kind, bool) {
    let (codes, is_vertical) = match &*pdf.get(dict, "Encoding") {
        Object::Stream(stream) => {
            let data = pdf.stream_data(stream).map(|data| data.data).unwrap_or_default();
            let base = pdf.get(&stream.dict, "UseCMap");
            let base = match &*base {
                Object::Name(name) if name.starts_with("Identity") => Some(CMap::identity(false)),
                Object::Stream(stream) => {
                    pdf.stream_data(stream).ok().map(|data| CMap::read(&data.data, None))
                }
                _ => None,
            };
            let map = CMap::read(&data, base);
            let is_vertical = map.is_vertical || cmap::is_vertical(&stream.dict);
            (Codes::Table(map), is_vertical)
        }
        Object::Name(name) if !name.starts_with("Identity") => {
            (Codes::Known(Known::from_name(name)), name.ends_with("-V") || name == "V")
        }
        object => {
            let is_vertical = object.as_name() == Some("Identity-V");
            (Codes::Table(CMap::identity(is_vertical)), is_vertical)
        }
    };
    let descendants = pdf.get(dict, "DescendantFonts");
    let first = descendants.as_array().and_then(|fonts| fonts.first());
    let font = first.map(|font| pdf.resolve_dict(font)).unwrap_or_default();
    let mut widths = HashMap::new();
    let default_width = if is_vertical {
        let default = pdf.get_numbers(&font, "DW2");
        default.and_then(|numbers| numbers.get(1).copied()).unwrap_or(-1000.0)
    } else {
        // The numbers of characters in these tables are not known, so neither are the widths.
        if matches!(codes, Codes::Table(_)) {
            widths = composite_widths(pdf, &font);
        }
        pdf.get(&font, "DW").as_number().unwrap_or(1000.0)
    };
    (Kind::Composite { codes, widths, default_width: default_width / 1000.0 }, is_vertical)
}

fn composite_widths(pdf: &Pdf, font: &Dict) -> HashMap<u32, f64> {
    /// Fonts cannot have more characters.
    const MAX_NUMBER: u32 = 0xffff;
    let mut widths = HashMap::new();
    let array = pdf.get(font, "W");
    let mut parts = array.as_array().unwrap_or(&[]).iter().map(|part| pdf.resolve(part));
    // Either the first number and a list, or the first and last number and a width for all.
    while let (Some(first), Some(second)) = (parts.next(), parts.next()) {
        let first = first.as_integer().and_then(|n| u32::try_from(n).ok()).unwrap_or(0);
        if let Some(list) = second.as_array() {
            for (number, width) in (first..=MAX_NUMBER).zip(list) {
                widths.insert(number, pdf.resolve(width).as_number().unwrap_or(0.0) / 1000.0);
            }
        } else if let Some(width) = parts.next().and_then(|width| width.as_number()) {
            let last = second.as_integer().and_then(|n| u32::try_from(n).ok()).unwrap_or(0);
            widths.extend((first..=last.min(MAX_NUMBER)).map(|number| (number, width / 1000.0)));
        }
    }
    widths
}
