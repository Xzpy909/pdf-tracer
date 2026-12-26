//! Pages and the tree they are in.

use std::collections::HashSet;

use crate::contents::{self, Contents, Item};
use crate::document::Pdf;
use crate::error::Result;
use crate::geometry::{Matrix, Rect};
use crate::image::{Image, Scan};
use crate::object::{Dict, Object};

/// A page of a file.
#[derive(Clone, Copy, Debug)]
pub struct Page<'p> {
    pub(crate) pdf: &'p Pdf<'p>,
    pub(crate) data: &'p PageData,
    pub(crate) index: usize,
}

/// What pages can get from the tree.
#[derive(Clone, Debug, Default)]
struct Inherited {
    resources: Object,
    media_box: Object,
    crop_box: Object,
    rotation: Object,
}

#[derive(Debug)]
pub struct PageData {
    /// The number of its object, if it has one.
    pub number: Option<u32>,
    dict: Dict,
    inherited: Inherited,
}

/// Finds the pages in the tree.
pub fn find(pdf: &Pdf) -> Vec<PageData> {
    /// How many branches can be inside each other.
    const MAX_DEPTH: usize = 200;
    let mut pages = Vec::new();
    let mut known = HashSet::new();
    let catalog = pdf.catalog();
    // The next ones are at the end.
    let mut nodes = vec![(catalog.get("Pages").clone(), Inherited::default(), 0)];
    while let Some((object, mut inherited, depth)) = nodes.pop() {
        let number = object.as_ref().map(|id| id.number);
        let node = pdf.resolve(&object);
        let Some(dict) = node.as_dict() else { continue };
        for (key, value) in [
            ("Resources", &mut inherited.resources),
            ("MediaBox", &mut inherited.media_box),
            ("CropBox", &mut inherited.crop_box),
            ("Rotate", &mut inherited.rotation),
        ] {
            if dict.contains(key) {
                *value = dict.get(key).clone();
            }
        }
        let kids = pdf.get(dict, "Kids");
        if let Some(kids) = kids.as_array().filter(|_| !dict.is_type("Page")) {
            // Damaged trees can have a branch inside of itself.
            let is_new = number.is_none_or(|number| known.insert(number));
            if is_new && depth < MAX_DEPTH {
                let kids = kids.iter().rev();
                nodes.extend(kids.map(|kid| (kid.clone(), inherited.clone(), depth + 1)));
            }
        } else if !dict.is_type("Pages") && depth > 0 {
            pages.push(PageData { number, dict: dict.clone(), inherited });
        }
    }
    pages
}

/// Finds pages without the tree, in the order of their numbers.
pub fn find_alone(pdf: &Pdf) -> Vec<PageData> {
    let page = |number| {
        let object = pdf.object(number);
        let dict = object.as_dict().filter(|dict| dict.is_type("Page"))?.clone();
        let inherited = Inherited {
            resources: dict.get("Resources").clone(),
            media_box: dict.get("MediaBox").clone(),
            crop_box: dict.get("CropBox").clone(),
            rotation: dict.get("Rotate").clone(),
        };
        Some(PageData { number: Some(number), dict, inherited })
    };
    pdf.numbers().into_iter().filter_map(page).collect()
}

/// Reads a rectangle, whose corners can be in any order.
pub fn rect(pdf: &Pdf, object: &Object) -> Option<Rect> {
    let object = pdf.resolve(object);
    let numbers = object.as_array()?.iter().map(|n| pdf.resolve(n).as_number());
    let &[a, b, c, d] = &numbers.collect::<Option<Vec<f64>>>()?[..] else { return None };
    Rect::around([(a, b), (c, d)])
}

impl<'p> Page<'p> {
    /// The place of the page in the file, from 0.
    pub fn index(&self) -> usize {
        self.index
    }

    /// The dictionary of the page. It lacks what the page gets from the tree of pages.
    pub fn dict(&self) -> &'p Dict {
        &self.data.dict
    }

    /// The part of the page to show. The place of everything on the page refers to the same system,
    /// so this does not need to start at zero.
    ///
    /// This is what the file calls `CropBox`.
    pub fn bounds(&self) -> Rect {
        let media = self.media_box();
        let crop = rect(self.pdf, &self.data.inherited.crop_box);
        let crop = crop.map(|crop| crop.intersection(&media));
        crop.filter(|crop| crop.area() > 0.0).unwrap_or(media)
    }

    /// The whole page, including parts that are cut off after printing.
    pub fn media_box(&self) -> Rect {
        const LETTER: Rect = Rect { x0: 0.0, y0: 0.0, x1: 612.0, y1: 792.0 };
        let media = rect(self.pdf, &self.data.inherited.media_box);
        media.filter(|media| media.area() > 0.0).unwrap_or(LETTER)
    }

    /// How far to turn the page clockwise to show it: 0, 90, 180 or 270 degrees.
    pub fn rotation(&self) -> u16 {
        let rotation = self.pdf.resolve(&self.data.inherited.rotation).as_number();
        // Damaged files can have any number.
        let quarters = (rotation.unwrap_or(0.0) / 90.0).round();
        quarters.rem_euclid(4.0) as u16 * 90
    }

    fn is_sideways(&self) -> bool {
        matches!(self.rotation(), 90 | 270)
    }

    /// The width and height of the page as it is shown, in points of 1/72 inch.
    pub fn size(&self) -> (f64, f64) {
        let bounds = self.bounds();
        let unit = self.pdf.get(&self.data.dict, "UserUnit").as_number();
        let unit = unit.filter(|&unit| unit > 0.0).unwrap_or(1.0);
        let (width, height) = (bounds.width() * unit, bounds.height() * unit);
        if self.is_sideways() {
            (height, width)
        } else {
            (width, height)
        }
    }

    /// The fonts, images and so on that the contents refer to.
    pub fn resources(&self) -> Dict {
        self.pdf.resolve_dict(&self.data.inherited.resources).into_owned()
    }

    /// The operators that draw the page, without compression. [`Operations`](crate::Operations)
    /// takes them apart.
    ///
    /// Damaged parts are left out.
    pub fn content_data(&self) -> Result<Vec<u8>> {
        let contents = self.pdf.get(&self.data.dict, "Contents");
        let parts = match &*contents {
            Object::Array(parts) => &parts[..],
            _ => std::slice::from_ref(&*contents),
        };
        let mut data = Vec::new();
        for part in parts {
            let part = self.pdf.resolve(part);
            let Some(stream) = part.as_stream() else { continue };
            match self.pdf.stream_data(stream) {
                Ok(part) => data.extend(part.data),
                Err(crate::Error::TooLarge) => return Err(crate::Error::TooLarge),
                Err(_) => {}
            }
            if data.len() > self.pdf.max_bytes() {
                return Err(crate::Error::TooLarge);
            }
            // The parts count as separate words.
            data.push(b'\n');
        }
        Ok(data)
    }

    /// Reads what is on the page: images, text and shapes, in the order they are drawn.
    pub fn contents(&self) -> Result<Contents<'p>> {
        contents::read(self)
    }

    /// Reads the text of the page, line by line.
    ///
    /// The lines have the order of the file, which is not always that for reading.
    pub fn text(&self) -> Result<String> {
        Ok(self.contents()?.text())
    }

    /// The image that the page consists of, if it is a scan: there is one image that covers nearly
    /// the whole page, and nothing else that is visible. There can be invisible text, which
    /// text recognition adds.
    pub fn scan(&self) -> Result<Option<Scan<'p>>> {
        Ok(self.contents()?.scan(self))
    }

    /// All images that are drawn on the page, each one once.
    pub fn images(&self) -> Result<Vec<Image<'p>>> {
        let mut known = HashSet::new();
        let images = self.contents()?.items.into_iter().filter_map(|item| match item {
            Item::Image(placed) => Some(placed.image),
            _ => None,
        });
        Ok(images.filter(|i| i.number().is_none_or(|number| known.insert(number))).collect())
    }

    /// Turns places on the page into places on the page as it is shown, from the upper left corner
    /// and with `y` growing downwards.
    pub fn to_shown(&self) -> Matrix {
        let Rect { x0, y0, x1, y1 } = self.bounds();
        let (width, height) = self.size();
        let scale = if self.is_sideways() { height } else { width } / (x1 - x0);
        let turned = match self.rotation() {
            0 => [1.0, 0.0, 0.0, -1.0, -x0, y1],
            90 => [0.0, 1.0, 1.0, 0.0, -y0, -x0],
            180 => [-1.0, 0.0, 0.0, 1.0, x1, -y0],
            _ => [0.0, -1.0, -1.0, 0.0, y1, x1],
        };
        Matrix::new(turned.map(|number| number * scale))
    }
}
