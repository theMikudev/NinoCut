//! Integration tests for shaping, measurement, and rasterization.
//!
//! Font-dependent tests use the system fonts available on the machine and skip
//! with a clear message when none are installed. No font file is redistributed
//! with the repository; bundled fonts are the installer's responsibility.

use std::path::{Path, PathBuf};

use ninocut_core::{Color, ErrorCode};
use ninocut_text::{
    FontBook, FontStyle, FontWeight, GenericFamily, TextAlign, TextError, TextRenderer, TextStyle,
    TextWarning,
};

fn system_renderer() -> Option<TextRenderer> {
    let renderer = TextRenderer::with_system_fonts();
    if !renderer.fonts().has_fonts() {
        eprintln!(
            "skipping font-dependent test: no system fonts are installed \
             (install Segoe UI or another system font)"
        );
        return None;
    }
    Some(renderer)
}

fn base_style(size: f32) -> TextStyle {
    TextStyle {
        size,
        family: "sans-serif".to_string(),
        line_height: 1.2,
        ..TextStyle::default()
    }
}

#[test]
fn shapes_and_measures_unicode_text() {
    let Some(mut renderer) = system_renderer() else {
        return;
    };
    let mut style = base_style(32.0);
    style.line_height = 1.25;
    let text = "Hello, NinoCut! Grüße, naïve ünïcode.";

    let layout = renderer.measure(text, &style).unwrap();
    assert_eq!(layout.line_count(), 1, "warnings: {:?}", layout.warnings);
    assert!(layout.width > 0.0, "width must be positive");
    assert!(
        (layout.height - 32.0 * 1.25).abs() < 0.01,
        "height was {}",
        layout.height
    );
    assert!(!layout.truncated);
    assert!(layout.warnings.is_empty(), "{:?}", layout.warnings);

    let line = &layout.lines[0];
    assert_eq!(line.paragraph, 0);
    assert_eq!(line.text_start, 0);
    assert!(line.text_end <= text.len(), "text_end {}", line.text_end);
    assert!(line.text_end > 0);
    assert!(line.width > 0.0);
    assert!(line.glyphs > 0);
    assert!(
        line.baseline > 0.0 && line.baseline < layout.height + 0.01,
        "baseline {} outside {}",
        line.baseline,
        layout.height
    );
    assert!(line.width <= layout.width + 0.01);

    let bounds = layout.bounds();
    assert_eq!(bounds.width, layout.width);
    assert_eq!(bounds.height, layout.height);
}

#[test]
fn wraps_at_max_width_and_produces_identical_layouts() {
    let Some(mut renderer) = system_renderer() else {
        return;
    };
    let mut style = base_style(18.0);
    style.max_width = Some(140.0);
    style.line_height = 1.2;
    let text =
        "The quick brown fox jumps over the lazy dog while NinoCut renders deterministic text.";

    let first = renderer.layout(text, &style).unwrap();
    let second = renderer.layout(text, &style).unwrap();
    assert_eq!(first, second, "two layouts of the same input must match");
    assert!(
        first.line_count() >= 3,
        "expected wrapping, got {} lines",
        first.line_count()
    );
    assert!(!first.truncated);
    assert!(first.warnings.is_empty(), "{:?}", first.warnings);

    for line in &first.lines {
        assert!(
            line.width <= 140.0 + 1.0,
            "line {} is {} px wide, over the 140 px box",
            line.paragraph,
            line.width
        );
        assert!(line.width > 0.0);
        assert!(line.baseline > line.y);
    }

    let expected_height = first.line_count() as f32 * style.line_height_px();
    assert!(
        (first.height - expected_height).abs() < 0.1,
        "height {} did not match {} lines at {} px",
        first.height,
        first.line_count(),
        style.line_height_px()
    );
}

#[test]
fn trailing_newline_keeps_a_final_empty_line_box() {
    let Some(mut renderer) = system_renderer() else {
        return;
    };
    let style = base_style(20.0);
    let layout = renderer.layout("A\n", &style).unwrap();
    assert_eq!(layout.line_count(), 2, "{:?}", layout.warnings);
    assert_eq!(layout.lines[1].paragraph, 1);
    assert_eq!(layout.lines[1].glyphs, 0);
    assert_eq!(layout.lines[1].width, 0.0);
    assert!(
        (layout.height - 2.0 * style.line_height_px()).abs() < 0.01,
        "height {} should cover the trailing empty line",
        layout.height
    );
}

#[test]
fn aligns_left_center_right_and_justifies_wrapped_text() {
    let Some(mut renderer) = system_renderer() else {
        return;
    };
    let text = "Hi\nHello\nA much longer line";
    let make_style = |align| TextStyle {
        max_width: Some(300.0),
        align,
        ..base_style(20.0)
    };

    let left = renderer.layout(text, &make_style(TextAlign::Left)).unwrap();
    let center = renderer.layout(text, &make_style(TextAlign::Center)).unwrap();
    let right = renderer.layout(text, &make_style(TextAlign::Right)).unwrap();
    assert_eq!(left.line_count(), 3);
    assert_eq!(center.line_count(), 3);
    assert_eq!(right.line_count(), 3);

    let paragraphs = ["Hi", "Hello", "A much longer line"];
    for (index, paragraph) in paragraphs.iter().enumerate() {
        let line = &left.lines[index];
        assert_eq!(line.paragraph, index);
        assert_eq!(line.text_start, 0);
        assert_eq!(line.text_end, paragraph.len());
    }

    for index in 0..left.line_count() {
        let left_line = &left.lines[index];
        let center_line = &center.lines[index];
        let right_line = &right.lines[index];

        assert!(
            left_line.x.abs() < 0.5,
            "left line {} starts at {}",
            index,
            left_line.x
        );
        assert!(
            (center_line.x + center_line.width * 0.5 - 150.0).abs() < 0.75,
            "center line {} has box {:?}",
            index,
            center_line
        );
        assert!(
            (right_line.x + right_line.width - 300.0).abs() < 0.75,
            "right line {} has box {:?}",
            index,
            right_line
        );
    }

    let mut justified_style = base_style(18.0);
    justified_style.max_width = Some(160.0);
    justified_style.align = TextAlign::Justify;
    let justified_text =
        "The quick brown fox jumps over the lazy dog and keeps running through the forest.";
    let justified = renderer.layout(justified_text, &justified_style).unwrap();
    assert!(
        justified.line_count() >= 3,
        "expected wrapped lines, got {}",
        justified.line_count()
    );
    let first = &justified.lines[0];
    assert!(
        (first.width - 160.0).abs() < 1.0,
        "justified first line was {} px",
        first.width
    );
    let last = justified.lines.last().expect("at least one line");
    assert!(
        last.width < 159.0,
        "last line must not be justified, was {} px",
        last.width
    );
}

#[test]
fn render_fitted_uses_the_alignment_box() {
    let Some(mut renderer) = system_renderer() else {
        return;
    };
    let mut style = base_style(24.0);
    style.max_width = Some(200.0);
    style.align = TextAlign::Right;

    let rendered = renderer.render_fitted("Hi", &style).unwrap();
    assert_eq!(rendered.frame.width(), 200);
    assert!(rendered.frame.height() > 0);

    let mut visible = 0usize;
    for (index, pixel) in rendered.frame.pixels().chunks_exact(4).enumerate() {
        if pixel[3] > 0 {
            visible += 1;
            let x = index % rendered.frame.width() as usize;
            assert!(
                x > 80,
                "right-aligned glyph pixel landed at x={x} in a 200 px box"
            );
        }
    }
    assert!(visible > 0, "right-aligned text must be visible");
}

#[test]
fn renders_straight_alpha_glyphs_in_the_requested_color() {
    let Some(mut renderer) = system_renderer() else {
        return;
    };
    let mut style = base_style(56.0);
    style.color = Color::from_srgba8(255, 40, 10, 255);
    style.letter_spacing = 0.35;

    let first = renderer.render("Ag", &style, 96, 96).unwrap();
    let second = renderer.render("Ag", &style, 96, 96).unwrap();
    assert_eq!(
        first.frame.content_hash(),
        second.frame.content_hash(),
        "repeated renders must be byte-identical"
    );
    assert_eq!(first.layout, second.layout);
    assert!(first.warnings().is_empty(), "{:?}", first.warnings());
    assert_eq!(first.frame.width(), 96);
    assert_eq!(first.frame.height(), 96);

    let mut visible = 0usize;
    let mut opaque = 0usize;
    for pixel in first.frame.pixels().chunks_exact(4) {
        if pixel[3] == 0 {
            assert_eq!(&pixel[..3], &[0, 0, 0], "background must be transparent black");
        } else {
            visible += 1;
            if pixel[3] == 255 {
                opaque += 1;
            }
            assert_eq!(
                &pixel[..3],
                &[255, 40, 10],
                "straight alpha must keep the unassociated text color"
            );
        }
    }
    assert!(visible > 0, "text produced no visible pixels");
    assert!(opaque > 0, "text had no fully covered pixels");
}

#[test]
fn multiplies_coverage_by_the_style_alpha() {
    let Some(mut renderer) = system_renderer() else {
        return;
    };
    let mut style = base_style(48.0);
    style.color = Color::from_srgba8(255, 255, 255, 128);

    let rendered = renderer.render("A", &style, 64, 64).unwrap();
    let max_alpha = rendered
        .frame
        .pixels()
        .chunks_exact(4)
        .map(|pixel| pixel[3])
        .max()
        .unwrap_or(0);
    assert!(max_alpha > 0, "text must be visible");
    assert!(
        max_alpha <= 128,
        "style alpha 128 was exceeded: {max_alpha}"
    );
}

#[test]
fn empty_text_measures_zero_and_renders_transparent() {
    let Some(mut renderer) = system_renderer() else {
        return;
    };
    let style = base_style(24.0);

    let layout = renderer.layout("", &style).unwrap();
    assert!(layout.is_empty());
    assert_eq!(layout.width, 0.0);
    assert_eq!(layout.height, 0.0);
    assert!(layout.lines.is_empty());
    assert!(layout.warnings.is_empty());

    let rendered = renderer.render("", &style, 32, 32).unwrap();
    assert!(rendered.frame.pixels().iter().all(|byte| *byte == 0));

    let fitted = renderer.render_fitted("", &style).unwrap();
    assert_eq!((fitted.frame.width(), fitted.frame.height()), (1, 1));
    assert!(fitted.frame.pixels().iter().all(|byte| *byte == 0));
}

#[test]
fn reports_missing_fonts_missing_glyphs_and_truncation() {
    let Some(mut renderer) = system_renderer() else {
        return;
    };

    let family = renderer
        .fonts()
        .families()
        .into_iter()
        .find(|family| family.is_ascii())
        .expect("a system font with an ASCII family name");
    let lowered = family.to_ascii_lowercase();
    let layout = renderer
        .layout("Case-insensitive family", &TextStyle::new(lowered, 20.0))
        .unwrap();
    assert!(
        !layout
            .warnings
            .iter()
            .any(|warning| matches!(warning, TextWarning::MissingFont { .. })),
        "a case-insensitive family must resolve, got {:?}",
        layout.warnings
    );

    let mut missing_font_style = base_style(24.0);
    missing_font_style.family = "NinoCut Missing Family 12345".to_string();
    let layout = renderer.layout("Hello", &missing_font_style).unwrap();
    assert!(
        layout.warnings.iter().any(|warning| matches!(
            warning,
            TextWarning::MissingFont { family, fallback: Some(_) }
                if family == "NinoCut Missing Family 12345"
        )),
        "expected a missing-font warning, got {:?}",
        layout.warnings
    );
    assert!(layout.width > 0.0, "fallback fonts should still measure");

    let unassigned = "A\u{0378}B";
    let layout = renderer.layout(unassigned, &base_style(24.0)).unwrap();
    assert!(
        layout.warnings.iter().any(|warning| matches!(
            warning,
            TextWarning::MissingGlyph { character, codepoint, .. }
                if *codepoint == 0x0378 && character == "\u{0378}"
        )),
        "expected a missing-glyph warning, got {:?}",
        layout.warnings
    );

    let mut truncated_style = base_style(20.0);
    truncated_style.max_lines = Some(2);
    let layout = renderer
        .layout("one\ntwo\nthree\nfour", &truncated_style)
        .unwrap();
    assert_eq!(layout.line_count(), 2);
    assert!(layout.truncated);
    assert!(
        layout
            .warnings
            .contains(&TextWarning::Truncated { hidden_lines: 2 }),
        "{:?}",
        layout.warnings
    );
    assert!(
        (layout.height - 2.0 * truncated_style.line_height_px()).abs() < 0.01,
        "height {} should cover two lines",
        layout.height
    );

    let json = serde_json::to_value(&layout.warnings).unwrap();
    assert_eq!(json[0]["kind"], "truncated");
}

#[test]
fn letter_spacing_changes_advance_width() {
    let Some(mut renderer) = system_renderer() else {
        return;
    };
    let text = "AVATAR";
    let normal = renderer.layout(text, &base_style(24.0)).unwrap();
    let mut spaced_style = base_style(24.0);
    spaced_style.letter_spacing = 2.0;
    let spaced = renderer.layout(text, &spaced_style).unwrap();

    assert_eq!(normal.line_count(), 1);
    assert_eq!(spaced.line_count(), 1);
    assert!(
        spaced.width > normal.width + 5.0,
        "letter spacing should widen the line: {} vs {}",
        spaced.width,
        normal.width
    );
}

#[test]
fn loads_bundled_style_font_bytes_and_files_into_an_empty_book() {
    let Some(path) = system_font_file() else {
        eprintln!("skipping font-loading test: no system .ttf file was found");
        return;
    };
    let bytes = std::fs::read(&path).unwrap();

    let mut bytes_book = FontBook::empty();
    assert_eq!(bytes_book.face_count(), 0);
    assert!(bytes_book.families().is_empty());
    let loaded = bytes_book
        .load_bytes(&path.display().to_string(), bytes)
        .unwrap();
    assert!(loaded.faces >= 1);
    assert!(!loaded.families.is_empty());
    assert_eq!(bytes_book.face_count(), loaded.faces);
    assert!(bytes_book.has_family(&loaded.families[0]));
    assert!(!bytes_book.has_family("NinoCut Missing Family 12345"));

    let mut file_book = FontBook::empty();
    let loaded_from_file = file_book.load_file(&path).unwrap();
    assert_eq!(loaded_from_file.faces, loaded.faces);

    let family = loaded.families[0].clone();
    let mut renderer = TextRenderer::new(FontBook::empty());
    let loaded_late = renderer.fonts_mut().load_file(&path).unwrap();
    assert_eq!(loaded_late.faces, loaded.faces);
    let mut style = TextStyle::new(family, 24.0);
    style.max_width = Some(240.0);
    let layout = renderer.layout("Bundled fonts", &style).unwrap();
    assert_eq!(layout.line_count(), 1, "{:?}", layout.warnings);
    assert!(
        !layout
            .warnings
            .iter()
            .any(|warning| matches!(warning, TextWarning::MissingFont { .. })),
        "loaded family should resolve, got {:?}",
        layout.warnings
    );
    assert!(layout.width > 0.0);

    let mut generic_book = FontBook::empty();
    let generic_loaded = generic_book.load_file(&path).unwrap();
    let generic_family = generic_loaded.families[0].clone();
    assert!(generic_book.set_generic_family(GenericFamily::SansSerif, &generic_family));
    let mut generic_renderer = TextRenderer::new(generic_book);
    let layout = generic_renderer
        .layout("Mapped generic family", &TextStyle::new("sans-serif", 24.0))
        .unwrap();
    assert!(
        !layout
            .warnings
            .iter()
            .any(|warning| matches!(warning, TextWarning::MissingFont { .. })),
        "sans-serif must resolve to the mapped bundled font, got {:?}",
        layout.warnings
    );
    assert!(layout.width > 0.0);
}

#[test]
fn rejects_invalid_font_bytes_and_invalid_styles() {
    let mut book = FontBook::empty();
    let error = book.load_bytes("bogus", vec![0u8; 64]).unwrap_err();
    assert!(matches!(error, TextError::InvalidFont { .. }), "{error:?}");
    assert_eq!(error.code(), ErrorCode::InvalidArgument);

    let cases: Vec<(TextStyle, &'static str)> = vec![
        (
            TextStyle {
                size: 0.0,
                ..TextStyle::default()
            },
            "size",
        ),
        (
            TextStyle {
                weight: FontWeight(0),
                ..TextStyle::default()
            },
            "weight",
        ),
        (
            TextStyle {
                line_height: 0.0,
                ..TextStyle::default()
            },
            "line_height",
        ),
        (
            TextStyle {
                letter_spacing: f32::NAN,
                ..TextStyle::default()
            },
            "letter_spacing",
        ),
        (
            TextStyle {
                color: Color::new(f32::NAN, 0.0, 0.0, 1.0),
                ..TextStyle::default()
            },
            "color",
        ),
        (
            TextStyle {
                max_width: Some(0.0),
                ..TextStyle::default()
            },
            "max_width",
        ),
        (
            TextStyle {
                max_lines: Some(0),
                ..TextStyle::default()
            },
            "max_lines",
        ),
    ];

    for (style, expected_field) in cases {
        match style.validate() {
            Err(TextError::InvalidStyle { field, .. }) => {
                assert_eq!(field, expected_field);
            }
            other => panic!("expected invalid style for {expected_field}, got {other:?}"),
        }
    }

    let mut renderer = TextRenderer::new(FontBook::empty());
    let error = renderer
        .render("text", &TextStyle::default(), 0, 32)
        .unwrap_err();
    assert!(matches!(error, TextError::InvalidCanvas { .. }));
    assert_eq!(error.code(), ErrorCode::InvalidArgument);
}

#[test]
fn text_style_serializes_as_stable_json() {
    let style = TextStyle {
        family: "Segoe UI".to_string(),
        size: 18.0,
        weight: FontWeight::BOLD,
        style: FontStyle::Italic,
        color: Color::from_srgba8(10, 20, 30, 255),
        line_height: 1.4,
        letter_spacing: 1.5,
        align: TextAlign::Center,
        max_width: Some(320.0),
        max_lines: Some(3),
    };

    let json = serde_json::to_value(&style).unwrap();
    assert_eq!(json["family"], "Segoe UI");
    assert_eq!(json["size"], 18.0);
    assert_eq!(json["weight"], 700);
    assert_eq!(json["style"], "italic");
    assert_eq!(json["align"], "center");
    assert!((json["line_height"].as_f64().unwrap() - 1.4).abs() < 1e-6);
    assert!((json["letter_spacing"].as_f64().unwrap() - 1.5).abs() < 1e-6);
    assert_eq!(json["max_width"], 320.0);
    assert_eq!(json["max_lines"], 3);

    let round_trip: TextStyle = serde_json::from_value(json).unwrap();
    assert_eq!(round_trip, style);
}

#[test]
fn empty_font_book_reports_no_families() {
    let book = FontBook::empty();
    assert_eq!(book.face_count(), 0);
    assert!(!book.has_fonts());
    assert!(!book.has_family("Segoe UI"));
    assert!(!book.has_family("sans-serif"));
    assert!(book.families().is_empty());
}

#[test]
fn empty_font_book_layout_reports_missing_font_without_panicking() {
    let mut renderer = TextRenderer::new(FontBook::empty());
    let layout = renderer.layout("Hello", &TextStyle::default()).unwrap();
    assert!(
        layout
            .warnings
            .iter()
            .any(|warning| matches!(warning, TextWarning::MissingFont { .. })),
        "an empty font book must report the missing family, got {:?}",
        layout.warnings
    );
    assert_eq!(layout.line_count(), 0, "{:?}", layout.warnings);
    assert_eq!(layout.width, 0.0);
    let rendered = renderer.render("Hello", &TextStyle::default(), 16, 16).unwrap();
    assert!(rendered.frame.pixels().iter().all(|byte| *byte == 0));
}

#[test]
fn loads_a_font_directory_in_deterministic_order() {
    let Some(path) = system_font_file() else {
        eprintln!("skipping font-directory test: no system .ttf file was found");
        return;
    };
    let directory = std::env::temp_dir().join(format!(
        "ninocut-text-load-dir-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&directory).unwrap();
    let copied = directory.join("bundled-font.ttf");
    std::fs::copy(&path, &copied).unwrap();

    let mut book = FontBook::empty();
    let report = book.load_dir(&directory).unwrap();
    assert_eq!(report.files, 1);
    assert!(report.faces >= 1);
    assert!(!report.families.is_empty());
    assert_eq!(book.face_count(), report.faces);
    assert!(report.families.iter().all(|family| book.has_family(family)));

    let _ = std::fs::remove_dir_all(&directory);
}

#[test]
fn fallback_family_lists_choose_the_first_available_family() {
    let Some(mut renderer) = system_renderer() else {
        return;
    };
    let family = renderer
        .fonts()
        .families()
        .into_iter()
        .find(|family| family.is_ascii() && !family.contains(','))
        .expect("a system font with an ASCII family name");

    let mut missing_first = TextStyle::new(
        format!("NinoCut Missing Family 12345, {family}, sans-serif"),
        24.0,
    );
    missing_first.max_width = Some(240.0);
    let layout = renderer.layout("Hello", &missing_first).unwrap();
    assert!(layout.width > 0.0);
    assert!(
        layout.warnings.iter().any(|warning| matches!(
            warning,
            TextWarning::MissingFont { family: requested, fallback: Some(fallback) }
                if requested == "NinoCut Missing Family 12345" && !fallback.is_empty()
        )),
        "expected missing-font warning for the first entry, got {:?}",
        layout.warnings
    );

    let mut present_first = TextStyle::new(
        format!("\"{family}\", NinoCut Missing Family 12345"),
        24.0,
    );
    present_first.max_width = Some(240.0);
    let layout = renderer.layout("Hello", &present_first).unwrap();
    assert!(
        !layout
            .warnings
            .iter()
            .any(|warning| matches!(warning, TextWarning::MissingFont { .. })),
        "quoted first family must resolve without a warning, got {:?}",
        layout.warnings
    );

    let mut generic_fallback =
        TextStyle::new("NinoCut Missing Family 12345, NinoCut Other Missing", 20.0);
    generic_fallback.max_width = Some(200.0);
    let layout = renderer.layout("Hello", &generic_fallback).unwrap();
    assert!(layout.warnings.iter().any(|warning| matches!(
        warning,
        TextWarning::MissingFont { family, fallback: Some(_) }
            if family == "NinoCut Missing Family 12345"
    )));
}

#[test]
fn weight_suffix_aliases_resolve_the_base_family_without_missing_font() {
    let Some(mut renderer) = system_renderer() else {
        return;
    };
    let family = renderer
        .fonts()
        .families()
        .into_iter()
        .find(|family| family.is_ascii() && !family.contains(','))
        .expect("a system font with an ASCII family name");
    let mut style = TextStyle::new(format!("{family} Black"), 24.0);
    style.max_width = Some(240.0);
    let layout = renderer.layout("Weight alias", &style).unwrap();
    assert!(layout.width > 0.0);
    assert!(
        !layout
            .warnings
            .iter()
            .any(|warning| matches!(warning, TextWarning::MissingFont { .. })),
        "weight suffix alias should resolve base family {family:?}, got {:?}",
        layout.warnings
    );
}

#[test]
fn reports_canvas_clipping_after_truncation_in_order() {
    let Some(mut renderer) = system_renderer() else {
        return;
    };
    let style = base_style(20.0);
    let rendered = renderer.render("one\ntwo\nthree", &style, 200, 30).unwrap();
    assert_eq!(rendered.layout.line_count(), 3);
    assert!(
        rendered.warnings().contains(&TextWarning::Clipped { hidden_lines: 2 }),
        "expected two clipped lines, got {:?}",
        rendered.warnings()
    );
    let json = serde_json::to_value(rendered.warnings()).unwrap();
    let last = json.as_array().unwrap().last().unwrap();
    assert_eq!(last["kind"], "clipped");
    assert_eq!(last["hidden_lines"], 2);

    let fitted = renderer.render_fitted("one\ntwo\nthree", &style).unwrap();
    assert!(
        !fitted
            .warnings()
            .iter()
            .any(|warning| matches!(warning, TextWarning::Clipped { .. })),
        "a fitted canvas must not report clipping: {:?}",
        fitted.warnings()
    );

    let mut truncated = base_style(20.0);
    truncated.max_lines = Some(2);
    let rendered = renderer.render("one\ntwo\nthree\nfour", &truncated, 200, 10).unwrap();
    assert_eq!(rendered.layout.line_count(), 2);
    assert_eq!(
        rendered.warnings(),
        &[
            TextWarning::Truncated { hidden_lines: 2 },
            TextWarning::Clipped { hidden_lines: 2 },
        ]
    );
}

#[test]
fn prepared_text_measures_without_a_canvas_and_renders_once() {
    let Some(mut renderer) = system_renderer() else {
        return;
    };
    let mut style = base_style(24.0);
    style.max_width = Some(220.0);
    let prepared = renderer.prepare("Auto size layout", &style).unwrap();
    let layout = prepared.layout().clone();
    assert!(layout.width > 0.0 && layout.height > 0.0);
    assert_eq!(renderer.measure("Auto size layout", &style).unwrap(), layout);
    let width = layout.width.ceil().max(1.0) as u32;
    let height = layout.height.ceil().max(1.0) as u32;
    let rendered = renderer.render_prepared(prepared, &style, width, height).unwrap();
    assert_eq!(rendered.layout.lines, layout.lines);
    assert_eq!(rendered.frame.width(), width);
    assert_eq!(rendered.frame.height(), height);
    assert!(rendered
        .frame
        .pixels()
        .chunks_exact(4)
        .any(|pixel| pixel[3] > 0));
}

#[test]
fn italic_and_oblique_aliases_explicit_style_and_face_metadata() {
    let Some(mut renderer) = system_renderer() else {
        return;
    };
    let faces = renderer.fonts().faces();
    assert!(!faces.is_empty());
    assert_eq!(faces, renderer.fonts().faces(), "face metadata must be deterministic");
    let mut pair_family = None;
    for slanted in faces.iter().filter(|face| face.style != FontStyle::Normal) {
        if faces
            .iter()
            .any(|face| face.family == slanted.family && face.style == FontStyle::Normal)
        {
            pair_family = Some(slanted.family.clone());
            break;
        }
    }
    let Some(family) = pair_family else {
        eprintln!("skipping italic face selection test: no system family has normal and slanted faces");
        return;
    };
    let mut normal_style = base_style(48.0);
    normal_style.family = family.clone();
    normal_style.max_width = Some(360.0);
    let mut italic_style = normal_style.clone();
    italic_style.style = FontStyle::Italic;
    let mut oblique_style = normal_style.clone();
    oblique_style.style = FontStyle::Oblique;
    let mut italic_alias = normal_style.clone();
    italic_alias.family = format!("{family} Italic");
    let mut oblique_alias = normal_style.clone();
    oblique_alias.family = format!("{family} Oblique");

    let normal = renderer.layout("Slanted text", &normal_style).unwrap();
    let italic = renderer.layout("Slanted text", &italic_style).unwrap();
    let oblique = renderer.layout("Slanted text", &oblique_style).unwrap();
    let italic_alias_layout = renderer.layout("Slanted text", &italic_alias).unwrap();
    let oblique_alias_layout = renderer.layout("Slanted text", &oblique_alias).unwrap();
    for layout in [
        &normal,
        &italic,
        &oblique,
        &italic_alias_layout,
        &oblique_alias_layout,
    ] {
        assert!(
            !layout
                .warnings
                .iter()
                .any(|warning| matches!(warning, TextWarning::MissingFont { .. })),
            "family {family:?} should resolve without missing_font, got {:?}",
            layout.warnings
        );
    }
    assert_eq!(
        italic_alias_layout, italic,
        "family Italic suffix alias must match explicit italic style"
    );
    assert_eq!(
        oblique_alias_layout, oblique,
        "family Oblique suffix alias must match explicit oblique style"
    );

    let normal_frame = renderer.render_fitted("Slanted text", &normal_style).unwrap().frame;
    let italic_frame = renderer.render_fitted("Slanted text", &italic_style).unwrap().frame;
    let italic_alias_frame = renderer.render_fitted("Slanted text", &italic_alias).unwrap().frame;
    assert_ne!(
        normal_frame.pixels(),
        italic_frame.pixels(),
        "a slanted face of {family:?} must rasterize differently from the normal face"
    );
    assert_eq!(
        italic_frame.pixels(),
        italic_alias_frame.pixels(),
        "italic suffix alias must select the same face as explicit italic"
    );
}

#[test]
fn bundled_and_italic_only_faces_resolve_and_upright_face_uses_fake_italic() {
    let bundled = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../assets/fonts/NotoSans-Regular.ttf");
    let mut book = FontBook::empty();
    book.load_file(&bundled).unwrap();
    let faces = book.faces();
    assert!(
        faces.iter().any(|face| face.family == "Noto Sans"
            && face.style == FontStyle::Normal
            && face.weight == FontWeight::NORMAL),
        "bundled Noto Sans face metadata missing: {faces:?}"
    );
    let mut renderer = TextRenderer::new(book);
    let mut normal_style = TextStyle::new("Noto Sans", 32.0);
    normal_style.max_width = Some(320.0);
    let normal = renderer.layout("Bundled text", &normal_style).unwrap();
    let normal_frame = renderer.render_fitted("Bundled text", &normal_style).unwrap().frame;
    let mut synthetic_frames = Vec::new();
    for style in [FontStyle::Italic, FontStyle::Oblique] {
        let mut styled = normal_style.clone();
        styled.style = style;
        let layout = renderer.layout("Bundled text", &styled).unwrap();
        assert!(
            !layout
                .warnings
                .iter()
                .any(|warning| matches!(warning, TextWarning::MissingFont { .. })),
            "existing family without slanted face must not report missing_font: {:?}",
            layout.warnings
        );
        assert_eq!(
            layout.width, normal.width,
            "synthetic skew must not change advances for a family without a slanted face"
        );
        let frame = renderer.render_fitted("Bundled text", &styled).unwrap().frame;
        assert_ne!(
            frame.pixels(),
            normal_frame.pixels(),
            "upright selected face with italic/oblique request gets cosmic-text fake-italic skew"
        );
        synthetic_frames.push(frame);
    }
    assert_eq!(
        synthetic_frames[0].pixels(),
        synthetic_frames[1].pixels(),
        "upright selected face uses the same cosmic-text fake-italic skew for italic and oblique"
    );

    let mut italic_book = FontBook::empty();
    let loaded = italic_book
        .load_bytes("NinoTest-Italic.ttf", italic_only_font_bytes("Nino Test"))
        .unwrap();
    assert!(loaded.families.contains(&"Nino Test".to_string()));
    let faces = italic_book.faces();
    assert_eq!(faces.len(), 1, "fixture must contain one italic face: {faces:?}");
    assert_eq!(faces[0].family, "Nino Test");
    assert_eq!(faces[0].style, FontStyle::Italic);
    let mut italic_renderer = TextRenderer::new(italic_book);
    let base = TextStyle::new("Nino Test", 32.0);
    let normal = italic_renderer.layout("Italic only", &base).unwrap();
    let mut explicit = base.clone();
    explicit.style = FontStyle::Italic;
    let explicit_layout = italic_renderer.layout("Italic only", &explicit).unwrap();
    let mut italic_alias = base.clone();
    italic_alias.family = "Nino Test Italic".to_string();
    let italic_alias_layout = italic_renderer.layout("Italic only", &italic_alias).unwrap();
    let mut oblique_alias = base.clone();
    oblique_alias.family = "Nino Test Oblique".to_string();
    let oblique_alias_layout = italic_renderer.layout("Italic only", &oblique_alias).unwrap();
    for layout in [
        &normal,
        &explicit_layout,
        &italic_alias_layout,
        &oblique_alias_layout,
    ] {
        assert!(
            !layout
                .warnings
                .iter()
                .any(|warning| matches!(warning, TextWarning::MissingFont { .. })),
            "italic-only imported family must resolve by family, suffix, and explicit style: {:?}",
            layout.warnings
        );
        assert!(layout.width > 0.0);
    }
    assert_eq!(explicit_layout, normal);
    assert_eq!(italic_alias_layout, explicit_layout);
    assert_eq!(oblique_alias_layout, explicit_layout);

    let mut missing = TextStyle::new("NinoCut Missing Family 12345", 24.0);
    missing.style = FontStyle::Italic;
    let layout = italic_renderer.layout("Hello", &missing).unwrap();
    assert!(
        layout.warnings.iter().any(|warning| matches!(
            warning,
            TextWarning::MissingFont { family, fallback: Some(_) }
                if family == "NinoCut Missing Family 12345"
        )),
        "missing italic family must keep the existing missing_font warning: {:?}",
        layout.warnings
    );
}

fn italic_only_font_bytes(family: &str) -> Vec<u8> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../assets/fonts/NotoSans-Regular.ttf");
    let mut bytes = std::fs::read(&path).expect("read bundled font");
    let needle: Vec<u8> = "Noto Sans"
        .encode_utf16()
        .flat_map(u16::to_be_bytes)
        .collect();
    let replacement: Vec<u8> = family
        .encode_utf16()
        .flat_map(u16::to_be_bytes)
        .collect();
    assert_eq!(
        needle.len(),
        replacement.len(),
        "test family name must match Noto Sans UTF-16 byte length"
    );
    let mut replaced = 0usize;
    let mut index = 0usize;
    while index + needle.len() <= bytes.len() {
        if &bytes[index..index + needle.len()] == needle.as_slice() {
            bytes[index..index + needle.len()].copy_from_slice(&replacement);
            replaced += 1;
            index += needle.len();
        } else {
            index += 1;
        }
    }
    assert!(replaced >= 1, "bundled font family name record was not found");

    let table_count = u16::from_be_bytes([bytes[4], bytes[5]]) as usize;
    let mut post_offset = None;
    let mut os2_offset = None;
    for table_index in 0..table_count {
        let record = 12 + table_index * 16;
        let tag = &bytes[record..record + 4];
        let offset = u32::from_be_bytes([
            bytes[record + 8],
            bytes[record + 9],
            bytes[record + 10],
            bytes[record + 11],
        ]) as usize;
        if tag == b"post" {
            post_offset = Some(offset);
        } else if tag == b"OS/2" {
            os2_offset = Some(offset);
        }
    }
    let post = post_offset.expect("post table");
    bytes[post + 4..post + 8].copy_from_slice(&0x000C_0000u32.to_be_bytes());
    if let Some(os2) = os2_offset {
        let selection = u16::from_be_bytes([bytes[os2 + 62], bytes[os2 + 63]]);
        let selection = (selection | 0x0001) & !0x0040;
        bytes[os2 + 62..os2 + 64].copy_from_slice(&selection.to_be_bytes());
    }
    bytes
}

fn system_font_file() -> Option<PathBuf> {
    let root = std::env::var_os("SYSTEMROOT").or_else(|| std::env::var_os("WINDIR"))?;
    let fonts = Path::new(&root).join("Fonts");
    let preferred = fonts.join("segoeui.ttf");
    if preferred.is_file() {
        return Some(preferred);
    }
    let mut candidates: Vec<PathBuf> = std::fs::read_dir(&fonts)
        .ok()?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension()
                .and_then(|extension| extension.to_str())
                .is_some_and(|extension| extension.eq_ignore_ascii_case("ttf"))
        })
        .collect();
    candidates.sort();
    candidates.into_iter().next()
}