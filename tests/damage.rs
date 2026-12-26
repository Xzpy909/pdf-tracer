//! Damaged files must give an error or some contents, but never a panic, and they must not take
//! forever. Overflows panic in tests. For more files than usual:
//!
//! ```sh
//! PDF_ROUNDS=1000000 cargo test --release --test damage -- --nocapture
//! ```
//!
//! `PDF_FILES` can name a directory with more files to damage. The seed of a file that causes a
//! panic is printed, and `PDF_SEED` starts with it.

mod common;

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};
use std::{env, fs, panic, thread};

use common::{image, stream, File};
use pdf_tracer::{Item, Pdf};

struct Random(u64);

impl Random {
    fn new(seed: u64) -> Random {
        Random(seed.wrapping_add(1).wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1)
    }

    fn below(&mut self, end: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0.wrapping_mul(0x2545_f491_4f6c_dd1d) >> 32) as usize % end.max(1)
    }
}

/// A file with a bit of everything.
fn everything() -> Vec<u8> {
    let table = b"1 begincodespacerange <00> <ff> endcodespacerange 1 beginbfchar <41> <0042>
        endbfchar 2 beginbfrange <42> <50> <3042> <51> <52> [<0041> <00420043>] endbfrange";
    let samples: Vec<u8> = (0..64u8).map(|i| i.wrapping_mul(37)).collect();
    let names = ["fax.group3", "fax.group3-2d", "fax.group4"];
    let fax = names.map(|name| fs::read(format!("tests/data/{name}")).unwrap());
    let fax = |i: usize, k: i32| {
        let entries = format!(
            "/Width 100 /Height 40 /ImageMask true /Filter /CCITTFaxDecode
            /DecodeParms << /K {k} /Columns 100 /Rows 40 >>"
        );
        image(&entries, &fax[i])
    };
    let resources = "/Resources << /Font << /F 5 0 R /G 6 0 R >> /XObject << /A 9 0 R /B 10 0 R
        /C 11 0 R /D 12 0 R /E 13 0 R /H 14 0 R /I 15 0 R /J 16 0 R >> >> /Rotate 90";
    let contents = "q 1 0 0 rg 10 10 50 50 re W f BT /F 9 Tf 9 9 Td [(ABQ) -500 (x)] TJ ET
        BT /G 9 Tf 1 0 0 1 9 20 Tm <0001000200030041> Tj T* (abc) ' ET /A Do Q /B Do /C Do /D Do
        /E Do /H Do /I Do /J Do q 200 0 0 100 0 0 cm BI /W 4 /H 4 /BPC 2 /CS /G ID abcd EI Q
        /Span << /ActualText (a) >> BDC EMC";
    let mut file = File::page(
        resources,
        contents,
        &[
            b"<< /Type /Font /Subtype /Type1 /BaseFont /F /ToUnicode 7 0 R /FirstChar 65
                /Widths [500 600] /Encoding << /Differences [65 /A /eacute /uni3042] >> >>"
                .to_vec(),
            b"<< /Type /Font /Subtype /Type0 /BaseFont /G /Encoding 7 0 R /DescendantFonts
                [<< /DW 500 /W [1 [2 3] 4 90 500] >>] >>"
                .to_vec(),
            stream("/WMode 0", table),
            stream(
                "/FunctionType 0 /Domain [0 1 0 1] /Range [0 1 0 1 0 1] /Size [2 3]
                /BitsPerSample 4",
                &samples,
            ),
            stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 90 90] /Matrix [1 0 0 1 2 2]
                /Resources << /XObject << /B 10 0 R /A 9 0 R >> >>",
                b"/B Do /A Do 0 0 9 9 re S",
            ),
            image(
                "/Width 4 /Height 5 /BitsPerComponent 8 /ColorSpace /DeviceRGB /SMask 13 0 R
                /Filter /FlateDecode /DecodeParms << /Predictor 15 /Colors 3 /Columns 4 >>",
                b"\x01\x04\x00\xfb\xffabcd",
            ),
            image(
                "/Width 5 /Height 5 /BitsPerComponent 8
                /ColorSpace [/DeviceN [/X /Y] /DeviceRGB 8 0 R]",
                &samples,
            ),
            image(
                "/Width 9 /Height 5 /BitsPerComponent 4 /Filter [/LZWDecode]
                /ColorSpace [/Indexed [/Lab << /Range [-9 9 -9 9] >>] 3 (abcdefghijkl)]",
                b"\x80\x0b\x60\x50\x22\x0c\x0c\x85\x01",
            ),
            fax(0, 0),
            fax(1, 1),
            fax(2, -1),
            image(
                "/Width 3 /Height 2 /BitsPerComponent 16 /ColorSpace /DeviceCMYK
                /Filter [/ASCII85Decode /RunLengthDecode]",
                b"87cURD]i,\"Ebo80~>",
            ),
        ],
    );
    file.trailer = "/Info << /Title (Calypso) >>".into();
    file.objects[0] = b"<< /Type /Catalog /Pages 2 0 R /Outlines << /First 17 0 R >> >>".to_vec();
    file.objects.push(b"<< /Title (One) /Dest [3 0 R /Fit] /Next 17 0 R >>".to_vec());
    file.build()
}

fn samples() -> Vec<Vec<u8>> {
    let mut paths: Vec<_> = ["rc4-40", "rc4-128", "aes-128", "aes-256-r5", "aes-256"]
        .map(|name| format!("tests/data/{name}-open.pdf").into())
        .into();
    if let Ok(directory) = env::var("PDF_FILES") {
        let entries = fs::read_dir(directory).unwrap().map(|entry| entry.unwrap());
        // Larger ones take too long.
        let entries = entries.filter(|entry| entry.metadata().unwrap().len() < 50_000);
        paths.extend(entries.map(|entry| entry.path()));
        paths.sort();
    }
    let files = paths.iter().map(|path: &std::path::PathBuf| fs::read(path).unwrap());
    // The first ones are the most interesting.
    let mut samples = vec![everything(); 5];
    samples.extend(files.filter(|file| !file.is_empty()));
    samples
}

fn damage(random: &mut Random, data: &mut Vec<u8>) {
    let at = random.below(data.len());
    let count = random.below(40).min(data.len() - at);
    match random.below(12) {
        0 => data.truncate(at),
        1 => drop(data.drain(at..at + count)),
        2 => {
            let from = random.below(data.len() - count);
            let part = data[from..from + count].to_vec();
            data.splice(at..at, part);
        }
        3 => data[at] = 255,
        4 => data[at..at + count].fill(0),
        // Numbers are where most of the trouble comes from.
        5..9 => {
            let is_digit = |byte: &u8| byte.is_ascii_digit();
            if let Some(found) = data[at..].iter().position(is_digit) {
                const NUMBERS: [&str; 8] =
                    ["0", "-1", "1", "65536", "4294967295", "9223372036854775807", "1e9", "0.5"];
                let end =
                    at + found + data[at + found..].iter().take_while(|b| is_digit(b)).count();
                let number = if random.below(2) == 0 {
                    NUMBERS[random.below(NUMBERS.len())].to_owned()
                } else {
                    random.below(20).to_string()
                };
                data.splice(at + found..end, number.bytes());
            }
        }
        9 => data[at] = random.below(256) as u8,
        _ => data[at] ^= 1 << random.below(8),
    }
    if data.is_empty() {
        data.push(0);
    }
}

fn read(data: &[u8]) {
    let Ok(mut pdf) = Pdf::open(data) else { return };
    // Large images take long to fill, damaged or not.
    pdf.set_max_bytes(1 << 20);
    pdf.outline();
    pdf.info();
    pdf.xmp();
    for page in pdf.pages().take(20) {
        let _ = (page.size(), page.to_shown(), page.text(), page.scan());
        let Ok(contents) = page.contents() else { continue };
        for item in contents.items.iter().take(100) {
            let Item::Image(placed) = item else { continue };
            let image = &placed.image;
            let _ = (image.icc_profile(), image.plain_jpeg(), image.pixels_from(data));
            for image in [Some(image.clone()), image.soft_mask(), image.stencil()] {
                let Some(pixels) = image.and_then(|image| image.pixels().ok()) else { continue };
                let count = pixels.width as usize * pixels.height as usize;
                assert_eq!(pixels.data.len(), count * pixels.channels);
            }
        }
    }
}

fn round(seed: u64, samples: &[Vec<u8>]) -> Duration {
    let mut random = Random::new(seed);
    let mut data = samples[random.below(samples.len())].clone();
    for _ in 0..1 + random.below(6) {
        damage(&mut random, &mut data);
    }
    let start = Instant::now();
    if let Err(error) = panic::catch_unwind(|| read(&data)) {
        eprintln!("seed {seed}");
        panic::resume_unwind(error);
    }
    start.elapsed()
}

#[test]
fn whole_files() {
    for file in samples() {
        read(&file);
    }
    let file = everything();
    let pdf = Pdf::open(&file).unwrap();
    let page = pdf.page(0).unwrap();
    assert_eq!(page.images().unwrap().len(), 8);
    assert!(!pdf.is_damaged());
}

#[test]
fn files_that_end_early() {
    let file = everything();
    for length in 0..file.len() {
        read(&file[..length]);
    }
}

#[test]
fn damaged_files() {
    let setting = |name| env::var(name).ok().map(|value| value.parse().unwrap());
    let rounds: u64 = setting("PDF_ROUNDS").unwrap_or(5_000);
    let first: u64 = setting("PDF_SEED").unwrap_or(0);
    let samples = samples();
    let next = AtomicU64::new(first);
    let slowest = thread::scope(|scope| {
        let work = || {
            let mut slowest = (Duration::ZERO, 0);
            loop {
                let seed = next.fetch_add(1, Ordering::Relaxed);
                if seed >= first + rounds {
                    return slowest;
                }
                slowest = slowest.max((round(seed, &samples), seed));
            }
        };
        let count = thread::available_parallelism().map_or(1, |count| count.get());
        let threads: Vec<_> = (0..count).map(|_| scope.spawn(work)).collect();
        let results = threads.into_iter().map(|thread| thread.join().unwrap());
        results.max().unwrap()
    });
    println!("slowest: {:?} (seed {})", slowest.0, slowest.1);
    assert!(slowest.0 < Duration::from_secs(10), "too slow");
}
