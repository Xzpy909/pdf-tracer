//! A PDF reader with no dependencies and no unsafe code.
//!
//! It takes files apart into pages, and pages into images, text and shapes. It does not draw pages.
//!
//! ```no_run
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! let file = std::fs::read("book.pdf")?;
//! let pdf = pdf_tracer::Pdf::open(&file)?;
//! println!("{:?}, {} pages", pdf.info().title, pdf.page_count());
//! for page in pdf.pages() {
//!     if let Some(scan) = page.scan()? {
//!         // The page is one image.
//!         println!("{} x {} pixels", scan.image.width(), scan.image.height());
//!     } else {
//!         println!("{}", page.text()?);
//!     }
//! }
//! # Ok(())
//! # }
//! ```
//!
//! [`Page::contents`] tells where everything is on a page. For what this library has no functions
//! for, [`Pdf::catalog`], [`Pdf::get`] and [`Pdf::stream_data`] lead to all objects of a file.
//!
//! Damaged files are read as far as possible, see [`Pdf::is_damaged`].

mod color;
mod contents;
mod crypt;
mod document;
mod error;
mod filter;
mod font;
mod function;
mod geometry;
mod image;
mod object;
mod operations;
mod outline;
mod page;
mod parser;
mod text;
mod xref;

pub use color::{ColorSpace, Inks, Lab};
pub use contents::{Contents, Item, PlacedImage, Shape, Text};
pub use document::{Encoding, Pdf, StreamData};
pub use error::{Error, Result};
pub use geometry::{Matrix, Rect};
pub use image::{Image, Pixels, Scan};
pub use object::{Dict, Object, Ref, Stream};
pub use operations::{Operation, Operations};
pub use outline::{Info, OutlineEntry, ReadingDirection};
pub use page::Page;
pub use text::text_string;
