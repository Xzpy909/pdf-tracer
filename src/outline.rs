//! Information about a document, and its table of contents.

use std::collections::{HashMap, HashSet};

use crate::document::Pdf;
use crate::object::{Dict, Object};
use crate::text::text_string;

/// Information about a document, see [`Pdf::info`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Info {
    /// The title.
    pub title: Option<String>,
    /// Who wrote it.
    pub author: Option<String>,
    /// What it is about.
    pub subject: Option<String>,
    /// Words to find it with.
    pub keywords: Option<String>,
    /// The program that the document was written with.
    pub creator: Option<String>,
    /// The program that made the PDF file.
    pub producer: Option<String>,
    /// When the document was made, as it is in the file, such as `D:20260131120000+01'00'`.
    pub created: Option<String>,
    /// When it was changed, in the same form.
    pub modified: Option<String>,
}

/// An entry in the table of contents, see [`Pdf::outline`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct OutlineEntry {
    /// The title.
    pub title: String,
    /// The index of the page that it leads to, from 0.
    pub page: Option<usize>,
    /// The entries below this one.
    pub children: Vec<OutlineEntry>,
}

/// In which direction the pages of a book follow each other.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ReadingDirection {
    /// As in English.
    #[default]
    LeftToRight,
    /// As in Arabic, Hebrew and Japanese manga.
    RightToLeft,
}

/// How deep the table of contents can be.
const MAX_DEPTH: usize = 50;

impl Pdf<'_> {
    /// The title, author and so on.
    pub fn info(&self) -> Info {
        let info = self.get_dict(self.trailer(), "Info");
        let text = |key| {
            let text = text_string(self.get(&info, key).as_string()?);
            let text = text.trim_matches(|c: char| c.is_whitespace() || c == '\0');
            (!text.is_empty()).then(|| text.to_owned())
        };
        Info {
            title: text("Title"),
            author: text("Author"),
            subject: text("Subject"),
            keywords: text("Keywords"),
            creator: text("Creator"),
            producer: text("Producer"),
            created: text("CreationDate"),
            modified: text("ModDate"),
        }
    }

    /// More information, as XMP, which is a kind of XML.
    pub fn xmp(&self) -> Option<Vec<u8>> {
        let catalog = self.catalog();
        let metadata = self.get(&catalog, "Metadata");
        Some(self.stream_data(metadata.as_stream()?).ok()?.data)
    }

    /// In which direction the pages follow each other. Most files do not say it.
    pub fn reading_direction(&self) -> ReadingDirection {
        let preferences = self.get_dict(&self.catalog(), "ViewerPreferences").into_owned();
        match self.get(&preferences, "Direction").as_name() {
            Some("R2L") => ReadingDirection::RightToLeft,
            _ => ReadingDirection::LeftToRight,
        }
    }

    /// The table of contents, which is empty if there is none.
    pub fn outline(&self) -> Vec<OutlineEntry> {
        let catalog = self.catalog();
        let outlines = self.get_dict(&catalog, "Outlines");
        if !outlines.contains("First") {
            return Vec::new();
        }
        let pages = self.pages.iter().enumerate();
        let pages = pages.filter_map(|(index, page)| Some((page.number?, index)));
        let mut reader = Reader {
            pdf: self,
            pages: pages.collect(),
            names: names(self, &catalog),
            known: HashSet::new(),
        };
        reader.entries(outlines.get("First"), 0)
    }
}

struct Reader<'p> {
    pdf: &'p Pdf<'p>,
    /// The index of each page by the number of its object.
    pages: HashMap<u32, usize>,
    names: HashMap<Vec<u8>, Object>,
    known: HashSet<u32>,
}

impl Reader<'_> {
    /// Reads an entry and those after it.
    fn entries(&mut self, first: &Object, depth: usize) -> Vec<OutlineEntry> {
        let mut entries = Vec::new();
        let mut next = first.clone();
        // Damaged files can lead in circles.
        while let Some(id) = next.as_ref().filter(|id| self.known.insert(id.number)) {
            let object = self.pdf.object(id.number);
            let Some(dict) = object.as_dict() else { break };
            let title = self.pdf.get(dict, "Title").as_string().map(text_string);
            let children = match depth < MAX_DEPTH {
                true => self.entries(dict.get("First"), depth + 1),
                false => Vec::new(),
            };
            entries.push(OutlineEntry {
                title: title.unwrap_or_default().trim().to_owned(),
                page: self.page(dict),
                children,
            });
            next = dict.get("Next").clone();
        }
        entries
    }

    /// Finds the page that an entry leads to.
    fn page(&self, entry: &Dict) -> Option<usize> {
        let mut target = self.pdf.get(entry, "Dest").into_owned();
        if target == Object::Null {
            let action = self.pdf.get_dict(entry, "A");
            if self.pdf.get(&action, "S").as_name() != Some("GoTo") {
                return None;
            }
            target = self.pdf.get(&action, "D").into_owned();
        }
        let name = match &target {
            Object::Name(name) => Some(name.as_bytes()),
            Object::String(name) => Some(&name[..]),
            _ => None,
        };
        if let Some(name) = name {
            target = self.pdf.resolve(self.names.get(name)?).into_owned();
        }
        if let Object::Dict(dict) = &target {
            target = self.pdf.get(dict, "D").into_owned();
        }
        match target.as_array()?.first()? {
            Object::Ref(id) => self.pages.get(&id.number).copied(),
            // This is wrong inside the same file, but some have it.
            page => usize::try_from(page.as_integer()?).ok().filter(|&p| p < self.pdf.page_count()),
        }
    }
}

/// Finds the places in the document that have a name.
fn names(pdf: &Pdf, catalog: &Dict) -> HashMap<Vec<u8>, Object> {
    let old = pdf.get_dict(catalog, "Dests");
    let old = old.iter().map(|(name, target)| (name.as_bytes().to_vec(), target.clone()));
    let mut names: HashMap<_, _> = old.collect();
    let trees = pdf.get_dict(catalog, "Names");
    let mut nodes = vec![trees.get("Dests").clone()];
    let mut known = HashSet::new();
    while let Some(node) = nodes.pop() {
        if node.as_ref().is_some_and(|id| !known.insert(id.number)) {
            continue;
        }
        let dict = pdf.resolve_dict(&node);
        for pair in pdf.get(&dict, "Names").as_array().unwrap_or(&[]).as_chunks::<2>().0 {
            if let Some(name) = pdf.resolve(&pair[0]).as_string() {
                names.insert(name.to_vec(), pair[1].clone());
            }
        }
        nodes.extend(pdf.get(&dict, "Kids").as_array().unwrap_or(&[]).iter().cloned());
    }
    names
}
