//! What is on pages: text, images and shapes.

mod common;

use common::{image, stream, File};
use pdf_tracer::{Contents, Encoding, Item, Pdf, Pixels, Text};

const FONT: &str = "/Font << /F << /Type /Font /Subtype /Type1 /BaseFont /Helvetica
    /FirstChar 0 /Widths [500 500 500] >> /G 5 0 R >>";

fn page(entries: &str, contents: &str, others: &[Vec<u8>]) -> Pdf<'static> {
    let entries = format!("/Resources << {FONT} {entries} >>");
    Pdf::open(File::page(&entries, contents, others).build().leak()).unwrap()
}

fn text(contents: &str) -> String {
    page("", contents, &[]).page(0).unwrap().text().unwrap()
}

fn texts(contents: Contents) -> Vec<Text> {
    let items = contents.items.into_iter();
    items.filter_map(|item| if let Item::Text(text) = item { Some(text) } else { None }).collect()
}

#[test]
fn lines_and_words() {
    // The characters have no width here, so only the distances count.
    assert_eq!(text("BT /F 10 Tf 9 50 Td (Star) Tj (fall) Tj ET"), "Starfall");
    assert_eq!(text("BT /F 10 Tf 9 50 Td (Star) Tj 5 0 Td (fall) Tj ET"), "Star fall");
    assert_eq!(text("BT /F 10 Tf 9 50 Td [(Star) -50 (fall) -600 (One)] TJ ET"), "Starfall One");
    assert_eq!(
        text("BT /F 10 Tf 9 50 Td 12 TL (Star) Tj (fall) ' T* (One) Tj ET"),
        "Star\nfall\nOne"
    );
    assert_eq!(
        text("BT /F 10 Tf 9 50 Td (Star ) Tj 0 -12 TD (fall) Tj T* (x) Tj ET"),
        "Star\nfall\nx"
    );
    // Raised, and turned to the side.
    assert_eq!(text("BT /F 10 Tf 9 50 Td (x) Tj 3 Ts (2) Tj ET"), "x2");
    assert_eq!(text("BT /F 10 Tf 0 1 -1 0 50 9 Tm (a) Tj 0 1 -1 0 50 15 Tm (b) Tj ET"), "a b");
}

#[test]
fn places() {
    let pdf = page(
        "",
        "2 0 0 2 10 0 cm 1 0 0 rg BT /F 10 Tf 150 Tz 1 Tc 5 7 Td (\\000\\001) Tj 3 Tr (x) Tj ET",
        &[],
    );
    let texts = texts(pdf.page(0).unwrap().contents().unwrap());
    let [first, second] = &texts[..] else { panic!("{texts:?}") };
    assert_eq!((first.start, first.end), ((20.0, 14.0), (56.0, 14.0)));
    assert_eq!((first.size, &first.font[..]), (20.0, "Helvetica"));
    assert_eq!((first.color, first.is_visible), (Some([255, 0, 0]), true));
    assert_eq!((second.start, second.is_visible), ((56.0, 14.0), false));
}

#[test]
fn encodings() {
    let read = |font: &str, others: &[Vec<u8>], string: &str| {
        let mut objects = vec![font.as_bytes().to_vec()];
        objects.extend_from_slice(others);
        let pdf = page("", &format!("BT /G 10 Tf 9 50 Td {string} Tj ET"), &objects);
        let text = pdf.page(0).unwrap().text().unwrap();
        text
    };
    let simple = "<< /Type /Font /Subtype /Type1 /BaseFont /ABCDEF+Moonforge";
    assert_eq!(read(&format!("{simple} >>"), &[], "(a'\\256)"), "a’fi");
    let windows = format!("{simple} /Encoding /WinAnsiEncoding >>");
    assert_eq!(read(&windows, &[], "(\\351\\200)"), "é€");
    let names = format!("{simple} /Encoding << /Differences [65 /eacute /f_f 200 /a200 /g7] >> >>");
    assert_eq!(read(&names, &[], "(ABC\\310\\311)"), "éffCÈ\u{fffd}");
    let table = stream("", b"1 beginbfrange <41> <43> <3042> endbfrange");
    let font = format!("{simple} /ToUnicode 6 0 R >>");
    assert_eq!(read(&font, &[table], "(ACa)"), "あ\u{3044}a");

    let composite = "<< /Type /Font /Subtype /Type0 /BaseFont /Moonforge /DescendantFonts
        [<< /Subtype /CIDFontType2 /DW 2000 /W [1 [250 750] 3 4 100] >>]";
    let unicode = format!("{composite} /Encoding /UniJIS-UTF16-H >>");
    assert_eq!(read(&unicode, &[], "<30423044>"), "あ\u{3044}");
    let identity = format!("{composite} /Encoding /Identity-H >>");
    assert_eq!(read(&identity, &[], "<00010002>"), "\u{fffd}\u{fffd}");
    let objects = [identity.into_bytes()];
    let pdf = page("", "BT /G 10 Tf <00010002000300040005> Tj ET", &objects);
    let texts = texts(pdf.page(0).unwrap().contents().unwrap());
    assert!((texts[0].end.0 - 32.0).abs() < 1e-9);
}

#[test]
fn hidden_parts() {
    let contents = "/Span << /ActualText (Whiplash) >> BDC BT /F 9 Tf 9 9 Td (W) Tj (h) Tj ET EMC
        q 0 0 5 5 re W n BT /F 9 Tf 50 50 Td (cut off) Tj ET Q
        BT /F 9 Tf 900 50 Td (outside) Tj ET
        /OC /L BDC BT /F 9 Tf 50 50 Td (layer) Tj ET EMC";
    let mut file = File::page(
        &format!("/Resources << {FONT} /Properties << /L 5 0 R >> >>"),
        contents,
        &[b"<< /Type /OCG >>".to_vec()],
    );
    file.objects[0] = b"<< /Pages 2 0 R /OCProperties << /D << /OFF [5 0 R] >> >> >>".to_vec();
    let file = file.build();
    let pdf = Pdf::open(&file).unwrap();
    assert_eq!(pdf.page(0).unwrap().text().unwrap(), "Whiplash");
}

fn form(entries: &str, contents: &str) -> Vec<u8> {
    stream(&format!("/Type /XObject /Subtype /Form {entries}"), contents.as_bytes())
}

#[test]
fn forms() {
    let outer = form(
        "/Matrix [2 0 0 2 0 0] /BBox [0 0 50 50] /Resources << /XObject << /B 6 0 R /A 5 0 R >> >>",
        "q q 1 0 0 1 5 5 cm /B Do /A Do",
    );
    let inner = form("/BBox [0 0 10 10]", "Q Q Q 3 4 20 2 re f");
    let pdf = page("/XObject << /A 5 0 R >>", "/A Do 1 1 1 1 re S", &[outer, inner]);
    let contents = pdf.page(0).unwrap().contents().unwrap();
    let bounds: Vec<_> = contents
        .items
        .iter()
        .map(|item| match item {
            Item::Shape(shape) => shape.bounds,
            item => panic!("{item:?}"),
        })
        .map(|bounds| [bounds.x0, bounds.y0, bounds.x1, bounds.y1])
        .collect();
    assert_eq!(bounds, [[16.0, 18.0, 30.0, 22.0], [1.0, 1.0, 2.0, 2.0]]);
}

/// Each form draws the next one ten times.
#[test]
fn forms_that_take_forever() {
    let forms: Vec<_> = (5..25)
        .map(|number| {
            let entries = format!("/Resources << /XObject << /A {} 0 R >> >>", number + 1);
            form(&entries, &"/A Do ".repeat(10))
        })
        .collect();
    let pdf = page("/XObject << /A 5 0 R >>", "/A Do", &forms);
    let contents = pdf.page(0).unwrap().contents().unwrap();
    assert!(contents.is_cut_off && contents.items.is_empty());
}

#[track_caller]
fn check_pixels(entries: &str, data: &[u8], others: &[Vec<u8>], channels: usize, expected: &[u8]) {
    let mut objects = vec![image(entries, data)];
    objects.extend_from_slice(others);
    let pdf = page("/XObject << /I 5 0 R >>", "/I Do", &objects);
    let images = pdf.page(0).unwrap().images().unwrap();
    let Pixels { data, channels: found, is_damaged, .. } = images[0].pixels().unwrap();
    assert_eq!((found, &data[..], is_damaged), (channels, expected, false));
}

#[test]
fn colors() {
    let check = |entries: &str, data: &[u8], channels, expected: &[u8]| {
        check_pixels(entries, data, &[], channels, expected);
    };
    let size = "/Width 2 /Height 2 /BitsPerComponent";
    check(&format!("{size} 8 /ColorSpace /DeviceGray"), &[1, 2, 3, 4], 1, &[1, 2, 3, 4]);
    check(&format!("{size} 1 /ColorSpace /DeviceGray"), &[0x40, 0x80], 1, &[0, 255, 255, 0]);
    check(&format!("{size} 1 /ImageMask true"), &[0x40, 0x80], 1, &[0, 255, 255, 0]);
    let gray = format!("{size} 4 /ColorSpace /CalGray /Decode [1 0]");
    check(&gray, &[0x0f, 0x30], 1, &[255, 0, 204, 255]);
    let one = "/Width 1 /Height 1 /BitsPerComponent";
    check(&format!("{one} 16 /ColorSpace /DeviceRGB"), &[1, 9, 2, 9, 3, 9], 3, &[1, 2, 3]);
    check(&format!("{one} 8 /ColorSpace /DeviceCMYK"), &[0, 255, 0, 51], 3, &[204, 0, 204]);
    check(&format!("{one} 8 /ColorSpace [/Lab << >>]"), &[255, 128, 128], 3, &[255, 255, 254]);
    let indexed = format!("{size} 2 /ColorSpace [/Indexed /DeviceRGB 1 <0A0B0C 010203>]");
    // The last index is too high.
    check(&indexed, &[0x10, 0x4c], 3, &[10, 11, 12, 1, 2, 3, 1, 2, 3, 10, 11, 12]);
    let function = "<< /FunctionType 2 /Domain [0 1] /N 1 /C0 [1 1 1] /C1 [1 0 0.2] >>";
    let ink = format!("{one} 8 /ColorSpace [/Separation /Ink /DeviceRGB {function}]");
    check(&ink, &[255], 3, &[255, 0, 51]);
    let script = stream("/FunctionType 4 /Domain [0 1 0 1] /Range [0 1]", b"{ add 2 div }");
    let inks = format!("{one} 8 /ColorSpace [/DeviceN [/A /B] /DeviceGray 6 0 R]");
    check_pixels(&inks, &[255, 0], &[script], 3, &[128; 3]);
}

#[test]
fn fax() {
    let expected = std::fs::read("tests/data/fax.raw").unwrap();
    for (name, k) in [("group4", -1), ("group3", 0), ("group3-2d", 1)] {
        let data = std::fs::read(format!("tests/data/fax.{name}")).unwrap();
        for rows in [0, 40] {
            let entries = format!(
                "/Width 100 /Height 40 /ColorSpace /DeviceGray /BitsPerComponent 1 /Filter
                /CCITTFaxDecode /DecodeParms << /K {k} /Columns 100 /Rows {rows} /BlackIs1 true >>"
            );
            let pdf = page("/XObject << /I 5 0 R >>", "/I Do", &[image(&entries, &data)]);
            let found = pdf.page(0).unwrap().images().unwrap()[0].data().unwrap();
            assert_eq!((found.data, found.is_damaged), (expected.clone(), false), "{name}");
        }
    }
}

#[test]
fn image_formats() {
    let size = "/Width 9 /Height 9 /BitsPerComponent 8 /ColorSpace /DeviceRGB";
    let jpeg = b"\xff\xd8 not really";
    let images = [
        image(&format!("{size} /Filter /DCTDecode"), jpeg),
        image(&format!("{size} /Filter [/AHx /DCT] /Decode [1 0 1 0 1 0]"), b"ffd8>"),
        image(
            "/Width 9 /Height 9 /BitsPerComponent 1 /ColorSpace /DeviceGray /Filter /JBIG2Decode
            /DecodeParms << /JBIG2Globals 8 0 R >>",
            b"page",
        ),
        stream("", b"globals"),
    ];
    let objects = "/XObject << /A 5 0 R /B 6 0 R /C 7 0 R >>";
    let pdf = page(objects, "/A Do /B Do /C Do /A Do", &images);
    let images = pdf.page(0).unwrap().images().unwrap();
    assert_eq!(images.iter().map(|image| image.number()).collect::<Vec<_>>(), [5, 6, 7].map(Some));
    assert_eq!(images[0].plain_jpeg().unwrap().unwrap(), jpeg);
    // Its colors are inverted.
    assert_eq!(images[1].plain_jpeg().unwrap(), None);
    assert_eq!(images[1].data().unwrap().encoding, Some(Encoding::Jpeg));
    assert_eq!(images[1].pixels_from(&[0, 1, 255].repeat(81)).unwrap().data[..3], [255, 254, 0]);
    let data = images[2].data().unwrap();
    assert_eq!(data.data, b"page");
    assert_eq!(data.encoding, Some(Encoding::Jbig2 { globals: b"globals".to_vec() }));
}

/// Whether a page is a scan, and how to turn it.
fn scan(entries: &str, contents: &str) -> Option<(bool, u16)> {
    let picture = image("/Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceGray", b"7");
    let stencil = image("/Width 1 /Height 1 /ImageMask true", b"\0");
    let masked =
        image("/Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceGray /SMask 5 0 R", b"7");
    let resources = format!(
        "/Resources << {FONT} /XObject << /I 5 0 R /S 6 0 R /M 7 0 R >>
        /ExtGState << /E << /ca 0.5 >> >> >> {entries}"
    );
    let file = File::page(&resources, contents, &[picture, stencil, masked]).build();
    let pdf = Pdf::open(&file).unwrap();
    let scan = pdf.page(0).unwrap().scan().unwrap()?;
    Some((scan.is_mirrored, scan.rotation))
}

#[test]
fn scans() {
    let upright = Some((false, 0));
    assert_eq!(scan("", "200 0 0 100 0 0 cm /I Do"), upright);
    let text = "BT /F 9 Tf 9 9 Td (Whiplash) Tj ET";
    assert_eq!(scan("", &format!("q 200 0 0 100 0 0 cm /I Do Q 3 Tr {text}")), upright);
    assert_eq!(scan("", &format!("q 200 0 0 100 0 0 cm /I Do Q {text}")), None);
    // A white page below it.
    assert_eq!(scan("", "1 g 0 0 200 100 re f 200 0 0 100 0 0 cm /I Do"), upright);
    // Almost the whole page, but not if there is something else below.
    assert_eq!(scan("", "198 0 0 98 1 1 cm /I Do"), upright);
    assert_eq!(scan("", "0 0 200 100 re f 198 0 0 98 1 1 cm /I Do"), None);
    assert_eq!(scan("", "100 0 0 100 0 0 cm /I Do"), None);
    assert_eq!(scan("", "200 0 0 100 0 0 cm /I Do /I Do"), None);
    assert_eq!(scan("", "/E gs 200 0 0 100 0 0 cm /I Do"), None);
    assert_eq!(scan("", "200 0 0 100 0 0 cm /M Do"), None);
    assert_eq!(scan("", "200 0 0 100 0 0 cm /S Do"), upright);
    assert_eq!(scan("", "1 0 0 rg 200 0 0 100 0 0 cm /S Do"), None);
    assert_eq!(scan("", ""), None);
}

#[test]
fn turned_scans() {
    let upright = "200 0 0 100 0 0 cm /I Do";
    assert_eq!(scan("/Rotate 90", upright), Some((false, 90)));
    assert_eq!(scan("", "-200 0 0 -100 200 100 cm /I Do"), Some((false, 180)));
    assert_eq!(scan("", "0 -100 200 0 0 100 cm /I Do"), Some((false, 90)));
    // The page turns it back.
    assert_eq!(scan("/Rotate 270", "0 -100 200 0 0 100 cm /I Do"), Some((false, 0)));
    assert_eq!(scan("", "-200 0 0 100 200 0 cm /I Do"), Some((true, 0)));
    // Upside down is the same as mirrored and turned.
    assert_eq!(scan("", "200 0 0 -100 0 100 cm /I Do"), Some((true, 180)));
    assert_eq!(scan("", "200 80 -80 100 0 0 cm /I Do"), None);
}
