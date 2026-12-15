use std::path::PathBuf;

use ninocut_text::{FontBook, TextRenderer, TextStyle};

fn bundled_font() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("assets")
        .join("fonts")
        .join("NotoSans-Regular.ttf")
}

#[test]
fn the_bundled_ofl_font_loads_and_rasterizes_text() {
    let path = bundled_font();
    assert!(path.is_file(), "missing bundled font at {}", path.display());
    let mut book = FontBook::empty();
    let report = book.load_dir(path.parent().unwrap()).expect("load bundled fonts");
    assert!(report.files > 0);
    assert!(report.faces > 0);
    let mut renderer = TextRenderer::new(book);
    let style = TextStyle::default();
    let rendered = renderer
        .render("NinoCut", &style, 240, 64)
        .expect("rasterize bundled text");
    assert_eq!(rendered.frame.width(), 240);
    assert_eq!(rendered.frame.height(), 64);
    assert!(
        rendered
            .frame
            .pixels()
            .chunks_exact(4)
            .any(|pixel| pixel[3] > 0),
        "bundled font produced no visible glyphs"
    );
}