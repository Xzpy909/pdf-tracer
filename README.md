# pdf-tracer

A PDF reader in Rust, with no dependencies and no `unsafe` code. It takes files apart into pages, and pages into images,
text and shapes, with their places. It does not draw pages, and it does not write files.

```rust
use pdf_tracer::Pdf;

let file = std::fs::read("book.pdf")?;
let pdf = Pdf::open(&file)?;
println!("{:?}, {} pages", pdf.info().title, pdf.page_count());
for page in pdf.pages() {
    if let Some(scan) = page.scan()? {
        // The page is one image. `scan.rotation` tells how to turn it.
        if let Some(jpeg) = scan.image.plain_jpeg()? {
            // The JPEG file, as it was before it came into the PDF.
        } else {
            // Gray or RGB with 8 bits, for images that are not in an image format.
            let pixels = scan.image.pixels()?;
        }
    } else {
        println!("{}", page.text()?);
    }
}
```

`Page::contents` tells where every image, piece of text and shape is on the page. `cargo doc --open` shows the rest.

`cargo run --release --example pages -- FILE.pdf` lists what is on the pages of a file, and with `text` at the end it
prints their text.

## What works

| | |
|---|---|
| Structure | All kinds of cross-reference tables, streams with objects, and files that were changed later |
| Damage | Objects are searched for if the tables are wrong. `Pdf::is_damaged` tells whether that happened, or whether the end is missing |
| Encryption | RC4 and AES with 128 or 256 bits, with a password or without needing one |
| Compression | Flate, LZW, run lengths, fax (CCITT groups 3 and 4), ASCII85 and hexadecimal |
| Images | With masks, ICC profile, 1 to 16 bits, and all color spaces as gray or RGB |
| Scans | Pages that are only an image are recognized, also turned or mirrored ones and those with invisible text |
| Text | With place, size, font and color, in lines and words |
| Document | Title and other information, XMP, table of contents, reading direction |
| Everything else | `Pdf::get`, `Pdf::stream_data` and `Operations` lead to all objects and operators |

## What it does not do

- It does not decode JPEG, JPEG 2000 and JBIG2. `Image::data` returns their data for a decoder, and `Image::pixels_from`
  turns the result into the right colors.
- Colors are not managed. ICC profiles are there for the app to apply, and CMYK is converted with a simple formula.
- Text is what the file says that it is. Some files do not say it for some fonts, which gives U+FFFD. This includes old
  encodings for Chinese, Japanese and Korean without a table for Unicode.
- The lines of text have the order of the file. Text from right to left is often stored back to front.
- Notes and form fields, which lie on top of pages, are not among the contents.
- Files with other kinds of encryption than passwords, such as certificates, give the error `Unsupported`.
- Files have to be in memory as a whole.

## Tests

`cargo test` checks files made by hand, small files from other programs, and many damaged ones. `tests/data/generate.py`
made the files in `tests/data`. To read more damaged files, also of your own:

```sh
PDF_FILES=directory PDF_ROUNDS=1000000 cargo test --test damage -- --nocapture
```

The reader was also compared with Poppler on the 1,134 sample files that come with pdf.js, which are not part of this
repository: the number of pages, the text and the pixels of images. Where they differ, the cause was one of the above, or
damage, as far as it was looked into.

## License

[MIT](LICENSE-MIT) or [Apache 2.0](LICENSE-APACHE), whichever you prefer.
