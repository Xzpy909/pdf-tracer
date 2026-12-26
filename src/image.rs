//! Images on pages.

use crate::color::{icc_profile, ColorSpace};
use crate::document::{Encoding, Pdf, StreamData};
use crate::error::{Error, Result};
use crate::object::{Dict, Object, Stream};

/// An image in a file.
#[derive(Clone, Debug)]
pub struct Image<'p> {
    pdf: &'p Pdf<'p>,
    stream: Stream,
    number: Option<u32>,
    width: u32,
    height: u32,
    bits: u32,
    is_stencil: bool,
    space: Option<ColorSpace>,
    profile: Option<Stream>,
    /// What the lowest and highest sample stand for, if that is not the usual.
    decode: Option<Vec<(f64, f64)>>,
}

/// Colors of an image.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pixels {
    /// The number of pixels in a row.
    pub width: u32,
    /// The number of rows.
    pub height: u32,
    /// The number of bytes per pixel: 1 for gray, or 3 for red, green and blue.
    pub channels: usize,
    /// The rows from top to bottom, without padding.
    pub data: Vec<u8>,
    /// Whether the file is damaged, so that pixels are wrong or missing.
    pub is_damaged: bool,
}

/// The image that a page consists of, see [`Page::scan`](crate::Page::scan).
#[derive(Clone, Debug)]
pub struct Scan<'p> {
    /// The image as it is stored.
    pub image: Image<'p>,
    /// Whether to swap left and right, before turning the image.
    pub is_mirrored: bool,
    /// How far to turn the image clockwise to get the page: 0, 90, 180 or 270 degrees.
    pub rotation: u16,
}

impl<'p> Image<'p> {
    /// Reads what the dictionary says. The names in it can be short.
    pub(crate) fn read(
        pdf: &'p Pdf<'p>,
        resources: &Dict,
        stream: Stream,
        number: Option<u32>,
    ) -> Option<Image<'p>> {
        let dict = &stream.dict;
        let either = |long, short| {
            let long = pdf.get(dict, long);
            if *long == Object::Null {
                pdf.get(dict, short)
            } else {
                long
            }
        };
        let size = |long, short| {
            let size = u32::try_from(either(long, short).as_integer()?).ok()?;
            Some(size).filter(|&size| size > 0)
        };
        let (width, height) = (size("Width", "W")?, size("Height", "H")?);
        let is_stencil = either("ImageMask", "IM").as_bool().unwrap_or(false);
        let bits = match either("BitsPerComponent", "BPC").as_integer() {
            _ if is_stencil => 1,
            Some(bits @ (1 | 2 | 4 | 8 | 16)) => bits as u32,
            _ => 8,
        };
        let space = either("ColorSpace", "CS").into_owned();
        let decode = either("Decode", "D");
        let decode = decode.as_array().map(|numbers| {
            let numbers: Vec<_> =
                numbers.iter().map(|n| pdf.resolve(n).as_number().unwrap_or(0.0)).collect();
            numbers.as_chunks().0.iter().map(|&[low, high]| (low, high)).collect()
        });
        let profile = icc_profile(pdf, resources, &space).filter(|_| !is_stencil);
        let space = match is_stencil {
            true => Some(ColorSpace::Gray),
            false => ColorSpace::read(pdf, resources, &space),
        };
        let default = space.as_ref().map(|space| space.default_decode(bits));
        let decode = decode.filter(|decode: &Vec<_>| {
            default
                .as_ref()
                .is_none_or(|default| default != decode && decode.len() >= default.len())
        });
        Some(Image { pdf, stream, number, width, height, bits, is_stencil, space, profile, decode })
    }

    /// The number of its object, or `None` if it is in the contents of the page. Images with the
    /// same number are the same.
    pub fn number(&self) -> Option<u32> {
        self.number
    }

    /// The number of pixels in a row.
    pub fn width(&self) -> u32 {
        self.width
    }

    /// The number of rows.
    pub fn height(&self) -> u32 {
        self.height
    }

    /// The number of bits for each component of a color: 1, 2, 4, 8 or 16. JPEG 2000 files have
    /// their own.
    pub fn bits_per_component(&self) -> u32 {
        self.bits
    }

    /// The color space. JPEG 2000 files can have their own.
    pub fn color_space(&self) -> Option<&ColorSpace> {
        self.space.as_ref()
    }

    /// Whether the image only tells which pixels to paint, and not in which color.
    pub fn is_stencil(&self) -> bool {
        self.is_stencil
    }

    /// The dictionary, for everything else.
    pub fn dict(&self) -> &Dict {
        &self.stream.dict
    }

    /// The ICC profile, which tells what the colors are exactly.
    pub fn icc_profile(&self) -> Option<Vec<u8>> {
        Some(self.pdf.stream_data(self.profile.as_ref()?).ok()?.data)
    }

    /// The image that tells how opaque each pixel is, from 0 to 255. It can have another size.
    pub fn soft_mask(&self) -> Option<Image<'p>> {
        self.other("SMask")
    }

    /// The stencil that tells which pixels to show: those that it paints, which are black in
    /// [`Image::pixels`]. It can have another size.
    pub fn stencil(&self) -> Option<Image<'p>> {
        self.other("Mask").filter(|mask| mask.is_stencil)
    }

    fn other(&self, key: &str) -> Option<Image<'p>> {
        let object = self.stream.dict.get(key);
        let number = object.as_ref().map(|id| id.number);
        let stream = self.pdf.resolve(object).as_stream()?.clone();
        Image::read(self.pdf, &Dict::default(), stream, number)
    }

    /// Whether some pixels are transparent.
    pub fn has_mask(&self) -> bool {
        // A list of colors counts too.
        ["SMask", "Mask"].iter().any(|key| {
            matches!(&*self.pdf.get(&self.stream.dict, key), Object::Stream(_) | Object::Array(_))
        }) || self.pdf.get(&self.stream.dict, "SMaskInData").as_integer().is_some_and(|n| n > 0)
    }

    /// The data of the image as it is stored, without compression that is not specific to images.
    pub fn data(&self) -> Result<StreamData> {
        self.pdf.stream_data(&self.stream)
    }

    /// The JPEG file, if the image is one that looks the same outside of the PDF file. It is gray or
    /// has the colors red, green and blue, without a [mask](Image::has_mask).
    pub fn plain_jpeg(&self) -> Result<Option<Vec<u8>>> {
        let is_plain = matches!(self.space, Some(ColorSpace::Gray | ColorSpace::Rgb))
            && self.decode.is_none()
            && !self.is_stencil
            && !self.has_mask();
        if !is_plain {
            return Ok(None);
        }
        let data = self.data()?;
        let is_jpeg = data.encoding == Some(Encoding::Jpeg) && data.data.starts_with(&[0xff, 0xd8]);
        Ok(is_jpeg.then_some(data.data))
    }

    /// Decodes the image to gray or RGB with 8 bits. Stencils are black where they paint, and white
    /// elsewhere. Masks have no effect.
    ///
    /// Image formats give [`Error::Unsupported`]. Get those with [`Image::data`], decode them, and
    /// use [`Image::pixels_from`].
    pub fn pixels(&self) -> Result<Pixels> {
        let data = self.data()?;
        match data.encoding {
            Some(Encoding::Jpeg) => Err(Error::Unsupported("JPEG")),
            Some(Encoding::Jpeg2000) => Err(Error::Unsupported("JPEG 2000")),
            Some(Encoding::Jbig2 { .. }) => Err(Error::Unsupported("JBIG2")),
            None => {
                let mut pixels = self.pixels_from(&data.data)?;
                pixels.is_damaged |= data.is_damaged;
                Ok(pixels)
            }
        }
    }

    /// Turns samples into colors, with the color space of the image. This is for the results of
    /// decoders for the formats in [`Encoding`].
    ///
    /// The samples have [`Image::bits_per_component`] bits, the first ones in the highest bits of
    /// each byte. The components of a pixel are next to each other, and rows start at whole bytes.
    /// For JBIG2, black is 0 here.
    pub fn pixels_from(&self, samples: &[u8]) -> Result<Pixels> {
        let (width, height) = (self.width as usize, self.height as usize);
        let count = width.checked_mul(height).ok_or(Error::TooLarge)?;
        let guess = match samples.len() / count {
            0..3 => ColorSpace::Gray,
            3 => ColorSpace::Rgb,
            _ => ColorSpace::Cmyk,
        };
        let space = self.space.as_ref().unwrap_or(&guess);
        let components = space.components();
        if components == 0 {
            return Err(Error::Invalid("color space of an image"));
        }
        if count.checked_mul(3).is_none_or(|size| size > self.pdf.max_bytes()) {
            return Err(Error::TooLarge);
        }
        let stride = (width * components * self.bits as usize).div_ceil(8);
        let mut out = Pixels {
            width: self.width,
            height: self.height,
            channels: 3,
            data: Vec::new(),
            is_damaged: samples.len() < stride.saturating_mul(height),
        };
        let mut converter = Converter::new(self, space);
        out.channels = converter.channels;
        out.data.reserve_exact(count * out.channels);
        let mut rows = samples.chunks(stride);
        let mut row = vec![0; width * components];
        for _ in 0..height {
            unpack(rows.next().unwrap_or(&[]), self.bits, &mut row);
            converter.convert(&row, &mut out.data);
        }
        Ok(out)
    }
}

/// Gives each sample a byte. Those with 16 bits lose the lower half, and missing ones are zero.
fn unpack(data: &[u8], bits: u32, row: &mut [u8]) {
    let per_byte = (8 / bits) as usize;
    let get = |i: usize| data.get(i).copied().unwrap_or(0);
    match bits {
        16 => row.iter_mut().enumerate().for_each(|(i, sample)| *sample = get(2 * i)),
        8 => row.iter_mut().enumerate().for_each(|(i, sample)| *sample = get(i)),
        _ => {
            let mask = (1 << bits) - 1;
            for (i, samples) in row.chunks_mut(per_byte).enumerate() {
                let byte = get(i);
                for (j, sample) in samples.iter_mut().enumerate() {
                    *sample = byte >> (8 - bits - j as u32 * bits) & mask;
                }
            }
        }
    }
}

/// Turns rows of samples with a byte each into colors.
struct Converter<'a> {
    space: &'a ColorSpace,
    channels: usize,
    method: Method,
}

enum Method {
    /// The samples are the colors.
    Copy,
    /// There is a color for each sample.
    Palette(Vec<[u8; 3]>),
    /// Each component becomes a byte in this way before the conversion from CMYK.
    Cmyk(Vec<[u8; 256]>),
    /// What each sample stands for, by component. The last color is remembered.
    Other { numbers: Vec<Vec<f64>>, last: Option<(Vec<u8>, [u8; 3])> },
}

impl<'a> Converter<'a> {
    fn new(image: &Image, space: &'a ColorSpace) -> Self {
        let bits = image.bits.min(8);
        let highest = (1u32 << bits) - 1;
        let default = space.default_decode(image.bits);
        let decode = image.decode.as_ref().filter(|decode| decode.len() >= default.len());
        let decode = decode.unwrap_or(&default);
        let number = |component: usize, sample: u32| {
            let (low, high) = decode[component];
            low + f64::from(sample) / f64::from(highest) * (high - low)
        };
        let components = space.components();
        let is_usual = image.decode.is_none() && bits == 8;
        let (channels, method) = match space {
            ColorSpace::Gray if is_usual => (1, Method::Copy),
            ColorSpace::Rgb if is_usual => (3, Method::Copy),
            _ if components == 1 => {
                let colors: Vec<_> = (0..=highest).map(|s| space.to_rgb(&[number(0, s)])).collect();
                let is_gray = colors.iter().all(|[r, g, b]| r == g && g == b);
                (if is_gray { 1 } else { 3 }, Method::Palette(colors))
            }
            ColorSpace::Cmyk => {
                let byte = |c, s: usize| (number(c, (s as u32).min(highest)) * 255.0).round() as u8;
                let bytes = (0..4).map(|c| std::array::from_fn(|s| byte(c, s)));
                (3, Method::Cmyk(bytes.collect()))
            }
            _ => {
                let numbers = |c| (0..=highest).map(|s| number(c, s)).collect();
                let numbers = (0..components).map(numbers).collect();
                (3, Method::Other { numbers, last: None })
            }
        };
        Converter { space, channels, method }
    }

    fn convert(&mut self, row: &[u8], out: &mut Vec<u8>) {
        match &mut self.method {
            Method::Copy => out.extend_from_slice(row),
            Method::Palette(colors) => {
                for &sample in row {
                    out.extend_from_slice(&colors[usize::from(sample)][..self.channels]);
                }
            }
            Method::Cmyk(bytes) => {
                for color in row.as_chunks::<4>().0 {
                    let part = |i: usize| 255 - u32::from(bytes[i][usize::from(color[i])]);
                    let black = part(3);
                    out.extend([0, 1, 2].map(|i| ((part(i) * black + 127) / 255) as u8));
                }
            }
            Method::Other { numbers, last } => {
                for samples in row.chunks_exact(numbers.len()) {
                    let known = last.as_ref().filter(|(last, _)| last == samples);
                    let color = known.map(|&(_, color)| color).unwrap_or_else(|| {
                        let numbers = numbers.iter().zip(samples);
                        let color: Vec<f64> = numbers.map(|(n, &s)| n[usize::from(s)]).collect();
                        self.space.to_rgb(&color)
                    });
                    if known.is_none() {
                        *last = Some((samples.to_vec(), color));
                    }
                    out.extend(color);
                }
            }
        }
    }
}
