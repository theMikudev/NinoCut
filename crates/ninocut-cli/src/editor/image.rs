//! A still is a normal layered project. Only the export geometry is transient.

use std::fs;
use std::io::Write;
use std::path::Path;

use ninocut_core::{ErrorCode, ErrorInfo, Vec2};
use ninocut_engine::{AssetMap, Project, RenderOptions};
use ninocut_render::{Frame, PixelRect};
use ninocut_scene::{CornerRadii, Node, NodeKind};
use serde_json::json;
use sha2::{Digest, Sha256};

use super::common::{
    engine_error, finish, parse_asset_id, parse_color_arg, parse_node_id, project_payload,
    read_bounded_file_bytes, read_project_json_string, scene_error,
};
use crate::editor_cli::ImageCommand;
use crate::output::Output;
use crate::{RenderOutputFormat, session};

fn invalid(message: impl Into<String>) -> ErrorInfo {
    ErrorInfo::new(ErrorCode::InvalidArgument, message)
}

fn dimensions(
    source: Option<(u32, u32)>,
    width: Option<u32>,
    height: Option<u32>,
) -> Result<(u32, u32), ErrorInfo> {
    if matches!(source, Some((0, _) | (_, 0))) {
        return Err(invalid("source dimensions must be positive"));
    }
    let proportional = |side: u32, other: u32, original: u32| {
        let n = u64::from(side) * u64::from(other);
        let d = u64::from(original);
        ((n + d / 2) / d).clamp(1, u64::from(u32::MAX)) as u32
    };
    let (w, h) = match (source, width, height) {
        (_, Some(w), Some(h)) => (w, h),
        (Some((w, h)), None, None) => (w, h),
        (Some((w, h)), Some(x), None) => (x, proportional(x, h, w)),
        (Some((w, h)), None, Some(y)) => (proportional(y, w, h), y),
        _ => return Err(invalid("blank canvases require --width and --height")),
    };
    if !(1..=16_384).contains(&w)
        || !(1..=16_384).contains(&h)
        || u64::from(w) * u64::from(h) > 64 * 1024 * 1024
    {
        return Err(invalid(
            "image sides must be 1..=16384 with at most 67108864 pixels",
        ));
    }
    Ok((w, h))
}

fn write_new(path: &Path, bytes: &[u8]) -> Result<(), ErrorInfo> {
    let mut file = fs::File::create_new(path).map_err(|error| {
        if error.kind() == std::io::ErrorKind::AlreadyExists {
            ErrorInfo::new(
                ErrorCode::InvalidState,
                format!("file already exists: {}", path.display()),
            )
        } else {
            ErrorInfo::io("create image file", error)
        }
    })?;
    if let Err(error) = file.write_all(bytes).and_then(|_| file.sync_all()) {
        drop(file);
        let _ = fs::remove_file(path);
        return Err(ErrorInfo::io("write image file", error));
    }
    Ok(())
}

pub fn dispatch(
    command: ImageCommand,
    session_id: Option<&str>,
    output: Output,
) -> Result<(), ErrorInfo> {
    let command_path = command.path();
    match command {
        ImageCommand::Create {
            name,
            input,
            width,
            height,
            fit,
            background,
        } => {
            let record = crate::new_project_session(session_id)?;
            let root = record.folder.join(crate::sanitize_project_name(&name));
            let path = root.join("project.json");
            let background = parse_color_arg(&background, "--background")?;
            let fit = super::node::parse_image_fit(fit.as_deref().unwrap_or("contain"))?;
            let source = input
                .as_ref()
                .map(|p| session::ensure_within(&record.folder, p))
                .transpose()?;
            // Only stage files inside a newly reserved directory. Decode the exact copy
            // that will be used by subsequent node edits and exports.
            fs::create_dir(&root).map_err(|error| ErrorInfo::io("create image project", error))?;
            let mut copied = None;
            let result = (|| -> Result<_, ErrorInfo> {
                for subdir in ["assets", "renders", "checkpoints"] {
                    fs::create_dir(root.join(subdir))
                        .map_err(|e| ErrorInfo::io("create project folder", e))?;
                }
                let asset = parse_asset_id("source")?;
                let mut size = None;
                let mut relative = None;
                if let Some(source) = &source {
                    let ext = source
                        .extension()
                        .and_then(|s| s.to_str())
                        .unwrap_or_default();
                    let file = format!("assets/source.{}", ext.to_ascii_lowercase());
                    if !super::asset::asset_kind(&file).starts_with("image") {
                        return Err(invalid("--input must have a supported image extension"));
                    }
                    let destination = root.join(&file);
                    let bytes = read_bounded_file_bytes(source, "source image", 256 * 1024 * 1024)?;
                    write_new(&destination, &bytes)?;
                    drop(bytes);
                    copied = Some(destination.clone());
                    let frame = AssetMap::new()
                        .load_image(asset.clone(), &destination)
                        .map_err(engine_error)?;
                    size = Some((frame.width(), frame.height()));
                    relative = Some(file);
                }
                let (w, h) = dimensions(size, width, height)?;
                let mut project = Project::new(name, w as f32, h as f32).map_err(engine_error)?;
                project
                    .scene
                    .set_background(background)
                    .map_err(scene_error)?;
                if let Some(file) = &relative {
                    project.assets.insert(asset.clone(), file.clone());
                    let layer = Node::new(
                        parse_node_id("base")?,
                        NodeKind::Image {
                            asset,
                            size: Vec2::new(w as f32, h as f32),
                            fit,
                            corner_radii: CornerRadii::uniform(0.0),
                        },
                    );
                    project.scene.add_node(layer).map_err(scene_error)?;
                }
                project.validate().map_err(engine_error)?;
                project.save(&path).map_err(engine_error)?;
                Ok((w, h, relative))
            })();
            let (w, h, relative) = result.map_err(|error| {
                if let Some(file) = copied {
                    let _ = fs::remove_file(file);
                }
                for subdir in ["assets", "renders", "checkpoints"] {
                    let _ = fs::remove_dir(root.join(subdir));
                }
                let _ = fs::remove_dir(&root);
                error
            })?;
            session::set_project(&record.id, Some(&path))?;
            let mut payload = project_payload(&path, session_id);
            payload["root"] = json!(root);
            payload["opened"] = json!(true);
            payload["width"] = json!(w);
            payload["height"] = json!(h);
            payload["background"] = json!(super::project::color_hex(background));
            payload["source"] = json!(relative.map(|file| json!({
                "asset": "source", "node": "base", "path": file,
            })));
            finish(
                output,
                command_path,
                payload,
                format!("opened {w}x{h} image at {}", path.display()),
            )
        }
        ImageCommand::Export {
            project,
            output: target,
            frame,
            width,
            height,
            crop,
            flip,
            rotate,
            backend,
        } => {
            let record = crate::active_session(session_id)?;
            let path = crate::resolve_project_path(project.project, session_id)?;
            let target = session::ensure_within(&record.folder, &target)?;
            let ext = target
                .extension()
                .and_then(|s| s.to_str())
                .unwrap_or_default()
                .to_ascii_lowercase();
            let format = match RenderOutputFormat::from_extension(&ext) {
                Some(
                    f @ (RenderOutputFormat::Png
                    | RenderOutputFormat::Webp
                    | RenderOutputFormat::Jpeg),
                ) => f,
                _ => return Err(invalid("image output must be .png, .webp, .jpg or .jpeg")),
            };
            if target.exists() {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidState,
                    "image output already exists",
                ));
            }
            let input = crate::load_input_json(&path, &read_project_json_string(&path)?)?;
            let canvas = (
                input.scene.width().round().max(1.0) as u32,
                input.scene.height().round().max(1.0) as u32,
            );
            let (w, h) = dimensions(Some(canvas), width, height)?;
            let region = crop_rect(crop.as_deref(), w, h)?;
            let rate = crate::resolve_frame_rate(None, input.fps)?;
            let renderer = crate::select_renderer(&backend)?;
            let mut limiter = crate::resource_runtime::SampledLimiter::for_record(Some(&record))?
                .map(|limiter| limiter.with_quiet_session_scan(output.is_json()));
            if let Some(limiter) = limiter.as_mut() {
                limiter.start(&renderer)?;
            }
            let host = crate::load_cli_plugin_host(&input.scene, rate, 1, None)?;
            let mut warnings = Vec::new();
            let mut media = crate::MediaContext::from_input(&input);
            let started = std::time::Instant::now();
            let rendered = crate::render_timeline_frame(
                &renderer,
                &input,
                &mut media,
                frame,
                rate,
                RenderOptions {
                    width: Some(w),
                    height: Some(h),
                    backend: renderer.backend(),
                    motion_blur: None,
                },
                &mut warnings,
                crate::plugin_host_ref(host.as_ref()),
            )?;
            crate::strict_warnings_error(&warnings)?;
            if let Some(limiter) = limiter.as_mut() {
                limiter.throttle_after_frame(&renderer, started.elapsed())?;
            }
            let image = transform(rendered.frame, region, flip.as_deref(), &rotate)?;
            let bytes = encode(&image, format)?;
            let parent = target
                .parent()
                .ok_or_else(|| invalid("output needs a parent directory"))?;
            session::create_dir_all_within(&record.folder, parent)?;
            write_new(&target, &bytes)?;
            let mut payload = project_payload(&path, session_id);
            payload["output"] = json!(target);
            payload["format"] = json!(format.format_name());
            payload["frame"] = json!(frame);
            payload["width"] = json!(image.width());
            payload["height"] = json!(image.height());
            payload["backend"] = json!(format!("{:?}", renderer.backend()).to_ascii_lowercase());
            payload["sha256"] = json!(format!("{:x}", Sha256::digest(&bytes)));
            payload["bytes"] = json!(bytes.len());
            finish(
                output,
                command_path,
                payload,
                format!(
                    "exported {}x{} image to {}",
                    image.width(),
                    image.height(),
                    target.display()
                ),
            )
        }
    }
}

fn crop_rect(raw: Option<&str>, width: u32, height: u32) -> Result<PixelRect, ErrorInfo> {
    let Some(raw) = raw else {
        return Ok(PixelRect::full(width, height));
    };
    let mut fields = raw.split(',');
    let mut values = [0; 4];
    for value in &mut values {
        *value = fields
            .next()
            .and_then(|s| s.trim().parse::<u32>().ok())
            .ok_or_else(|| invalid("--crop expects X,Y,W,H in pixels"))?;
    }
    let [x, y, w, h] = values;
    let rect = PixelRect::new(x, y, w, h);
    if fields.next().is_some() || rect.is_empty() || rect.right() > width || rect.bottom() > height
    {
        return Err(invalid(format!(
            "--crop must be a nonempty rectangle inside {width}x{height}"
        )));
    }
    Ok(rect)
}

fn transform(
    source: Frame,
    region: PixelRect,
    flip: Option<&str>,
    rotate: &str,
) -> Result<Frame, ErrorInfo> {
    if flip.is_none() && rotate == "0" {
        return if region.is_full(source.width(), source.height()) {
            Ok(source)
        } else {
            source.crop(region).map_err(crate::render_error)
        };
    }
    // Combine all three operations in one pixel permutation with no resampling.
    let (w, h) = (region.width, region.height);
    let mut result = if matches!(rotate, "90" | "270") {
        Frame::new(h, w)
    } else {
        Frame::new(w, h)
    }
    .map_err(crate::render_error)?;
    for y in 0..h {
        for x in 0..w {
            let rgba = source
                .pixel(region.x + x, region.y + y)
                .ok_or_else(|| invalid("crop lies outside the rendered frame"))?;
            let u = if flip == Some("horizontal") {
                w - 1 - x
            } else {
                x
            };
            let v = if flip == Some("vertical") {
                h - 1 - y
            } else {
                y
            };
            let (dx, dy) = match rotate {
                "90" => (h - 1 - v, u),
                "180" => (w - 1 - u, h - 1 - v),
                "270" => (v, w - 1 - u),
                _ => (u, v),
            };
            result.set_pixel(dx, dy, rgba);
        }
    }
    Ok(result)
}

fn encode(image: &Frame, format: RenderOutputFormat) -> Result<Vec<u8>, ErrorInfo> {
    match format {
        RenderOutputFormat::Png => image.encode_png().map_err(crate::render_error),
        RenderOutputFormat::Webp => {
            let frame = crate::render_frame_to_codec(image, 0, "image export")?;
            ninocut_codec::encode_webp(&frame).map_err(crate::codec_error)
        }
        RenderOutputFormat::Jpeg => {
            if image.pixels().chunks_exact(4).any(|p| p[3] != 255) {
                return Err(invalid(
                    "JPEG needs opaque pixels. Set an opaque project background or use PNG/WebP",
                ));
            }
            let frame = crate::render_frame_to_codec(image, 0, "image export")?;
            ninocut_codec::encode_jpeg(&frame, 95).map_err(crate::codec_error)
        }
        _ => Err(invalid("unsupported image output")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dimensions_round_and_reject_oversized_targets() {
        assert_eq!(dimensions(Some((4, 3)), Some(2), None).unwrap(), (2, 2));
        assert_eq!(dimensions(Some((4, 3)), None, Some(6)).unwrap(), (8, 6));
        assert!(dimensions(None, Some(1), None).is_err());
        assert!(dimensions(None, Some(0), Some(1)).is_err());
        assert!(dimensions(Some((1, u32::MAX)), Some(u32::MAX), None).is_err());
        assert!(dimensions(None, Some(16384), Some(8192)).is_err());
    }

    #[test]
    fn crop_must_be_contained_without_integer_wraparound() {
        for value in [
            "",
            "0,0,1",
            "0,0,1,1,1",
            "-1,0,1,1",
            "0,0,0,1",
            "4294967295,0,1,1",
            "2,2,1,1",
        ] {
            assert!(crop_rect(Some(value), 2, 2).is_err(), "{value}");
        }
    }

    #[test]
    fn cropped_pixels_keep_straight_alpha_through_every_quarter_turn() {
        let mut frame = Frame::new(4, 2).unwrap();
        for i in 0..6 {
            frame.set_pixel(1 + i % 3, i / 3, [0, 0, 0, (i + 1) as u8]);
        }
        let region = crop_rect(Some("1,0,3,2"), 4, 2).unwrap();
        for (flip, angle, expected) in [
            (None, "0", [1, 2, 3, 4, 5, 6]),
            (None, "90", [4, 1, 5, 2, 6, 3]),
            (None, "180", [6, 5, 4, 3, 2, 1]),
            (None, "270", [3, 6, 2, 5, 1, 4]),
            (Some("horizontal"), "90", [6, 3, 5, 2, 4, 1]),
            (Some("vertical"), "0", [4, 5, 6, 1, 2, 3]),
        ] {
            let output = transform(frame.clone(), region, flip, angle).unwrap();
            let alpha: Vec<_> = output.pixels().chunks_exact(4).map(|p| p[3]).collect();
            assert_eq!(alpha, expected);
        }
    }
}
