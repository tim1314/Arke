// Copyright (C) 2026 Koimsurai
// SPDX-License-Identifier: AGPL-3.0-only
// Additional terms under section 7 of the license: see NOTICE.

//! Times reading Office documents and counts what a preview would show (a development tool:
//! `cargo run -p arke-formats --example docx_time -- some.docx`).
#![expect(
    clippy::print_stdout,
    clippy::print_stderr,
    reason = "a command-line tool reports on its output"
)]

fn main() {
    for path in std::env::args().skip(1) {
        let Ok(file) = std::fs::File::open(&path) else {
            eprintln!("{path}: can't open");
            continue;
        };
        let start = std::time::Instant::now();
        match arke_formats::office::read_document(file) {
            Ok(doc) => {
                let pictures = doc
                    .blocks
                    .iter()
                    .filter(|b| matches!(b, arke_formats::office::Block::Image { .. }))
                    .count();
                let missing = doc
                    .blocks
                    .iter()
                    .filter(|b| matches!(b, arke_formats::office::Block::Image { image: None, .. }))
                    .count();
                println!(
                    "{path}: {:?} blocks={} pictures={pictures} missing={missing} images={} \
                     bytes={} truncated={}",
                    start.elapsed(),
                    doc.blocks.len(),
                    doc.images.len(),
                    doc.images.iter().map(Vec::len).sum::<usize>(),
                    doc.truncated
                );
            }
            Err(e) => println!("{path}: {e} after {:?}", start.elapsed()),
        }
    }
}
