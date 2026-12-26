//! Opens files and reads their objects.

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use crate::crypt::Decryptor;
use crate::error::{Error, Result};
use crate::filter;
use crate::object::{Dict, Object, Ref, Source, Stream};
use crate::page::{self, Page, PageData};
use crate::parser::{find, is_space, Parser};
use crate::xref::{self, Entries, Entry};

/// A PDF file in memory.
///
/// Its pages can be read by several threads at once.
#[derive(Debug)]
pub struct Pdf<'a> {
    pub(crate) data: &'a [u8],
    /// Where the file starts. Some have other data before.
    pub(crate) header: usize,
    entries: Entries,
    trailer: Dict,
    decryptor: Option<Decryptor>,
    max_bytes: usize,
    is_damaged: bool,
    containers: Mutex<Containers>,
    pub(crate) pages: Vec<PageData>,
}

/// Streams with objects that were read before.
#[derive(Debug, Default)]
struct Containers {
    known: HashMap<u32, Arc<Container>>,
    size: usize,
}

/// A stream with objects.
#[derive(Debug)]
struct Container {
    data: Vec<u8>,
    /// The number of each object, and where it starts.
    places: Vec<(u32, usize)>,
}

/// The data of a stream, see [`Pdf::stream_data`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StreamData {
    /// The data without compression, unless `encoding` says something else.
    pub data: Vec<u8>,
    /// How the data is still compressed.
    pub encoding: Option<Encoding>,
    /// Whether a part is missing or wrong. The data is what could be read.
    pub is_damaged: bool,
}

/// Image formats, which this library does not decode.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Encoding {
    /// A JPEG file.
    Jpeg,
    /// A JPEG 2000 file, or only its codestream.
    Jpeg2000,
    /// Segments of JBIG2, as in a file with "embedded" organisation.
    Jbig2 {
        /// Segments that come before those in the data.
        globals: Vec<u8>,
    },
}

/// How many references to references are followed.
const MAX_REFS: usize = 8;

impl<'a> Pdf<'a> {
    /// Opens a file, and finds its pages.
    ///
    /// Many files are encrypted without needing a password. They can be opened as well.
    pub fn open(data: &'a [u8]) -> Result<Self> {
        Pdf::open_with_password(data, "")
    }

    /// Opens a file with the password of a user or the owner. Files that do not need one can be
    /// opened with an empty one.
    ///
    /// New files expect passwords with special characters in a certain form, which is that of the
    /// Unicode standard's NFKC in most cases. This is up to the app.
    pub fn open_with_password(data: &'a [u8], password: &str) -> Result<Self> {
        let header = find(&data[..data.len().min(1024)], b"%PDF-");
        let mut pdf = Pdf {
            data,
            header: header.unwrap_or(0),
            entries: Entries::new(),
            trailer: Dict::default(),
            decryptor: None,
            max_bytes: 256 << 20,
            is_damaged: header.is_none(),
            containers: Mutex::default(),
            pages: Vec::new(),
        };
        pdf.read_tables();
        pdf.pages = match pdf.decrypt(password) {
            Ok(()) => page::find(&pdf),
            Err(Error::WrongPassword) => return Err(Error::WrongPassword),
            Err(_) => Vec::new(),
        };
        if pdf.pages.is_empty() {
            // Some files have no pages, but most of those that seem to are damaged.
            pdf.rebuild();
            if pdf.entries.is_empty() {
                return Err(if header.is_some() {
                    Error::Invalid("no objects")
                } else {
                    Error::NotPdf
                });
            }
            pdf.decrypt(password)?;
            pdf.add_contained();
            pdf.find_catalog();
            pdf.pages = page::find(&pdf);
            if pdf.pages.is_empty() {
                pdf.pages = page::find_alone(&pdf);
            }
        }
        if pdf.pages.is_empty() {
            return Err(Error::Invalid("no pages"));
        }
        Ok(pdf)
    }

    /// Sets the most bytes that a stream or an image may take up without compression, as a guard
    /// against small files with huge contents. The default is 256 MiB.
    pub fn set_max_bytes(&mut self, max_bytes: usize) {
        self.max_bytes = max_bytes;
    }

    pub(crate) fn max_bytes(&self) -> usize {
        self.max_bytes
    }

    fn read_tables(&mut self) {
        let Some(tables) = xref::read(self) else { return };
        self.entries = tables.entries;
        self.trailer = tables.trailer;
        // Unused entries may point to the start of the file.
        let header = self.header;
        self.entries.retain(|_, entry| *entry != Entry::At(header));
        let wrong = xref::wrong_entries(self.data, &self.entries);
        if !wrong.is_empty() {
            self.is_damaged = true;
            let found = xref::search(self.data);
            for number in wrong {
                match found.get(&number) {
                    Some(&entry) => self.entries.insert(number, entry),
                    None => self.entries.remove(&number),
                };
            }
        }
        // A file that is cut off has no end, but the tables may be at the start.
        let tail = &self.data[self.data.len().saturating_sub(2048)..];
        self.is_damaged |= find(tail, b"%%EOF").is_none();
    }

    /// Finds the objects without the tables.
    fn rebuild(&mut self) {
        self.is_damaged = true;
        self.decryptor = None;
        self.forget_containers();
        self.entries = xref::search(self.data);
        self.trailer = xref::search_trailers(self.data);
        for number in self.numbers() {
            let object = self.object(number);
            if let Some(dict) = object.as_dict().filter(|dict| dict.is_type("XRef")) {
                self.trailer.0.extend(dict.0.clone());
            }
        }
    }

    /// Adds the objects inside streams, after rebuilding.
    fn add_contained(&mut self) {
        let mut found: HashMap<u32, (usize, Entry)> = HashMap::new();
        for container in self.numbers() {
            let Some(&Entry::At(place)) = self.entries.get(&container) else { continue };
            if !self.object(container).as_dict().is_some_and(|dict| dict.is_type("ObjStm")) {
                continue;
            }
            let Some(objects) = self.container(container, 0) else { continue };
            for (index, &(number, _)) in objects.places.iter().enumerate() {
                // The last one in the file counts.
                let own = match self.entries.get(&number) {
                    Some(&Entry::At(place)) => place,
                    _ => 0,
                };
                let other = found.get(&number).map_or(0, |&(place, _)| place);
                if place > own.max(other) {
                    found.insert(number, (place, Entry::In { container, index }));
                }
            }
        }
        self.entries.extend(found.into_iter().map(|(number, (_, entry))| (number, entry)));
    }

    /// Finds the main object if the file does not tell which one it is.
    fn find_catalog(&mut self) {
        if self.get(&self.trailer, "Root").as_dict().is_some_and(|root| root.contains("Pages")) {
            return;
        }
        let is_catalog = |&number: &u32| {
            self.object(number).as_dict().is_some_and(|dict| dict.is_type("Catalog"))
        };
        if let Some(number) = self.numbers().into_iter().rev().find(is_catalog) {
            let root = Object::Ref(Ref { number, generation: 0 });
            self.trailer.0.insert("Root".into(), root);
        }
    }

    /// Prepares the decryption if the file is encrypted.
    fn decrypt(&mut self, password: &str) -> Result<()> {
        let encrypt = self.without_refs(self.trailer.get("Encrypt"), 3);
        let Object::Dict(encrypt) = encrypt else { return Ok(()) };
        let id = self.get(&self.trailer, "ID").into_owned();
        let id = id.as_array().and_then(|parts| Some(self.resolve(parts.first()?)));
        let id = id.as_ref().and_then(|id| id.as_string()).unwrap_or(&[]);
        self.decryptor = Some(Decryptor::new(&encrypt, id, password)?);
        self.forget_containers();
        Ok(())
    }

    fn forget_containers(&mut self) {
        *self.containers.get_mut().unwrap_or_else(PoisonError::into_inner) = Containers::default();
    }

    /// Whether the file breaks the rules so much that its objects had to be searched for, or lacks
    /// its end. Pages may be missing.
    pub fn is_damaged(&self) -> bool {
        self.is_damaged
    }

    /// Whether the file is encrypted.
    pub fn is_encrypted(&self) -> bool {
        self.decryptor.is_some()
    }

    /// The version of the format, such as "1.7".
    pub fn version(&self) -> String {
        // Changes to a file can only name a newer version here.
        if let Some(version) = self.get(self.catalog().as_ref(), "Version").as_name() {
            return version.to_owned();
        }
        let version = self.data[self.header..].strip_prefix(b"%PDF-").unwrap_or(&[]);
        let is_part = |byte: &&u8| byte.is_ascii_digit() || **byte == b'.';
        version.iter().take(8).take_while(is_part).map(|&byte| char::from(byte)).collect()
    }

    /// The number of pages.
    pub fn page_count(&self) -> usize {
        self.pages.len()
    }

    /// A page. The first one has the index 0.
    pub fn page(&self, index: usize) -> Option<Page<'_>> {
        Some(Page { pdf: self, data: self.pages.get(index)?, index })
    }

    /// All pages in order.
    pub fn pages(&self) -> impl ExactSizeIterator<Item = Page<'_>> {
        self.pages.iter().enumerate().map(|(index, data)| Page { pdf: self, data, index })
    }

    /// The dictionary that leads to all others, through `Root` and `Info`.
    pub fn trailer(&self) -> &Dict {
        &self.trailer
    }

    /// The main dictionary, which describes the document.
    pub fn catalog(&self) -> Cow<'_, Dict> {
        self.get_dict(&self.trailer, "Root")
    }

    /// The numbers of all objects, in order.
    pub fn numbers(&self) -> Vec<u32> {
        let used = self.entries.iter().filter(|(_, entry)| **entry != Entry::Free);
        let mut numbers: Vec<u32> = used.map(|(&number, _)| number).collect();
        numbers.sort_unstable();
        numbers
    }

    /// Reads the object with a number. It is [`Object::Null`] if there is none.
    pub fn object(&self, number: u32) -> Object {
        self.load(number, 0)
    }

    /// Follows a reference. Other objects are returned as they are.
    pub fn resolve<'o>(&self, object: &'o Object) -> Cow<'o, Object> {
        let Object::Ref(id) = object else { return Cow::Borrowed(object) };
        let mut object = self.object(id.number);
        for _ in 0..MAX_REFS {
            let Object::Ref(id) = object else { return Cow::Owned(object) };
            object = self.object(id.number);
        }
        Cow::Owned(Object::Null)
    }

    /// Looks up a name in a dictionary, and follows references.
    pub fn get<'o>(&self, dict: &'o Dict, key: &str) -> Cow<'o, Object> {
        self.resolve(dict.get(key))
    }

    /// Looks up a dictionary, which is empty if there is none.
    pub(crate) fn get_dict<'o>(&self, dict: &'o Dict, key: &str) -> Cow<'o, Dict> {
        self.resolve_dict(dict.get(key))
    }

    pub(crate) fn resolve_dict<'o>(&self, object: &'o Object) -> Cow<'o, Dict> {
        match self.resolve(object) {
            Cow::Borrowed(object) => object.as_dict().map_or_else(Cow::default, Cow::Borrowed),
            Cow::Owned(Object::Dict(dict)) => Cow::Owned(dict),
            Cow::Owned(Object::Stream(stream)) => Cow::Owned(stream.dict),
            Cow::Owned(_) => Cow::default(),
        }
    }

    /// Looks up a list of numbers, of which there can be fewer than expected.
    pub(crate) fn get_numbers(&self, dict: &Dict, key: &str) -> Option<Vec<f64>> {
        let array = self.get(dict, key);
        Some(array.as_array()?.iter().filter_map(|n| self.resolve(n).as_number()).collect())
    }

    /// Replaces references by what they refer to, up to some depth.
    pub(crate) fn without_refs(&self, object: &Object, depth: usize) -> Object {
        let mut object = self.resolve(object).into_owned();
        if depth > 0 {
            match &mut object {
                Object::Array(objects) => {
                    objects.iter_mut().for_each(|o| *o = self.without_refs(o, depth - 1));
                }
                Object::Dict(dict) => {
                    dict.0.values_mut().for_each(|o| *o = self.without_refs(o, depth - 1));
                }
                _ => {}
            }
        }
        object
    }

    /// `depth` grows with objects that are needed to read others.
    fn load(&self, number: u32, depth: usize) -> Object {
        const MAX_DEPTH: usize = 4;
        if depth > MAX_DEPTH {
            return Object::Null;
        }
        match self.entries.get(&number) {
            Some(&Entry::At(place)) => {
                let Some((id, mut object)) = self.object_at(place, depth) else {
                    return Object::Null;
                };
                if let Some(decryptor) = &self.decryptor {
                    decryptor.strings(&mut object, id);
                }
                object
            }
            Some(&Entry::In { container, index }) => {
                let Some(container) = self.container(container, depth) else {
                    return Object::Null;
                };
                let at_index = container.places.get(index).filter(|place| place.0 == number);
                let place = at_index.or_else(|| container.places.iter().find(|p| p.0 == number));
                place.map_or(Object::Null, |&(_, at)| Parser::new(&container.data, at).object())
            }
            Some(Entry::Free) | None => Object::Null,
        }
    }

    /// Reads the object at a place in the file. Its strings may still be encrypted.
    pub(crate) fn object_at(&self, place: usize, depth: usize) -> Option<(Ref, Object)> {
        let mut parser = Parser::new(self.data, place);
        let id = parser.object_start()?;
        let object = parser.object();
        let Object::Dict(dict) = object else { return Some((id, object)) };
        if !parser.eat(b"stream") {
            return Some((id, Object::Dict(dict)));
        }
        let start = self.data.len() - after_line_end(parser.rest()).len();
        let length = match dict.get("Length") {
            Object::Ref(length) => self.load(length.number, depth + 1).as_integer(),
            length => length.as_integer(),
        };
        let end = self.end_of_stream(start, length);
        Some((
            id,
            Object::Stream(Stream { dict, source: Source::File { start, end, id: Some(id) } }),
        ))
    }

    fn end_of_stream(&self, start: usize, length: Option<i64>) -> usize {
        let end = length.and_then(|length| start.checked_add(usize::try_from(length).ok()?));
        if let Some(end) = end.filter(|&end| end <= self.data.len()) {
            let mut after = &self.data[end..];
            while let Some((_, rest)) = after.split_first().filter(|(&byte, _)| is_space(byte)) {
                after = rest;
            }
            if after.starts_with(b"endstream") || after.starts_with(b"endobj") {
                return end;
            }
        }
        // The length is wrong or missing.
        let data = &self.data[start..];
        let end = find(data, b"endstream").or_else(|| find(data, b"endobj"));
        let data = &data[..end.unwrap_or(data.len())];
        let without_line_end = data.strip_suffix(b"\n").unwrap_or(data);
        start + without_line_end.strip_suffix(b"\r").unwrap_or(without_line_end).len()
    }

    /// Reads a stream with objects, or remembers it.
    fn container(&self, number: u32, depth: usize) -> Option<Arc<Container>> {
        /// What is remembered at once, in bytes.
        const MAX_SIZE: usize = 64 << 20;
        let lock = || self.containers.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(container) = lock().known.get(&number) {
            return Some(container.clone());
        }
        // Streams are never inside others.
        if !matches!(self.entries.get(&number), Some(Entry::At(_))) {
            return None;
        }
        let object = self.load(number, depth + 1);
        let stream = object.as_stream()?;
        let first = usize::try_from(stream.dict.get("First").as_integer()?).ok()?;
        let count = usize::try_from(stream.dict.get("N").as_integer()?).ok()?;
        let data = self.stream_data(stream).ok()?.data;
        let mut parser = Parser::new(&data, 0);
        let place = |_| {
            let number = u32::try_from(parser.unsigned()?).ok()?;
            Some((number, first.checked_add(usize::try_from(parser.unsigned()?).ok()?)?))
        };
        let places = (0..count).map_while(place).collect();
        let container = Arc::new(Container { data, places });
        let mut containers = lock();
        if containers.size + container.data.len() > MAX_SIZE {
            *containers = Containers::default();
        }
        containers.size += container.data.len();
        containers.known.insert(number, container.clone());
        Some(container)
    }

    /// Reads the data of a stream without its compression. Images may stay compressed, see
    /// [`StreamData::encoding`].
    pub fn stream_data(&self, stream: &Stream) -> Result<StreamData> {
        const MAX_FILTERS: usize = 16;
        let dict = &stream.dict;
        // Images inside of contents have short names.
        let either = |long: &str, short: &str| {
            self.without_refs(if dict.contains(long) { dict.get(long) } else { dict.get(short) }, 2)
        };
        let list = |object| match object {
            Object::Array(objects) => objects,
            Object::Null => Vec::new(),
            object => vec![object],
        };
        let filters = list(either("Filter", "F"));
        let params = list(either("DecodeParms", "DP"));
        if filters.len() > MAX_FILTERS {
            return Err(Error::Invalid("filters"));
        }
        // Streams can choose another way of encryption, or none.
        let crypt = filters.iter().position(|filter| filter.as_name() == Some("Crypt"));
        let crypt = crypt.map(|index| {
            let params = params.get(index).and_then(Object::as_dict);
            params.and_then(|params| params.get("Name").as_name()).unwrap_or("Identity")
        });
        let mut data = match &stream.source {
            Source::Inline(data) => Cow::Borrowed(&data[..]),
            &Source::File { start, end, id } => {
                let data = &self.data[start..end];
                match (&self.decryptor, id) {
                    (Some(decryptor), Some(id)) => {
                        Cow::Owned(decryptor.stream(dict, data, id, crypt))
                    }
                    _ => Cow::Borrowed(data),
                }
            }
        };
        let empty = Dict::default();
        let mut is_damaged = false;
        for (i, filter) in filters.iter().enumerate() {
            let name = filter.as_name().ok_or(Error::Invalid("filters"))?;
            let params = params.get(i).and_then(Object::as_dict).unwrap_or(&empty);
            let encoding = match name {
                "DCTDecode" | "DCT" => Encoding::Jpeg,
                "JPXDecode" => Encoding::Jpeg2000,
                "JBIG2Decode" => {
                    let globals = params.get("JBIG2Globals").as_stream();
                    // Its data cannot have this filter, or else this would not end.
                    let globals = globals.filter(|globals| !uses_jbig2(self, globals));
                    let globals = globals.map(|globals| self.stream_data(globals)).transpose()?;
                    Encoding::Jbig2 { globals: globals.map_or(Vec::new(), |globals| globals.data) }
                }
                _ => {
                    let output = filter::decode(name, params, &data, self.max_bytes)?;
                    is_damaged |= output.is_damaged;
                    data = Cow::Owned(output.data);
                    continue;
                }
            };
            if i + 1 < filters.len() {
                return Err(Error::Unsupported("filter after an image format"));
            }
            return Ok(StreamData {
                data: data.into_owned(),
                encoding: Some(encoding),
                is_damaged,
            });
        }
        Ok(StreamData { data: data.into_owned(), encoding: None, is_damaged })
    }
}

fn uses_jbig2(pdf: &Pdf, stream: &Stream) -> bool {
    let filter = pdf.without_refs(stream.dict.get("Filter"), 1);
    let is_jbig2 = |filter: &Object| filter.as_name() == Some("JBIG2Decode");
    is_jbig2(&filter) || filter.as_array().is_some_and(|filters| filters.iter().any(is_jbig2))
}

/// Skips the end of the line after the word `stream`. There can be spaces before it.
fn after_line_end(data: &[u8]) -> &[u8] {
    let spaces = data.iter().take_while(|&&byte| byte == b' ').count();
    match &data[spaces..] {
        [b'\r', b'\n', rest @ ..] | [b'\r' | b'\n', rest @ ..] => rest,
        _ => data,
    }
}
