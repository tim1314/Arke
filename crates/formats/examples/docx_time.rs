//! Times reading Office documents (temporary benchmark).
fn main() {
    for path in std::env::args().skip(1) {
        let Ok(file) = std::fs::File::open(&path) else {
            eprintln!("{path}: can't open");
            continue;
        };
        let start = std::time::Instant::now();
        match arke_formats::office::read_document(file) {
            Ok(doc) => println!(
                "{path}: {:?} blocks={} truncated={}",
                start.elapsed(),
                doc.blocks.len(),
                doc.truncated
            ),
            Err(e) => println!("{path}: {e} after {:?}", start.elapsed()),
        }
    }
}
