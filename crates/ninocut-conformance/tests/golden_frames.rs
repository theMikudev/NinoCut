use std::collections::{BTreeMap, BTreeSet};

use ninocut_conformance::{
    case_specs, corpus_path, frame_rate, generate_corpus, golden_renderer, hash_frame,
    prepared_scenes, read_corpus_file, render_case, update_requested, write_corpus_file, CaseSpec,
    GoldenFrameCase, GOLDEN_CORPUS_SCHEMA,
};


fn find_scene(prepared: &[ninocut_conformance::PreparedScene], id: &str) -> usize {
    prepared
        .iter()
        .position(|scene| scene.id == id)
        .unwrap_or_else(|| panic!("missing prepared scene `{id}`"))
}

fn hex(bytes: [u8; 32]) -> String {
    use std::fmt::Write;
    let mut output = String::with_capacity(64);
    for byte in bytes {
        let _ = write!(output, "{byte:02x}");
    }
    output
}

fn case_for(scene: &str, width: u32, height: u32, frame: u64) -> CaseSpec {
    CaseSpec {
        id: format!("{scene}@{width}x{height}:f{frame}"),
        scene: scene.to_string(),
        width,
        height,
        frame,
    }
}

#[test]
fn golden_corpus_matches_checked_in_hashes() {
    if update_requested() {
        let generated = generate_corpus().expect("generate golden corpus");
        write_corpus_file(&generated, &corpus_path()).expect("write golden corpus");
        println!(
            "regenerated {} golden cases at {}",
            generated.cases.len(),
            corpus_path().display()
        );
    }

    let prepared = prepared_scenes().expect("prepare golden scenes");
    assert!(
        prepared.len() >= 6,
        "the corpus must cover at least six scenes, got {}",
        prepared.len()
    );
    let unique: BTreeSet<&str> = prepared.iter().map(|scene| scene.id.as_str()).collect();
    assert!(
        unique.len() >= 6,
        "the corpus must cover at least six unique scenes, got {unique:?}"
    );

    let corpus = read_corpus_file(&corpus_path()).expect("read checked-in golden corpus");
    assert_eq!(corpus.schema, GOLDEN_CORPUS_SCHEMA);
    assert_eq!(corpus.renderer, "cpu");
    let rate = frame_rate().expect("frame rate");
    assert_eq!(
        corpus.frame_rate,
        format!("{}/{}", rate.numerator, rate.denominator)
    );

    let expected: BTreeMap<&str, &GoldenFrameCase> = corpus
        .cases
        .iter()
        .map(|case| (case.id.as_str(), case))
        .collect();
    let renderer = golden_renderer().expect("golden renderer");
    let mut seen = BTreeSet::new();

    for spec in case_specs(&prepared) {
        let index = prepared
            .iter()
            .position(|scene| scene.id == spec.scene)
            .unwrap_or_else(|| panic!("case `{}` references a missing scene", spec.id));
        let scene = &prepared[index];

        let first = render_case(scene, &spec, rate, &renderer)
            .unwrap_or_else(|error| panic!("first render of `{}` failed: {error}", spec.id));
        renderer.clear_cache();
        let second = render_case(scene, &spec, rate, &renderer)
            .unwrap_or_else(|error| panic!("second render of `{}` failed: {error}", spec.id));

        assert_eq!(
            first.pixels(),
            second.pixels(),
            "`{}` rendered different bytes after clearing the frame cache",
            spec.id
        );
        assert_eq!(
            first.content_hash(),
            second.content_hash(),
            "`{}` rendered a different content hash after clearing the frame cache",
            spec.id
        );
        assert_eq!(first.width(), spec.width);
        assert_eq!(first.height(), spec.height);

        let actual = hash_frame(&first);
        assert_eq!(
            actual,
            hex(first.content_hash()),
            "`{}` hash domain diverged from Frame::content_hash",
            spec.id
        );
        let recorded = expected.get(spec.id.as_str()).unwrap_or_else(|| {
            panic!(
                "case `{}` is missing from {}; run with NINOCUT_CONFORMANCE_UPDATE=1",
                spec.id,
                corpus_path().display()
            )
        });
        assert_eq!(
            recorded.blake3, actual,
            "golden hash mismatch for `{}`; intentional renderer changes require regeneration",
            spec.id
        );
        seen.insert(spec.id.clone());
    }

    let font_available = prepared.iter().any(|scene| scene.id == "text");
    for case in &corpus.cases {
        if seen.contains(&case.id) {
            continue;
        }
        if !font_available && case.scene == "text" {
            eprintln!(
                "skipping stale text case `{}`: bundled font is unavailable",
                case.id
            );
            continue;
        }
        panic!(
            "corpus case `{}` was not rendered by the current scene set",
            case.id
        );
    }
}

#[test]
fn frame_range_repeat_is_deterministic() {
    let prepared = prepared_scenes().expect("prepare golden scenes");
    let index = find_scene(&prepared, "shape-mosaic");
    let scene = &prepared[index];
    let rate = frame_rate().expect("frame rate");
    let renderer = golden_renderer().expect("golden renderer");

    let mut first = Vec::new();
    for frame in 0..=8 {
        let spec = case_for("shape-mosaic", 64, 64, frame);
        let rendered = render_case(scene, &spec, rate, &renderer)
            .unwrap_or_else(|error| panic!("frame {frame} render failed: {error}"));
        first.push(hash_frame(&rendered));
    }
    renderer.clear_cache();

    let mut second = Vec::new();
    for frame in 0..=8 {
        let spec = case_for("shape-mosaic", 64, 64, frame);
        let rendered = render_case(scene, &spec, rate, &renderer)
            .unwrap_or_else(|error| panic!("repeat frame {frame} render failed: {error}"));
        second.push(hash_frame(&rendered));
    }

    assert_eq!(first, second, "a repeated frame range changed pixels");
    let distinct: BTreeSet<&String> = first.iter().collect();
    assert!(
        distinct.len() >= 2,
        "the animated range should produce more than one frame, got {distinct:?}"
    );
}

#[test]
fn resolution_scaling_changes_geometry_but_stays_deterministic() {
    let prepared = prepared_scenes().expect("prepare golden scenes");
    let index = find_scene(&prepared, "shape-mosaic");
    let scene = &prepared[index];
    let rate = frame_rate().expect("frame rate");
    let renderer = golden_renderer().expect("golden renderer");

    let small = render_case(&scene, &case_for("shape-mosaic", 64, 64, 0), rate, &renderer)
        .expect("64x64 render");
    let large = render_case(&scene, &case_for("shape-mosaic", 128, 128, 0), rate, &renderer)
        .expect("128x128 render");
    renderer.clear_cache();
    let small_again = render_case(
        &scene,
        &case_for("shape-mosaic", 64, 64, 0),
        rate,
        &renderer,
    )
    .expect("64x64 repeat render");

    assert_eq!((small.width(), small.height()), (64, 64));
    assert_eq!((large.width(), large.height()), (128, 128));
    assert_ne!(
        small.content_hash(),
        large.content_hash(),
        "different output resolutions must not collapse to the same frame"
    );
    assert_eq!(small.pixels(), small_again.pixels());
}

#[test]
fn corpus_generation_is_byte_deterministic() {
    let first = generate_corpus().expect("first corpus generation");
    let second = generate_corpus().expect("second corpus generation");
    assert_eq!(first, second);
    let first_json = serde_json::to_string_pretty(&first).expect("serialize first corpus");
    let second_json = serde_json::to_string_pretty(&second).expect("serialize second corpus");
    assert_eq!(first_json, second_json);
    assert!(
        first.cases.windows(2).all(|pair| pair[0].id <= pair[1].id),
        "corpus cases must be sorted by id"
    );
}

#[test]
fn prepared_scene_count_matches_the_declared_corpus_scenes() {
    let prepared = prepared_scenes().expect("prepare golden scenes");
    let ids: BTreeSet<&str> = prepared.iter().map(|scene| scene.id.as_str()).collect();
    for expected in [
        "effects",
        "glb-triangle",
        "html-gradient",
        "shape-mosaic",
        "strokes",
        "timeline-overlay",
    ] {
        assert!(ids.contains(expected), "missing required scene `{expected}`");
    }
    if !ids.contains("text") {
        eprintln!("bundled font unavailable; text scene skipped");
    }
}