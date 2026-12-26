//! What is on a page.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use crate::color::ColorSpace;
use crate::document::Pdf;
use crate::error::Result;
use crate::font::Font;
use crate::geometry::{Matrix, Rect};
use crate::image::{Image, Scan};
use crate::object::{Dict, Object};
use crate::operations::{Operation, Operations};
use crate::page::{self, Page};
use crate::text::text_string;

/// What is on a page, in the order it is drawn, see [`Page::contents`].
///
/// Things outside of the page are left out, and so are layers that are hidden at first. Notes and
/// form fields, which are drawn on top of the page, are not included either.
#[derive(Clone, Debug)]
pub struct Contents<'p> {
    /// Images, text and shapes.
    pub items: Vec<Item<'p>>,
    /// Whether the page would take too long to read, so that things are missing.
    pub is_cut_off: bool,
}

/// Something on a page.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum Item<'p> {
    /// An image.
    Image(PlacedImage<'p>),
    /// A piece of text.
    Text(Text),
    /// A line, an area or a gradient.
    Shape(Shape),
}

/// An image and its place on a page.
#[derive(Clone, Debug)]
pub struct PlacedImage<'p> {
    /// The image.
    pub image: Image<'p>,
    /// Where it goes. Before, its width and height are 1, and its lower left corner is at (0, 0).
    pub matrix: Matrix,
    /// The part of the page where it can be seen. This can be too large if it is cut to another
    /// shape than a rectangle.
    pub clip: Rect,
    /// The color in which a stencil is painted, unless that is a pattern.
    pub color: Option<[u8; 3]>,
    /// Whether what is below can be seen through it or changes its colors. Masks that belong to the
    /// image do not count, see [`Image::has_mask`].
    pub is_blended: bool,
}

/// A piece of text.
#[derive(Clone, Debug, PartialEq)]
pub struct Text {
    /// The text. Characters that are not known are U+FFFD.
    pub text: String,
    /// Where the first character starts. Characters stand on this place, or hang from it if the
    /// text is vertical.
    pub start: (f64, f64),
    /// Where the next character would start.
    pub end: (f64, f64),
    /// The height of a line in points.
    pub size: f64,
    /// The name of the font.
    pub font: Arc<str>,
    /// The color, unless that is a pattern.
    pub color: Option<[u8; 3]>,
    /// Whether it can be seen. Scans have invisible text if it was recognized.
    pub is_visible: bool,
    /// The direction in which text goes, with a length of 1.
    direction: (f64, f64),
}

/// A line, an area or a gradient.
#[derive(Clone, Debug, PartialEq)]
pub struct Shape {
    /// A rectangle around it. It can be too large if there are curves.
    pub bounds: Rect,
    /// The color of the area, or that of the line if there is only that. `None` for gradients and
    /// patterns.
    pub color: Option<[u8; 3]>,
}

impl<'p> Contents<'p> {
    /// All text, line by line. The lines have the order of the file.
    pub fn text(&self) -> String {
        let mut out = String::new();
        let mut last: Option<&Text> = None;
        for item in &self.items {
            let Item::Text(text) = item else { continue };
            if text.text.is_empty() {
                continue;
            }
            match last.map(|last| gap(last, text)) {
                Some(Gap::Line) => {
                    out.truncate(out.trim_end_matches(' ').len());
                    out.push('\n');
                }
                Some(Gap::Space) if !out.ends_with(' ') && !text.text.starts_with(' ') => {
                    out.push(' ');
                }
                _ => {}
            }
            out.push_str(&text.text);
            last = Some(text);
        }
        out.truncate(out.trim_end_matches(' ').len());
        out
    }

    pub(crate) fn scan(self, page: &Page) -> Option<Scan<'p>> {
        let bounds = page.bounds();
        // What is below the image cannot be seen.
        let is_image = |item: &Item| matches!(item, Item::Image(_));
        let index = self.items.iter().position(is_image)?;
        let is_invisible = |item: &Item| matches!(item, Item::Text(text) if !text.is_visible);
        let is_alone = self.items[index + 1..].iter().all(is_invisible) && !self.is_cut_off;
        let below = self.items[..index].iter().any(|item| !is_invisible(item));
        let Some(Item::Image(placed)) = self.items.into_iter().nth(index) else { return None };
        let place = placed.matrix.bounds(&Rect { x0: 0.0, y0: 0.0, x1: 1.0, y1: 1.0 });
        let part = place.intersection(&placed.clip).intersection(&bounds).area() / bounds.area();
        let is_solid = match placed.image.is_stencil() {
            // It shows what is below it, which is white here.
            true => placed.color == Some([0; 3]),
            false => !placed.image.has_mask(),
        };
        // Some files have a white area first. Others can still be seen at the border.
        let covers = part >= if below { 0.999 } else { 0.9 };
        let hides = !below || !placed.image.is_stencil();
        if !is_alone || !is_solid || !covers || !hides || placed.is_blended {
            return None;
        }
        let shown = placed.matrix.then(&page.to_shown());
        // Images have their first row at the top.
        let (right, down) = ((shown.a, shown.b), (-shown.c, -shown.d));
        let is_mirrored = right.0 * down.1 - right.1 * down.0 < 0.0;
        let right = if is_mirrored { (-right.0, -right.1) } else { right };
        // Pages that were scanned a little askew are fine.
        let is_straight =
            right.0.abs().min(right.1.abs()) < 0.05 * right.0.abs().max(right.1.abs());
        let rotation = match right {
            (x, y) if x.abs() >= y.abs() => {
                if x > 0.0 {
                    0
                } else {
                    180
                }
            }
            (_, y) => {
                if y > 0.0 {
                    90
                } else {
                    270
                }
            }
        };
        is_straight.then_some(Scan { image: placed.image, is_mirrored, rotation })
    }
}

/// What is between two pieces of text.
enum Gap {
    None,
    Space,
    Line,
}

fn gap(last: &Text, next: &Text) -> Gap {
    let size = last.size.max(next.size);
    let (dx, dy) = (next.start.0 - last.end.0, next.start.1 - last.end.1);
    let (x, y) = last.direction;
    let along = dx * x + dy * y;
    let across = (dx * y - dy * x).abs();
    let is_parallel = x * next.direction.0 + y * next.direction.1 > 0.9;
    // Small raised and lowered characters belong to the line, but text that goes back does not.
    if !is_parallel || across > 0.5 * size || along < -size {
        Gap::Line
    } else if along > 0.15 * size {
        Gap::Space
    } else {
        Gap::None
    }
}

/// What the operators change, and `Q` brings back.
#[derive(Clone)]
struct State {
    matrix: Matrix,
    clip: Rect,
    fill: Paint,
    stroke: Paint,
    has_soft_mask: bool,
    has_blend_mode: bool,
    font: Option<Rc<LoadedFont>>,
    size: f64,
    char_spacing: f64,
    word_spacing: f64,
    /// How much wider text is than usual.
    stretch: f64,
    leading: f64,
    rise: f64,
    mode: i64,
}

#[derive(Clone)]
struct Paint {
    space: ColorSpace,
    color: Option<[u8; 3]>,
    opacity: f64,
}

struct LoadedFont {
    font: Font,
    name: Arc<str>,
}

/// A part of the contents between `BDC` and `EMC`.
#[derive(Default)]
struct Marked {
    is_hidden: bool,
    /// Replaces the text in this part. It is empty after the first piece.
    text: Option<String>,
}

/// Things that pages can use several times.
enum Resource<'p> {
    Image(Box<Image<'p>>),
    Form(Rc<Form>),
}

struct Form {
    dict: Dict,
    data: Vec<u8>,
}

struct Reader<'p> {
    pdf: &'p Pdf<'p>,
    items: Vec<Item<'p>>,
    state: State,
    stack: Vec<State>,
    marked: Vec<Marked>,
    /// A rectangle around the path so far, and whether it becomes the limit of what is visible.
    path: Option<Rect>,
    clips: bool,
    text_matrix: Matrix,
    line_matrix: Matrix,
    fonts: HashMap<u32, Rc<LoadedFont>>,
    objects: HashMap<u32, Rc<Resource<'p>>>,
    /// The numbers of layers that are hidden.
    hidden: HashSet<u32>,
    /// The numbers of the forms that are being read.
    open_forms: Vec<Option<u32>>,
    /// The numbers of the forms that were read at least once.
    known_forms: HashSet<u32>,
    /// Whether what is read now was read before, so that it counts for the budget.
    is_repeated: bool,
    /// How many more operators to read again.
    budget: usize,
}

pub fn read<'p>(page: &Page<'p>) -> Result<Contents<'p>> {
    /// Forms can use others many times, so that small files would take forever.
    const MAX_REPEATED: usize = 5_000_000;
    let paint = Paint { space: ColorSpace::Gray, color: Some([0; 3]), opacity: 1.0 };
    let mut reader = Reader {
        pdf: page.pdf,
        items: Vec::new(),
        state: State {
            matrix: Matrix::IDENTITY,
            clip: page.bounds(),
            fill: paint.clone(),
            stroke: paint,
            has_soft_mask: false,
            has_blend_mode: false,
            font: None,
            size: 1.0,
            char_spacing: 0.0,
            word_spacing: 0.0,
            stretch: 1.0,
            leading: 0.0,
            rise: 0.0,
            mode: 0,
        },
        stack: Vec::new(),
        marked: Vec::new(),
        path: None,
        clips: false,
        text_matrix: Matrix::IDENTITY,
        line_matrix: Matrix::IDENTITY,
        fonts: HashMap::new(),
        objects: HashMap::new(),
        hidden: hidden_layers(page.pdf),
        open_forms: Vec::new(),
        known_forms: HashSet::new(),
        is_repeated: false,
        budget: MAX_REPEATED,
    };
    reader.run(&page.content_data()?, &page.resources());
    Ok(Contents { items: reader.items, is_cut_off: reader.budget == 0 })
}

/// Finds the layers that are not shown at first.
fn hidden_layers(pdf: &Pdf) -> HashSet<u32> {
    let catalog = pdf.catalog();
    let properties = pdf.get_dict(&catalog, "OCProperties");
    let config = pdf.get_dict(&properties, "D");
    let numbers = |dict: &Dict, key: &str| -> HashSet<u32> {
        let array = pdf.get(dict, key);
        let layers = array.as_array().unwrap_or(&[]).iter();
        layers.filter_map(|layer| Some(layer.as_ref()?.number)).collect()
    };
    let mut hidden = numbers(&config, "OFF");
    if pdf.get(&config, "BaseState").as_name() == Some("OFF") {
        hidden.extend(numbers(&properties, "OCGs"));
        let shown = numbers(&config, "ON");
        hidden.retain(|layer| !shown.contains(layer));
    }
    hidden
}

/// Reads a matrix from operands, or an array.
fn matrix(numbers: &[f64]) -> Option<Matrix> {
    Some(Matrix::new(numbers.try_into().ok()?))
}

impl<'p> Reader<'p> {
    fn run(&mut self, data: &[u8], resources: &Dict) {
        let depth = self.stack.len();
        for operation in Operations::new(data) {
            if self.budget == 0 {
                return;
            }
            self.budget -= usize::from(self.is_repeated);
            self.operation(&operation, resources, depth);
        }
    }

    /// `depth` is how many states belong to what is outside of a form.
    fn operation(&mut self, operation: &Operation, resources: &Dict, depth: usize) {
        /// Damaged files can have a lot without `Q`.
        const MAX_STATES: usize = 10_000;
        let operands = &operation.operands;
        let numbers: Vec<f64> = operands.iter().filter_map(Object::as_number).collect();
        let number = |index: usize| numbers.get(index).copied().unwrap_or(0.0);
        let name = || operands.last().and_then(Object::as_name);
        let state = &mut self.state;
        match operation.operator {
            "q" if self.stack.len() < MAX_STATES => self.stack.push(state.clone()),
            "Q" if self.stack.len() > depth => *state = self.stack.pop().unwrap(),
            "cm" => {
                if let Some(matrix) = matrix(&numbers) {
                    state.matrix = matrix.then(&state.matrix);
                }
            }
            "gs" => self.graphics_state(name(), resources),

            "m" | "l" => self.add_points(&[(number(0), number(1))]),
            "c" => self.add_points(&[
                (number(0), number(1)),
                (number(2), number(3)),
                (number(4), number(5)),
            ]),
            "v" | "y" => self.add_points(&[(number(0), number(1)), (number(2), number(3))]),
            "re" => {
                let (x, y, width, height) = (number(0), number(1), number(2), number(3));
                self.add_points(&[
                    (x, y),
                    (x + width, y),
                    (x, y + height),
                    (x + width, y + height),
                ]);
            }
            "W" | "W*" => self.clips = true,
            "f" | "F" | "f*" | "B" | "B*" | "b" | "b*" => self.paint_path(true),
            "S" | "s" => self.paint_path(false),
            "n" => self.end_path(),
            "sh" => {
                let bounds = state.clip;
                let is_visible = state.fill.opacity > 0.0;
                self.add_shape(bounds, None, is_visible);
            }

            "g" | "rg" | "k" => state.fill.set(device_space(operation.operator), &numbers),
            "G" | "RG" | "K" => state.stroke.set(device_space(operation.operator), &numbers),
            "cs" | "CS" => {
                let space = operands.last();
                let space = space.and_then(|space| ColorSpace::read(self.pdf, resources, space));
                let is_fill = operation.operator == "cs";
                let paint = if is_fill { &mut state.fill } else { &mut state.stroke };
                paint.space = space.unwrap_or(ColorSpace::Pattern);
                let is_pattern = matches!(paint.space, ColorSpace::Pattern);
                paint.color = (!is_pattern).then(|| paint.space.first_color());
            }
            "sc" | "scn" => state.fill.set_components(&numbers),
            "SC" | "SCN" => state.stroke.set_components(&numbers),

            "BT" => {
                self.text_matrix = Matrix::IDENTITY;
                self.line_matrix = Matrix::IDENTITY;
            }
            "Tc" => state.char_spacing = number(0),
            "Tw" => state.word_spacing = number(0),
            "Tz" => state.stretch = number(0) / 100.0,
            "TL" => state.leading = number(0),
            "Ts" => state.rise = number(0),
            "Tr" => state.mode = number(0) as i64,
            "Tf" => {
                state.size = number(0);
                if let Some(name) = operands.first().and_then(Object::as_name) {
                    let fonts = self.pdf.get_dict(resources, "Font");
                    self.state.font = self.load_font(fonts.get(name));
                }
            }
            "Td" => self.move_line(number(0), number(1)),
            "TD" => {
                state.leading = -number(1);
                self.move_line(number(0), number(1));
            }
            "Tm" => {
                if let Some(matrix) = matrix(&numbers) {
                    self.text_matrix = matrix;
                    self.line_matrix = matrix;
                }
            }
            "T*" => self.next_line(),
            "Tj" => self.show_text(operands),
            "TJ" => self.show_text(operands.first().and_then(Object::as_array).unwrap_or(&[])),
            "'" => {
                self.next_line();
                self.show_text(operands);
            }
            "\"" => {
                state.word_spacing = number(0);
                state.char_spacing = number(1);
                self.next_line();
                self.show_text(operands.get(2..).unwrap_or(&[]));
            }

            "Do" => {
                if let Some(name) = name() {
                    let objects = self.pdf.get_dict(resources, "XObject");
                    self.draw_object(objects.get(name), resources);
                }
            }
            "BI" => {
                let stream = operands.first().and_then(Object::as_stream);
                let image = stream.and_then(|s| Image::read(self.pdf, resources, s.clone(), None));
                if let Some(image) = image {
                    self.draw_image(image);
                }
            }

            "BMC" => self.marked.push(Marked::default()),
            "BDC" => self.begin_marked(operands, resources),
            "EMC" => drop(self.marked.pop()),
            _ => {}
        }
    }

    fn graphics_state(&mut self, name: Option<&str>, resources: &Dict) {
        let Some(name) = name else { return };
        let states = self.pdf.get_dict(resources, "ExtGState");
        let dict = self.pdf.get_dict(&states, name);
        let state = &mut self.state;
        if let Some(opacity) = self.pdf.get(&dict, "ca").as_number() {
            state.fill.opacity = opacity;
        }
        if let Some(opacity) = self.pdf.get(&dict, "CA").as_number() {
            state.stroke.opacity = opacity;
        }
        if dict.contains("SMask") {
            state.has_soft_mask = self.pdf.get(&dict, "SMask").as_dict().is_some();
        }
        if dict.contains("BM") {
            let mode = self.pdf.get(&dict, "BM");
            // Of a list, the first one that is known counts.
            let mode = mode.as_array().and_then(|modes| modes.first()).unwrap_or(&mode);
            state.has_blend_mode = !matches!(mode.as_name(), Some("Normal" | "Compatible") | None);
        }
        if let Some([font, size]) = self.pdf.get(&dict, "Font").as_array() {
            state.size = size.as_number().unwrap_or(1.0);
            self.state.font = self.load_font(font);
        }
    }

    fn add_points(&mut self, points: &[(f64, f64)]) {
        let points = points.iter().map(|&(x, y)| self.state.matrix.apply(x, y));
        let old = self.path.map(|path| [(path.x0, path.y0), (path.x1, path.y1)]);
        self.path = Rect::around(old.into_iter().flatten().chain(points));
    }

    fn paint_path(&mut self, fills: bool) {
        if let Some(path) = self.path {
            let paint = if fills { &self.state.fill } else { &self.state.stroke };
            let is_visible = paint.opacity > 0.0;
            self.add_shape(path, paint.color, is_visible);
        }
        self.end_path();
    }

    fn end_path(&mut self) {
        if let Some(path) = self.path.take().filter(|_| self.clips) {
            self.state.clip = self.state.clip.intersection(&path);
        }
        self.clips = false;
    }

    fn is_hidden(&self) -> bool {
        self.state.clip.area() <= 0.0 || self.marked.iter().any(|marked| marked.is_hidden)
    }

    fn add_shape(&mut self, bounds: Rect, color: Option<[u8; 3]>, is_visible: bool) {
        if is_visible && !self.is_hidden() && bounds.touches(&self.state.clip) {
            let bounds = bounds.intersection(&self.state.clip);
            self.items.push(Item::Shape(Shape { bounds, color }));
        }
    }

    /// Reads a font, or remembers it.
    fn load_font(&mut self, object: &Object) -> Option<Rc<LoadedFont>> {
        let number = object.as_ref().map(|id| id.number);
        if let Some(font) = number.and_then(|number| self.fonts.get(&number)) {
            return Some(font.clone());
        }
        let font = Font::read(self.pdf, self.pdf.resolve(object).as_dict()?);
        let name = Arc::from(&font.name[..]);
        let font = Rc::new(LoadedFont { font, name });
        if let Some(number) = number {
            self.fonts.insert(number, font.clone());
        }
        Some(font)
    }

    fn move_line(&mut self, x: f64, y: f64) {
        self.line_matrix = Matrix::new([1.0, 0.0, 0.0, 1.0, x, y]).then(&self.line_matrix);
        self.text_matrix = self.line_matrix;
    }

    fn next_line(&mut self) {
        self.move_line(0.0, -self.state.leading);
    }

    /// Shows strings. Numbers between them move the next one back, in thousandths of the size.
    fn show_text(&mut self, parts: &[Object]) {
        /// From here on, a distance is a space between words.
        const SPACE: f64 = 0.2;
        let state = &self.state;
        let Some(loaded) = state.font.clone() else { return };
        let is_vertical = loaded.font.is_vertical;
        let stretch = if is_vertical { 1.0 } else { state.stretch };
        let mut text = String::new();
        // How far the text goes.
        let mut distance = 0.0;
        let mut start = None;
        for part in parts {
            if let Some(number) = part.as_number() {
                let step = -number / 1000.0;
                distance += step * state.size * stretch;
                let is_gap = if is_vertical { step < -SPACE } else { step > SPACE };
                if is_gap && !text.is_empty() && !text.ends_with(' ') {
                    text.push(' ');
                }
            }
            loaded.font.chars(part.as_string().unwrap_or(&[]), |char| {
                start.get_or_insert(distance);
                match char.text {
                    // The distance before it was taken for a space already.
                    Some(new) if new == " " && text.ends_with(' ') => {}
                    Some(new) => text.push_str(&new),
                    None => text.push(char::REPLACEMENT_CHARACTER),
                }
                let spacing = if char.is_space { state.word_spacing } else { 0.0 };
                let advance = char.advance * state.size + state.char_spacing + spacing;
                distance += advance * stretch;
            });
        }
        let along = |distance: f64| if is_vertical { (0.0, distance) } else { (distance, 0.0) };
        let to_page = self.text_matrix.then(&state.matrix);
        let place = |distance| {
            let (x, y) = along(distance);
            to_page.apply(x, y + state.rise)
        };
        let (start, end) = (start.map(place), place(distance));
        // The next text starts where this one ends.
        let (x, y) = along(distance);
        self.text_matrix = Matrix::new([1.0, 0.0, 0.0, 1.0, x, y]).then(&self.text_matrix);
        let Some(start) = start else { return };

        let length = |x: f64, y: f64| x.hypot(y);
        // Up, or to the right for vertical text, for the height of lines.
        let size = match is_vertical {
            true => length(to_page.a, to_page.b),
            false => length(to_page.c, to_page.d),
        } * state.size.abs();
        // A negative size turns the text around.
        let sign = if is_vertical { -1.0 } else { state.size.signum() };
        let (x, y) = if is_vertical { (to_page.c, to_page.d) } else { (to_page.a, to_page.b) };
        let norm = length(x, y);
        let direction = if norm > 0.0 { (x / norm * sign, y / norm * sign) } else { (sign, 0.0) };

        let fills = matches!(state.mode, 0 | 2 | 4 | 6);
        let paint = if fills { &state.fill } else { &state.stroke };
        let is_visible = !matches!(state.mode, 3 | 7) && paint.opacity > 0.0;
        let color = paint.color;
        let bounds = Rect::around([start, end]).unwrap_or_default();
        if self.is_hidden() || !bounds.touches(&self.state.clip) {
            return;
        }
        if let Some(marked) = self.marked.iter_mut().find(|marked| marked.text.is_some()) {
            text = marked.text.replace(String::new()).unwrap_or_default();
        }
        let font = loaded.name.clone();
        let text = Text { text, start, end, size, font, color, is_visible, direction };
        self.items.push(Item::Text(text));
    }

    /// Draws an image or a form.
    fn draw_object(&mut self, object: &Object, resources: &Dict) {
        const MAX_DEPTH: usize = 30;
        let number = object.as_ref().map(|id| id.number);
        let known = number.and_then(|number| self.objects.get(&number)).cloned();
        let Some(object) = known.or_else(|| self.load_object(object, number, resources)) else {
            return;
        };
        let form = match &*object {
            Resource::Image(image) => {
                if !self.is_layer_hidden(image.dict().get("OC")) {
                    self.draw_image((**image).clone());
                }
                return;
            }
            Resource::Form(form) => form.clone(),
        };
        let is_open = number.is_some() && self.open_forms.contains(&number);
        let is_too_deep = self.open_forms.len() >= MAX_DEPTH;
        if is_open || is_too_deep || self.is_layer_hidden(form.dict.get("OC")) {
            return;
        }
        let outer = self.state.clone();
        let outer_stack = self.stack.len();
        let outer_marked = self.marked.len();
        let outer_path = self.path.take();
        let outer_text = (self.text_matrix, self.line_matrix);
        if let Some(matrix) = self.pdf.get_numbers(&form.dict, "Matrix").and_then(|m| matrix(&m)) {
            self.state.matrix = matrix.then(&self.state.matrix);
        }
        if let Some(bounds) = page::rect(self.pdf, form.dict.get("BBox")) {
            let bounds = self.state.matrix.bounds(&bounds);
            self.state.clip = self.state.clip.intersection(&bounds);
        }
        // Old files leave out the resources if they are those of the page.
        let own = self.pdf.get(&form.dict, "Resources");
        self.open_forms.push(number);
        let was_repeated = self.is_repeated;
        self.is_repeated = number.is_none_or(|number| !self.known_forms.insert(number));
        self.run(&form.data, own.as_dict().unwrap_or(resources));
        self.is_repeated = was_repeated;
        self.open_forms.pop();
        self.stack.truncate(outer_stack);
        self.marked.truncate(outer_marked);
        self.path = outer_path;
        self.clips = false;
        (self.text_matrix, self.line_matrix) = outer_text;
        self.state = outer;
    }

    fn load_object(
        &mut self,
        object: &Object,
        number: Option<u32>,
        resources: &Dict,
    ) -> Option<Rc<Resource<'p>>> {
        let object = self.pdf.resolve(object);
        let stream = object.as_stream()?;
        let subtype = self.pdf.get(&stream.dict, "Subtype");
        let object = if subtype.as_name() == Some("Image") {
            let image = Image::read(self.pdf, resources, stream.clone(), number)?;
            Resource::Image(Box::new(image))
        } else {
            let data = self.pdf.stream_data(stream).ok()?.data;
            Resource::Form(Rc::new(Form { dict: stream.dict.clone(), data }))
        };
        let object = Rc::new(object);
        if let Some(number) = number {
            self.objects.insert(number, object.clone());
        }
        Some(object)
    }

    fn draw_image(&mut self, image: Image<'p>) {
        let state = &self.state;
        let place = state.matrix.bounds(&Rect { x0: 0.0, y0: 0.0, x1: 1.0, y1: 1.0 });
        if self.is_hidden() || state.fill.opacity <= 0.0 || !place.touches(&state.clip) {
            return;
        }
        self.items.push(Item::Image(PlacedImage {
            image,
            matrix: state.matrix,
            clip: state.clip,
            color: state.fill.color,
            is_blended: state.fill.opacity < 1.0 || state.has_soft_mask || state.has_blend_mode,
        }));
    }

    fn begin_marked(&mut self, operands: &[Object], resources: &Dict) {
        let mut marked = Marked::default();
        if let [tag, properties] = operands {
            let lists = self.pdf.get_dict(resources, "Properties");
            let properties = match properties {
                Object::Name(name) => lists.get(name),
                object => object,
            };
            if tag.as_name() == Some("OC") {
                marked.is_hidden = self.is_layer_hidden(properties);
            }
            let dict = self.pdf.resolve_dict(properties);
            let text = self.pdf.get(&dict, "ActualText");
            marked.text = text.as_string().map(text_string);
        }
        self.marked.push(marked);
    }

    /// Whether a layer, or all in a group of layers, are hidden.
    fn is_layer_hidden(&self, layer: &Object) -> bool {
        if self.hidden.is_empty() {
            return false;
        }
        let is_hidden = |layer: &Object| {
            layer.as_ref().is_some_and(|layer| self.hidden.contains(&layer.number))
        };
        if is_hidden(layer) {
            return true;
        }
        let dict = self.pdf.resolve_dict(layer);
        match dict.get("OCGs") {
            Object::Null => false,
            Object::Array(layers) => !layers.is_empty() && layers.iter().all(is_hidden),
            layer => {
                let layers = self.pdf.resolve(layer);
                match layers.as_array() {
                    Some(layers) => !layers.is_empty() && layers.iter().all(is_hidden),
                    None => is_hidden(layer),
                }
            }
        }
    }
}

fn device_space(operator: &str) -> ColorSpace {
    match operator {
        "g" | "G" => ColorSpace::Gray,
        "rg" | "RG" => ColorSpace::Rgb,
        _ => ColorSpace::Cmyk,
    }
}

impl Paint {
    fn set(&mut self, space: ColorSpace, numbers: &[f64]) {
        self.space = space;
        self.set_components(numbers);
    }

    fn set_components(&mut self, numbers: &[f64]) {
        let is_pattern = matches!(self.space, ColorSpace::Pattern);
        self.color = (!is_pattern).then(|| self.space.to_rgb(numbers));
    }
}
