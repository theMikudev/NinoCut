use std::time::{SystemTime, UNIX_EPOCH};

use ninocut_core::{Color, FrameRate, NodeId, Rect};
use ninocut_render::display::{DisplayList, Layer};
use ninocut_render::{CpuRenderer, Frame};
use ninocut_video::ffmpeg::Ffmpeg;
use ninocut_video::profile::ExportProfile;
use ninocut_video::VideoEncoder;

#[test]
fn renders_an_animation_and_exports_mp4() {
    let ffmpeg = match Ffmpeg::find() {
        Ok(ffmpeg) => ffmpeg,
        Err(error) => {
            eprintln!("FFmpeg unavailable, skipping pipeline test: {error}");
            return;
        }
    };

    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let output = std::env::temp_dir().join(format!(
        "ninocut-pipeline-{}-{unique}.mp4",
        std::process::id()
    ));

    let profile = ExportProfile::new(64, 64, FrameRate::new(24, 1).unwrap());
    let mut encoder = VideoEncoder::start(&ffmpeg, &profile, &output).unwrap();
    let id = NodeId::new("box").unwrap();

    for frame_index in 0..8u32 {
        let x = 2.0 + frame_index as f32 * 6.0;
        let list = DisplayList::new(64, 64)
            .with_background(Color::from_srgba8(8, 12, 18, 255))
            .with_layer(Layer::rounded(
                id.clone(),
                Rect::new(x, 20.0, 18.0, 24.0),
                Color::from_srgba8(126, 231, 176, 255),
                6.0,
            ));
        let frame: Frame = CpuRenderer::render(&list).unwrap();
        encoder.write_frame(&frame).unwrap();
    }
    encoder.finish().unwrap();

    assert!(output.metadata().unwrap().len() > 0);
    let info = ffmpeg.probe(&output).unwrap();
    assert_eq!(info.width, 64);
    assert_eq!(info.height, 64);
    assert_eq!(info.frame_count, Some(8));

    let _ = std::fs::remove_file(output);
}