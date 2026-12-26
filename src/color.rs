//! Color spaces.

use std::sync::Arc;

use crate::document::Pdf;
use crate::function::Function;
use crate::object::{Dict, Object, Stream};

/// What the numbers of a color mean.
///
/// Colors are never adapted to a screen: calibrated spaces and those with an ICC profile count as
/// the plain ones with as many components.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum ColorSpace {
    /// One component, from black to white.
    Gray,
    /// Red, green and blue.
    Rgb,
    /// Cyan, magenta, yellow and black, as for printing.
    Cmyk,
    /// Lightness and two components for the color.
    Lab(Lab),
    /// Indices into a list of colors, here as RGB.
    Indexed(Arc<Vec<[u8; 3]>>),
    /// Inks other than the usual ones.
    Inks(Arc<Inks>),
    /// Patterns, which images do not use.
    Pattern,
}

/// The limits of a Lab color space.
#[derive(Clone, Debug)]
pub struct Lab {
    range: [f64; 4],
}

/// How to show inks that a screen does not have.
#[derive(Debug)]
pub struct Inks {
    count: usize,
    alternate: ColorSpace,
    function: Option<Function>,
}

impl ColorSpace {
    /// Reads a color space. Names can stand for one in the resources of the page.
    pub(crate) fn read(pdf: &Pdf, resources: &Dict, object: &Object) -> Option<ColorSpace> {
        ColorSpace::read_at_depth(pdf, resources, object, 0)
    }

    fn read_at_depth(
        pdf: &Pdf,
        resources: &Dict,
        object: &Object,
        depth: usize,
    ) -> Option<ColorSpace> {
        const MAX_DEPTH: usize = 8;
        if depth > MAX_DEPTH {
            return None;
        }
        let read = |object| ColorSpace::read_at_depth(pdf, resources, object, depth + 1);
        let object = pdf.resolve(object);
        let empty = [];
        let (name, rest) = match &*object {
            Object::Name(name) => (name.clone(), &empty[..]),
            Object::Array(array) => {
                let (name, rest) = array.split_first()?;
                (pdf.resolve(name).as_name()?.to_owned(), rest)
            }
            _ => return None,
        };
        let part = |index: usize| rest.get(index).map(|part| pdf.resolve(part).into_owned());
        Some(match &name[..] {
            "DeviceGray" | "G" | "CalGray" => ColorSpace::Gray,
            "DeviceRGB" | "RGB" | "CalRGB" => ColorSpace::Rgb,
            "DeviceCMYK" | "CMYK" | "CalCMYK" => ColorSpace::Cmyk,
            "Pattern" => ColorSpace::Pattern,
            "Lab" => {
                let dict = part(0)?;
                let range = pdf.get_numbers(dict.as_dict()?, "Range");
                let range = range.and_then(|range| range.try_into().ok());
                ColorSpace::Lab(Lab { range: range.unwrap_or([-100.0, 100.0, -100.0, 100.0]) })
            }
            "ICCBased" => {
                let object = part(0)?;
                let dict = object.as_dict()?;
                let count = pdf.get(dict, "N").as_integer();
                let alternate = || read(dict.get("Alternate"));
                let alternate =
                    alternate().filter(|space| Some(space.components() as i64) == count);
                match (alternate, count) {
                    (Some(alternate), _) => alternate,
                    (None, Some(1)) => ColorSpace::Gray,
                    (None, Some(3)) => ColorSpace::Rgb,
                    (None, Some(4)) => ColorSpace::Cmyk,
                    _ => return None,
                }
            }
            "Indexed" | "I" => {
                let base = read(rest.first()?)?;
                let count = part(1)?.as_integer()?.clamp(0, 255) as usize + 1;
                let table = match part(2)? {
                    Object::String(table) => table,
                    Object::Stream(stream) => pdf.stream_data(&stream).ok()?.data,
                    _ => return None,
                };
                if matches!(base, ColorSpace::Indexed(_) | ColorSpace::Pattern) {
                    return None;
                }
                ColorSpace::Indexed(Arc::new(base.palette(&table, count)))
            }
            "Separation" | "DeviceN" => {
                let count = part(0)?.as_array().map_or(1, |inks| inks.len());
                // More than any device has.
                if count > 32 {
                    return None;
                }
                let alternate = read(rest.get(1)?)?;
                let function = rest.get(2).and_then(|function| Function::read(pdf, function));
                ColorSpace::Inks(Arc::new(Inks { count, alternate, function }))
            }
            _ => {
                let spaces = pdf.get_dict(resources, "ColorSpace");
                return read(Some(spaces.get(&name)).filter(|space| **space != Object::Null)?);
            }
        })
    }

    /// Makes a list of colors out of bytes.
    fn palette(&self, table: &[u8], count: usize) -> Vec<[u8; 3]> {
        let components = self.components();
        let range = self.default_decode(8);
        let color = |i: usize| {
            let numbers = (0..components).map(|j| {
                let byte = table.get(i * components + j).copied().unwrap_or(0);
                range[j].0 + f64::from(byte) / 255.0 * (range[j].1 - range[j].0)
            });
            self.to_rgb(&numbers.collect::<Vec<_>>())
        };
        (0..count).map(color).collect()
    }

    /// How many numbers a color has.
    pub fn components(&self) -> usize {
        match self {
            ColorSpace::Gray | ColorSpace::Indexed(_) => 1,
            ColorSpace::Rgb | ColorSpace::Lab(_) => 3,
            ColorSpace::Cmyk => 4,
            ColorSpace::Inks(inks) => inks.count,
            ColorSpace::Pattern => 0,
        }
    }

    /// What the lowest and highest sample of an image stand for, for each component.
    pub(crate) fn default_decode(&self, bits: u32) -> Vec<(f64, f64)> {
        match self {
            ColorSpace::Lab(Lab { range: [a, b, c, d], .. }) => {
                vec![(0.0, 100.0), (*a, *b), (*c, *d)]
            }
            ColorSpace::Indexed(_) => vec![(0.0, f64::from((1u32 << bits.min(16)) - 1))],
            _ => vec![(0.0, 1.0); self.components()],
        }
    }

    /// The color at first, before the file chooses one.
    pub(crate) fn first_color(&self) -> [u8; 3] {
        match self {
            ColorSpace::Cmyk => [0; 3],
            ColorSpace::Inks(inks) => self.to_rgb(&vec![1.0; inks.count]),
            _ => self.to_rgb(&vec![0.0; self.components()]),
        }
    }

    /// Turns a color into RGB. Numbers that are missing are zero.
    pub fn to_rgb(&self, color: &[f64]) -> [u8; 3] {
        let get = |index: usize| color.get(index).copied().unwrap_or(0.0);
        // Converting to a whole number keeps it between 0 and 255.
        let byte = |part: f64| (part * 255.0).round() as u8;
        match self {
            ColorSpace::Gray => [byte(get(0)); 3],
            ColorSpace::Rgb => [0, 1, 2].map(|i| byte(get(i))),
            ColorSpace::Cmyk => {
                let part = |i: usize| 1.0 - get(i).clamp(0.0, 1.0);
                [0, 1, 2].map(|i| byte(part(i) * part(3)))
            }
            ColorSpace::Lab(lab) => lab.to_rgb([0, 1, 2].map(get)),
            ColorSpace::Indexed(colors) => {
                let index = (get(0) as usize).min(colors.len().saturating_sub(1));
                colors.get(index).copied().unwrap_or_default()
            }
            ColorSpace::Inks(inks) => match &inks.function {
                Some(function) => inks.alternate.to_rgb(&function.call(color)),
                // Without the function, the best guess is how much ink there is.
                None => {
                    let ink = (0..inks.count).map(get).fold(0.0, f64::max);
                    [byte(1.0 - ink); 3]
                }
            },
            ColorSpace::Pattern => [0; 3],
        }
    }
}

impl Lab {
    fn to_rgb(&self, [l, a, b]: [f64; 3]) -> [u8; 3] {
        let [min_a, max_a, min_b, max_b] = self.range;
        let middle = (l + 16.0) / 116.0;
        let part = |x: f64| {
            if x >= 6.0 / 29.0 {
                x.powi(3)
            } else {
                108.0 / 841.0 * (x - 4.0 / 29.0)
            }
        };
        let a = a.min(max_a).max(min_a) / 500.0;
        let b = b.min(max_b).max(min_b) / 200.0;
        // The white of the space, whichever it is, becomes that of the screen.
        let [x, y, z] = [middle + a, middle, middle - b].map(part);
        let (x, z) = (x * 0.9505, z * 1.089);
        [
            3.2406 * x - 1.5372 * y - 0.4986 * z,
            -0.9689 * x + 1.8758 * y + 0.0415 * z,
            0.0557 * x - 0.2040 * y + 1.0570 * z,
        ]
        .map(|x| {
            let x = x.clamp(0.0, 1.0);
            let x = if x <= 0.0031308 { 12.92 * x } else { 1.055 * x.powf(1.0 / 2.4) - 0.055 };
            (x * 255.0).round() as u8
        })
    }
}

/// Finds the ICC profile of a color space, or of the one that a list of colors is in.
pub fn icc_profile(pdf: &Pdf, resources: &Dict, object: &Object) -> Option<Stream> {
    let mut object = pdf.resolve(object).into_owned();
    for _ in 0..4 {
        match &object {
            Object::Name(name) => {
                let spaces = pdf.get_dict(resources, "ColorSpace");
                object = pdf.get(&spaces, name).into_owned();
            }
            Object::Array(array) => {
                let part = pdf.resolve(array.get(1)?).into_owned();
                match pdf.resolve(&array[0]).as_name()? {
                    "ICCBased" => return part.as_stream().cloned(),
                    "Indexed" | "I" => object = part,
                    _ => return None,
                }
            }
            _ => return None,
        }
    }
    None
}
