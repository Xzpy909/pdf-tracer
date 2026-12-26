//! How files are put together: tables, streams with objects, the tree of pages, and repairs.

mod common;

use common::{stream, File};
use pdf_tracer::{Error, Object, Pdf, ReadingDirection, Rect};

const PAGE: &str =
    "/Resources << /Font << /F << /Type /Font /Subtype /Type1 /BaseFont /Courier >> >> >>";

fn text_file(text: &str) -> File {
    File::page(PAGE, &format!("BT /F 10 Tf 10 50 Td ({text}) Tj ET"), &[])
}

#[track_caller]
fn check(file: &[u8], expected: &str, is_damaged: bool) {
    let pdf = Pdf::open(file).unwrap();
    assert_eq!(pdf.page_count(), 1);
    assert_eq!(pdf.page(0).unwrap().text().unwrap(), expected);
    assert_eq!(pdf.is_damaged(), is_damaged);
}

fn replace(file: &[u8], from: &str, to: &str) -> Vec<u8> {
    let at = file.windows(from.len()).rposition(|part| part == from.as_bytes()).unwrap();
    [&file[..at], to.as_bytes(), &file[at + from.len()..]].concat()
}

#[test]
fn whole_file() {
    let mut file = text_file("Calypso");
    file.trailer = "/Info << /Title (Whiplash) /Author <FEFF3042> /Subject ( ) >>".into();
    let file = file.build();
    check(&file, "Calypso", false);
    let pdf = Pdf::open(&file).unwrap();
    assert_eq!(pdf.version(), "1.7");
    assert!(!pdf.is_encrypted());
    let info = pdf.info();
    assert_eq!(info.title.as_deref(), Some("Whiplash"));
    assert_eq!(info.author.as_deref(), Some("あ"));
    assert_eq!(info.subject, None);
    assert_eq!(pdf.numbers(), [1, 2, 3, 4]);
    assert_eq!(pdf.object(9), Object::Null);
}

#[test]
fn data_around_the_file() {
    let file = text_file("Calypso").build();
    check(&[b"junk\n", &file[..]].concat(), "Calypso", false);
    check(&[&file[..], &[0; 1000]].concat(), "Calypso", false);
}

/// An object that is changed at the end of the file.
#[test]
fn later_changes() {
    let mut file = text_file("Calypso").build();
    let before = replace(&file, "startxref", "@");
    let table = before.iter().rposition(|&b| b == b'@').unwrap();
    let old: String = before[table + 2..].iter().map(|&b| char::from(b)).take(20).collect();
    let old = old.lines().next().unwrap().to_owned();
    let place = file.len();
    file.extend(b"4 0 obj\n");
    file.extend(stream("", b"BT /F 10 Tf 10 50 Td (Moonforge) Tj ET"));
    let start = file.len() + 9;
    file.extend(format!("\nendobj\n\nxref\n4 1\n{place:010} 00000 n \n").bytes());
    file.extend(format!("trailer\n<< /Root 1 0 R /Prev {old} >>\nstartxref\n{start}").bytes());
    file.extend(b"\n%%EOF\n");
    check(&file, "Moonforge", false);
    // The older table is not enough if the end is lost.
    let file = replace(&file, "startxref", "x");
    check(&file, "Moonforge", true);
    check(&replace(&file, "startxref", "x"), "Moonforge", true);
}

/// Puts all objects but the contents into a stream, and the table as well.
fn compressed_file() -> (Vec<u8>, usize) {
    let file = text_file("Calypso");
    let mut places = String::new();
    let mut objects = Vec::new();
    for (i, object) in file.objects[..3].iter().enumerate() {
        places += &format!("{} {} ", i + 1, objects.len());
        objects.extend(object);
        objects.push(b' ');
    }
    let entries = format!("/Type /ObjStm /N 3 /First {}", places.len());
    let container = stream(&entries, &[places.as_bytes(), &objects].concat());
    let mut out = b"%PDF-1.5\n4 0 obj\n".to_vec();
    out.extend(&file.objects[3]);
    let second = out.len() + 8;
    out.extend(b"\nendobj\n5 0 obj\n");
    out.extend(container);
    let table = out.len() + 8;
    out.extend(b"\nendobj\n6 0 obj\n");
    let mut rows = vec![0, 0, 0, 0, 2, 0, 5, 0, 2, 0, 5, 1, 2, 0, 5, 2];
    for place in [9, second, table] {
        rows.extend([1, (place >> 8) as u8, place as u8, 0]);
    }
    out.extend(stream("/Type /XRef /Size 7 /W [1 2 1] /Root 1 0 R", &rows));
    out.extend(format!("\nendobj\nstartxref\n{table}\n%%EOF\n").bytes());
    (out, table)
}

#[test]
fn streams_with_objects() {
    let (file, table) = compressed_file();
    check(&file, "Calypso", false);
    // Without the table, the objects have to be found in the stream.
    check(&replace(&file, &table.to_string(), "7"), "Calypso", true);
}

#[test]
fn repairs() {
    let whole = text_file("Calypso");
    let file = whole.build();
    // Only the objects are left.
    check(&whole.body().0, "Calypso", true);
    // Wrong places in the table.
    check(&replace(&file, " 00000 n \ntrailer", "9 00000 n \ntrailer"), "Calypso", true);
    // The end is missing.
    check(&replace(&file, "%%EOF", ""), "Calypso", true);
    // No reference to the catalog.
    check(&replace(&file, "/Root 1 0 R", ""), "Calypso", true);
    // Wrong lengths of streams, and none.
    for length in ["/Length 7", "/Length 7000", "/Length 9 0 R", "/Length -1", ""] {
        let mut file = whole.clone();
        file.objects[3] = replace(&file.objects[3], "/Length 36", length);
        check(&file.build(), "Calypso", false);
    }
    // No tree.
    let mut file = whole.clone();
    file.objects[1] = b"<< >>".to_vec();
    check(&file.build(), "Calypso", true);
}

#[test]
fn errors() {
    let error = |file: &[u8]| Pdf::open(file).unwrap_err();
    assert_eq!(error(b""), Error::NotPdf);
    assert_eq!(error(b"\x89PNG\r\n\x1a\n and more"), Error::NotPdf);
    assert_eq!(error(b"%PDF-1.7\nnothing else\n%%EOF\n"), Error::Invalid("no objects"));
    let file = File::new(&["<< /Type /Catalog >>"]).build();
    assert_eq!(error(&file), Error::Invalid("no pages"));
}

#[test]
fn tree_of_pages() {
    let file = File::new(&[
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Kids [3 0 R 4 0 R 7 0 R] /MediaBox [0 0 300 400] /Rotate 90 >>",
        "<< /Type /Page /CropBox [10 20 1000 120] /UserUnit 2 >>",
        // It contains itself.
        "<< /Type /Pages /Kids [5 0 R 4 0 R 6 0 R 2 0 R] /MediaBox [50 40 0 0] /Rotate -90 >>",
        "<< /Type /Page /Rotate 0 >>",
        "<< /Type /Page >>",
        "<< /Type /Page /MediaBox [0 0 0 0] /Rotate 180 >>",
    ]);
    let file = file.build();
    let pdf = Pdf::open(&file).unwrap();
    let pages: Vec<_> = pdf.pages().map(|page| (page.size(), page.rotation())).collect();
    let expected =
        [((200.0, 580.0), 90), ((50.0, 40.0), 0), ((40.0, 50.0), 270), ((612.0, 792.0), 180)];
    assert_eq!(pages, expected);
    let page = pdf.page(0).unwrap();
    assert_eq!(page.bounds(), Rect { x0: 10.0, y0: 20.0, x1: 300.0, y1: 120.0 });
    // The lower left corner comes to the upper left, and distances double.
    assert_eq!(page.to_shown().apply(10.0, 20.0), (0.0, 0.0));
    assert_eq!(page.to_shown().apply(300.0, 120.0), (200.0, 580.0));
    assert!(pdf.page(4).is_none());
}

#[test]
fn outline() {
    let file = File::new(&[
        "<< /Type /Catalog /Pages 2 0 R /Outlines 5 0 R /ViewerPreferences << /Direction /R2L >>
            /Names << /Dests << /Kids [<< /Names [(two) << /D [4 0 R /Fit] >>] >>] >> >> >>",
        "<< /Type /Pages /Kids [3 0 R 4 0 R] >>",
        "<< /Type /Page >>",
        "<< /Type /Page >>",
        "<< /First 6 0 R >>",
        "<< /Title (Starfall) /Dest [3 0 R /Fit] /Next 7 0 R /First 8 0 R >>",
        // It leads back to the first one.
        "<< /Title (Moonforge) /Dest (two) /Next 6 0 R >>",
        "<< /Title (Calypso) /A << /S /GoTo /D [4 0 R /XYZ 0 0 0] >> /Next 9 0 R >>",
        "<< /Title (Elsewhere) /A << /S /URI /URI (https://example.com) >> >>",
    ]);
    let file = file.build();
    let pdf = Pdf::open(&file).unwrap();
    let outline = pdf.outline();
    let entries = outline.iter().chain(&outline[0].children);
    let entries: Vec<_> = entries.map(|entry| (&entry.title[..], entry.page)).collect();
    let expected =
        [("Starfall", Some(0)), ("Moonforge", Some(1)), ("Calypso", Some(1)), ("Elsewhere", None)];
    assert_eq!(entries, expected);
    assert_eq!(pdf.reading_direction(), ReadingDirection::RightToLeft);
}

#[test]
fn encrypted_files() {
    for name in ["rc4-40", "rc4-128", "aes-128", "aes-256-r5", "aes-256"] {
        let read = |kind| std::fs::read(format!("tests/data/{name}-{kind}.pdf")).unwrap();
        let check = |file: &[u8], password| {
            let pdf = Pdf::open_with_password(file, password).unwrap();
            assert!(pdf.is_encrypted() && !pdf.is_damaged(), "{name}");
            assert_eq!(pdf.info().title.as_deref(), Some("Whiplash"), "{name}");
            assert_eq!(pdf.page(0).unwrap().text().unwrap(), "Moonforge", "{name}");
        };
        check(&read("open"), "");
        let file = read("user");
        assert_eq!(Pdf::open(&file).unwrap_err(), Error::WrongPassword, "{name}");
        check(&file, "calypso");
        check(&file, "owner");
    }
}

/// Several threads can read a file.
#[test]
fn threads() {
    fn check<T: Send + Sync>() {}
    check::<Pdf>();
}

#[test]
fn size_limit() {
    // 100 kB of zeros, as run lengths.
    let data = [129, 0].repeat(800);
    let contents = stream("/Filter /RunLengthDecode", &data);
    let mut file = File::page("", "", &[]);
    file.objects[3] = contents;
    let file = file.build();
    let mut pdf = Pdf::open(&file).unwrap();
    assert_eq!(pdf.page(0).unwrap().content_data().unwrap().len(), 128 * 800 + 1);
    pdf.set_max_bytes(100_000);
    assert_eq!(pdf.page(0).unwrap().content_data(), Err(Error::TooLarge));
}
