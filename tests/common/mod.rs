//! Writes PDF files piece by piece, also ones that break the rules.
#![allow(dead_code)] // Not every test uses everything.

/// Objects with the numbers 1, 2 and so on. The first one is the catalog.
#[derive(Clone, Default)]
pub struct File {
    pub objects: Vec<Vec<u8>>,
    /// Added to the trailer.
    pub trailer: String,
}

impl File {
    pub fn new(objects: &[&str]) -> File {
        let objects = objects.iter().map(|object| object.as_bytes().to_vec()).collect();
        File { objects, trailer: String::new() }
    }

    /// One page of 200 x 100 points. Object 4 is the contents, and 5 the first of `others`.
    pub fn page(entries: &str, contents: &str, others: &[Vec<u8>]) -> File {
        let mut file = File::new(&[
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 200 100] >>",
            &format!("<< /Type /Page /Parent 2 0 R /Contents 4 0 R {entries} >>"),
        ]);
        file.objects.push(stream("", contents.as_bytes()));
        file.objects.extend_from_slice(others);
        file
    }

    /// Writes the objects without a table. Also returns where they start.
    pub fn body(&self) -> (Vec<u8>, Vec<usize>) {
        let mut out = b"%PDF-1.7\n".to_vec();
        let mut places = Vec::new();
        for (i, object) in self.objects.iter().enumerate() {
            places.push(out.len());
            out.extend(format!("{} 0 obj\n", i + 1).bytes());
            out.extend(object);
            out.extend(b"\nendobj\n");
        }
        (out, places)
    }

    pub fn build(&self) -> Vec<u8> {
        let (mut out, places) = self.body();
        let start = out.len();
        out.extend(format!("xref\n0 {}\n0000000000 65535 f \n", places.len() + 1).bytes());
        for place in &places {
            out.extend(format!("{place:010} 00000 n \n").bytes());
        }
        let (size, more) = (places.len() + 1, &self.trailer);
        out.extend(format!("trailer\n<< /Size {size} /Root 1 0 R {more} >>\n").bytes());
        out.extend(format!("startxref\n{start}\n%%EOF\n").bytes());
        out
    }
}

/// A stream. `entries` go into its dictionary.
pub fn stream(entries: &str, data: &[u8]) -> Vec<u8> {
    let mut out = format!("<< {entries} /Length {} >>\nstream\n", data.len()).into_bytes();
    out.extend(data);
    out.extend(b"\nendstream");
    out
}

pub fn image(entries: &str, data: &[u8]) -> Vec<u8> {
    stream(&format!("/Type /XObject /Subtype /Image {entries}"), data)
}
