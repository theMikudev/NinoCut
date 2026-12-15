use std::time::Instant;

use ninocut_conformance::{
    frame_rate, golden_renderer, prepared_scenes, render_case, CaseSpec,
};

#[test]
fn cpu_render_benchmark_prints_measured_time() {
    const FRAMES: u64 = 100;
    const WIDTH: u32 = 128;
    const HEIGHT: u32 = 128;

    let prepared = prepared_scenes().expect("prepare golden scenes");
    let scene = prepared
        .iter()
        .find(|scene| scene.id == "shape-mosaic")
        .expect("shape-mosaic scene");
    let rate = frame_rate().expect("frame rate");
    let renderer = golden_renderer().expect("golden renderer");
    // Measure the raw CPU rasterizer path; cache insertion is covered by the
    // soak tests instead of hiding repeated work here.
    renderer.set_cache_budget(0);

    let started = Instant::now();
    for frame in 0..FRAMES {
        let spec = CaseSpec {
            id: format!("benchmark@{WIDTH}x{HEIGHT}:f{frame}"),
            scene: "shape-mosaic".to_string(),
            width: WIDTH,
            height: HEIGHT,
            frame,
        };
        let rendered = render_case(scene, &spec, rate, &renderer).expect("benchmark render");
        assert_eq!((rendered.width(), rendered.height()), (WIDTH, HEIGHT));
    }
    let elapsed = started.elapsed();
    let per_frame = elapsed.as_secs_f64() * 1000.0 / FRAMES as f64;

    let report = renderer.cache_report();
    println!(
        "ninocut CPU benchmark: {FRAMES} frames at {WIDTH}x{HEIGHT} in {:.3} ms ({per_frame:.3} ms/frame), cache={report:?}",
        elapsed.as_secs_f64() * 1000.0
    );
    assert_eq!(report.entries, 0, "cache budget 0 must disable caching");
}