//! Lists the pages of a PDF file and what is on them: `pages FILE [text]`.

use std::{env, error, fs};

use pdf_tracer::{Item, OutlineEntry, Pdf};

fn main() -> Result<(), Box<dyn error::Error>> {
    let mut args = env::args().skip(1);
    let path = args.next().ok_or("usage: pages FILE [text]")?;
    let shows_text = args.next().is_some();
    let file = fs::read(path)?;
    let pdf = Pdf::open(&file)?;
    if shows_text {
        for page in pdf.pages() {
            println!("{}\n", page.text()?);
        }
        return Ok(());
    }

    println!("PDF {}, {} pages", pdf.version(), pdf.page_count());
    if pdf.is_damaged() {
        println!("damaged");
    }
    println!("{:#?}", pdf.info());
    list(&pdf.outline(), 0);
    for page in pdf.pages() {
        let (width, height) = page.size();
        println!("page {}: {width:.0} x {height:.0} points", page.index() + 1);
        let contents = page.contents()?;
        let (mut texts, mut shapes) = (0, 0);
        for item in &contents.items {
            match item {
                Item::Image(placed) => {
                    let (image, bounds) = (&placed.image, placed.clip);
                    let encoding = image.data().map(|data| data.encoding);
                    println!(
                        "    image {:?}: {} x {}, {:?} in {bounds:?}",
                        image.number(),
                        image.width(),
                        image.height(),
                        encoding.map(|encoding| encoding.map(|e| format!("{e:.12?}")))
                    );
                }
                Item::Text(_) => texts += 1,
                Item::Shape(_) => shapes += 1,
                _ => {}
            }
        }
        println!("    {texts} pieces of text, {shapes} shapes");
        if let Some(scan) = page.scan()? {
            println!("    scan, turned by {} degrees", scan.rotation);
        }
    }
    Ok(())
}

fn list(entries: &[OutlineEntry], depth: usize) {
    for entry in entries {
        let page = entry.page.map_or("-".into(), |page| (page + 1).to_string());
        println!("{:1$}{2} ({page})", "", 4 * depth, entry.title);
        list(&entry.children, depth + 1);
    }
}
