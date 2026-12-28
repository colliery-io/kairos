//! KAIROS-T-0904: the synthetic documents that the editor of the web app and
//! this renderer both read. `documents/<name>.html` is what the renderer
//! gives for `documents/<name>.md`. The browser test of the editor
//! (`crates/kairos-web/editor/test/browser/reader.test.mjs`) compares the
//! same HTML with what the editor shows, and lists each difference.
//!
//! After a change in the renderer, write the HTML again:
//! `KAIROS_WRITE_DOCUMENTS=1 cargo test -p kairos-markdown --test documents`.

use std::fs;
use std::path::PathBuf;

#[test]
fn the_html_of_each_document_is_what_the_renderer_gives() {
    let folder = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/documents"));
    let write = std::env::var_os("KAIROS_WRITE_DOCUMENTS").is_some();
    let mut count = 0;
    for entry in fs::read_dir(&folder).expect("the documents") {
        let path = entry.expect("a file").path();
        if path.extension().is_none_or(|extension| extension != "md") {
            continue;
        }
        count += 1;
        let html = kairos_markdown::to_html(&fs::read_to_string(&path).expect("markdown"));
        let stored = path.with_extension("html");
        if write {
            fs::write(&stored, html).expect("write the html");
            continue;
        }
        let expected = fs::read_to_string(&stored).unwrap_or_default();
        assert_eq!(html, expected, "{}", path.display());
    }
    assert!(count > 20, "the folder has the documents");
}
