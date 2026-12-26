//! Finds the objects of a file: with its cross-reference tables, or without them if they are damaged.

use std::collections::{HashMap, HashSet};

use crate::document::Pdf;
use crate::object::{Dict, Object, Ref};
use crate::parser::{find, find_last, is_space, Parser, Token};

/// Where an object is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Entry {
    /// It was deleted.
    Free,
    /// At a place in the file.
    At(usize),
    /// In a stream with many objects.
    In { container: u32, index: usize },
}

pub type Entries = HashMap<u32, Entry>;

/// The tables of a file and the dictionary that comes with them.
#[derive(Debug, Default)]
pub struct Tables {
    pub entries: Entries,
    pub trailer: Dict,
}

/// Numbers above this are damage. It is the limit of old programs, and no file comes close.
const MAX_NUMBER: u64 = 8_388_607;

/// Reads the tables, newest first. Returns `None` if one is damaged.
pub fn read(pdf: &Pdf) -> Option<Tables> {
    let at = find_last(pdf.data, b"startxref")?;
    if find(&pdf.data[at..], b" obj").is_some() {
        // The file was changed later, but its end is lost.
        return None;
    }
    let start = Parser::new(pdf.data, at + b"startxref".len()).unsigned()?;
    let mut tables = Tables::default();
    let mut places = vec![start];
    let mut known = HashSet::new();
    while let Some(place) = places.pop() {
        if !known.insert(place) {
            continue;
        }
        let place = pdf.header.checked_add(usize::try_from(place).ok()?)?;
        let mut parser = Parser::new(pdf.data, place);
        let dict = match parser.eat(b"xref") {
            true => table(&mut parser, pdf.header, &mut tables.entries)?,
            false => stream(pdf, place, &mut tables.entries)?,
        };
        let place = |key| dict.get(key).as_integer().and_then(|place| u64::try_from(place).ok());
        // The table for new programs comes before older tables.
        places.extend(place("Prev"));
        places.extend(place("XRefStm"));
        if tables.trailer.0.is_empty() {
            tables.trailer = dict;
        }
    }
    Some(tables)
}

/// Reads a table and the trailer after it.
fn table(parser: &mut Parser, header: usize, entries: &mut Entries) -> Option<Dict> {
    while !parser.eat(b"trailer") {
        let first = parser.unsigned()?;
        let count = parser.unsigned()?;
        for number in first..first.checked_add(count)? {
            let place = parser.unsigned()?;
            parser.unsigned()?;
            let entry = match parser.token()? {
                Token::Keyword(b"n") => {
                    Entry::At(header.checked_add(usize::try_from(place).ok()?)?)
                }
                Token::Keyword(b"f") => Entry::Free,
                _ => return None,
            };
            if number <= MAX_NUMBER {
                entries.entry(number as u32).or_insert(entry);
            }
        }
    }
    match parser.object() {
        Object::Dict(dict) => Some(dict),
        _ => None,
    }
}

/// Reads a table that is a stream.
fn stream(pdf: &Pdf, place: usize, entries: &mut Entries) -> Option<Dict> {
    let (_, object) = pdf.object_at(place, 0)?;
    let stream = object.as_stream()?;
    let dict = &stream.dict;
    let numbers = |key| -> Option<Vec<u64>> {
        let numbers = dict.get(key).as_array()?.iter();
        numbers.map(|number| u64::try_from(number.as_integer()?).ok()).collect()
    };
    let widths: [usize; 3] = numbers("W")?.get(..3)?.try_into().ok().map(|w: [u64; 3]| {
        // Longer ones do not fit into a number.
        w.map(|width| width as usize)
    })?;
    if widths.iter().any(|&width| width > 8) || widths[1] == 0 {
        return None;
    }
    let data = pdf.stream_data(stream).ok()?.data;
    let size = u64::try_from(dict.get("Size").as_integer()?).ok()?;
    let ranges = numbers("Index").unwrap_or_else(|| vec![0, size]);
    let numbers = ranges.as_chunks::<2>().0.iter().flat_map(|r| r[0]..r[0].saturating_add(r[1]));
    for (number, row) in numbers.zip(data.chunks_exact(widths.iter().sum())) {
        let mut rest = row;
        let [kind, second, third] = widths.map(|width| {
            let (field, after) = rest.split_at(width);
            rest = after;
            field.iter().fold(0u64, |value, &byte| value << 8 | u64::from(byte))
        });
        let entry = match if widths[0] == 0 { 1 } else { kind } {
            1 => Entry::At(pdf.header.saturating_add(second as usize)),
            2 => Entry::In { container: u32::try_from(second).ok()?, index: third as usize },
            _ => Entry::Free,
        };
        if number <= MAX_NUMBER {
            entries.entry(number as u32).or_insert(entry);
        }
    }
    Some(dict.clone())
}

/// Finds all places that look like the start of an object. The last one counts, because changes are
/// added at the end of files.
pub fn search(data: &[u8]) -> Entries {
    let mut entries = Entries::new();
    let mut at = 0;
    while let Some(found) = find(&data[at..], b"obj") {
        let word = at + found;
        at = word + 3;
        if let Some((number, place)) = start_of_object(&data[..word]) {
            entries.insert(number, Entry::At(place));
        }
    }
    entries
}

/// Reads the numbers before the word `obj`. Returns that of the object, and where it starts.
fn start_of_object(data: &[u8]) -> Option<(u32, usize)> {
    let count = |data: &[u8], is_wanted: fn(&u8) -> bool| {
        data.iter().rev().take(20).take_while(|byte| is_wanted(byte)).count()
    };
    let space = |byte: &u8| is_space(*byte);
    let end = data.len() - count(data, space);
    let generation = count(&data[..end], u8::is_ascii_digit);
    let end = end - generation;
    let spaces = count(&data[..end], space);
    let end = end - spaces;
    let digits = count(&data[..end], u8::is_ascii_digit);
    if generation == 0 || spaces == 0 || digits == 0 {
        return None;
    }
    let place = end - digits;
    let number = std::str::from_utf8(&data[place..end]).ok()?.parse().ok()?;
    (u64::from(number) <= MAX_NUMBER).then_some((number, place))
}

/// Puts together the dictionaries after all tables that can be found. Later ones count more.
pub fn search_trailers(data: &[u8]) -> Dict {
    let mut trailer = Dict::default();
    let mut at = 0;
    while let Some(found) = find(&data[at..], b"trailer") {
        at += found + b"trailer".len();
        if let Object::Dict(dict) = Parser::new(data, at).object() {
            trailer.0.extend(dict.0);
        }
    }
    trailer
}

/// Finds the numbers whose entries point to something else than the object.
pub fn wrong_entries(data: &[u8], entries: &Entries) -> Vec<u32> {
    let is_wrong = |number: u32, place: usize| {
        let id: Option<Ref> = Parser::new(data, place).object_start();
        id.is_none_or(|id| id.number != number)
    };
    let wrong = entries.iter().filter(|(&number, entry)| match entry {
        Entry::At(place) => is_wrong(number, *place),
        _ => false,
    });
    wrong.map(|(&number, _)| number).collect()
}
