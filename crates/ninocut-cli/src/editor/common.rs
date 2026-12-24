//! Shared helpers for the AI-agent-first editor CLI commands.

use std::io::Read;

use clap::Args;
use ninocut_anim::{AnimError, AnimValue, ClipId, Easing, PropertyPath, TrackId};
use ninocut_core::{
    AssetId, Color, ErrorCode, ErrorInfo, FrameRate, NodeId, PrecompId, Time, Transform,
};
use ninocut_engine::{EngineError, Project};
use ninocut_scene::SceneError;
use serde::Deserialize;

use crate::output::Output;

/// Maximum size of a project JSON document read by context, doctor, and patch.
pub(crate) const MAX_PROJECT_JSON_BYTES: u64 =
    ninocut_engine::MAX_PROJECT_JSON_BYTES as u64;

/// Common `--project` flag used by every editor subcommand.
#[derive(Debug, Clone, Args)]
pub struct ProjectArg {
    /// Project file. Defaults to the open session.
    #[arg(long, value_name = "FILE")]
    pub project: Option<std::path::PathBuf>,
}

pub fn parse_node_id(value: &str) -> Result<NodeId, ErrorInfo> {
    NodeId::new(value.to_owned()).map_err(|error| {
        ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("invalid node id `{value}`: {error}"),
        )
    })
}

pub fn parse_asset_id(value: &str) -> Result<AssetId, ErrorInfo> {
    AssetId::new(value.to_owned()).map_err(|error| {
        ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("invalid asset id `{value}`: {error}"),
        )
    })
}

pub fn parse_precomp_id(value: &str) -> Result<PrecompId, ErrorInfo> {
    PrecompId::new(value.to_owned()).map_err(|error| {
        ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("invalid precomp id `{value}`: {error}"),
        )
    })
}

pub fn parse_clip_id(value: &str) -> Result<ClipId, ErrorInfo> {
    ClipId::new(value.to_owned()).map_err(|error| {
        ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("invalid clip id `{value}`: {error}"),
        )
    })
}

pub fn parse_track_id(value: &str) -> Result<TrackId, ErrorInfo> {
    TrackId::new(value.to_owned()).map_err(|error| {
        ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("invalid track id `{value}`: {error}"),
        )
    })
}

pub fn load_project(
    project: Option<std::path::PathBuf>,
    session_id: Option<&str>,
) -> Result<(std::path::PathBuf, Project), ErrorInfo> {
    let path = crate::resolve_project_path(project, session_id)?;
    let project = Project::load(&path).map_err(engine_error)?;
    Ok((path, project))
}

pub fn save_project(
    path: &std::path::Path,
    project: &Project,
    session_id: Option<&str>,
) -> Result<(), ErrorInfo> {
    project.validate().map_err(engine_error)?;
    project.save(path).map_err(engine_error)?;
    let id = crate::session_required(session_id)?;
    crate::session::notify_project_changed(id)?;
    Ok(())
}

/// Save an already-serialized pretty project document with the same atomic
/// write and watcher notification semantics as [`save_project`].
pub(crate) fn save_project_prepared(
    path: &std::path::Path,
    pretty_json: &str,
    session_id: Option<&str>,
) -> Result<(), ErrorInfo> {
    Project::save_pretty_json(path, pretty_json).map_err(engine_error)?;
    let id = crate::session_required(session_id)?;
    crate::session::notify_project_changed(id)?;
    Ok(())
}

/// Read a size-limited regular file into bytes without trusting metadata alone.
pub(crate) fn read_bounded_file_bytes(
    path: &std::path::Path,
    label: &str,
    max_bytes: u64,
) -> Result<Vec<u8>, ErrorInfo> {
    let metadata = std::fs::metadata(path)
        .map_err(|error| ErrorInfo::io(&format!("read {label} metadata"), error))?;
    if !metadata.is_file() {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("{label} is not a regular file: {}", path.display()),
        ));
    }
    if metadata.len() > max_bytes {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!(
                "{label} is larger than {max_bytes} bytes: {}",
                path.display()
            ),
        ));
    }
    let file = std::fs::File::open(path)
        .map_err(|error| ErrorInfo::io(&format!("read {label}"), error))?;
    let mut bytes = Vec::new();
    file.take(max_bytes.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|error| ErrorInfo::io(&format!("read {label}"), error))?;
    if bytes.len() as u64 > max_bytes {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!(
                "{label} is larger than {max_bytes} bytes: {}",
                path.display()
            ),
        ));
    }
    Ok(bytes)
}

/// Read a bounded project JSON document as exact raw bytes.
pub(crate) fn read_project_json_bytes(path: &std::path::Path) -> Result<Vec<u8>, ErrorInfo> {
    read_bounded_file_bytes(path, "project file", MAX_PROJECT_JSON_BYTES)
}

/// Read a bounded project JSON document as UTF-8 text.
pub(crate) fn read_project_json_string(path: &std::path::Path) -> Result<String, ErrorInfo> {
    let bytes = read_project_json_bytes(path)?;
    String::from_utf8(bytes).map_err(|_| {
        ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("project file is not valid UTF-8: {}", path.display()),
        )
    })
}

/// Read a size-limited UTF-8 input file contained in the active session folder.
pub fn read_session_text_file(
    path: &std::path::Path,
    session_id: Option<&str>,
    label: &str,
    max_bytes: u64,
) -> Result<String, ErrorInfo> {
    let record = crate::active_session(session_id)?;
    let resolved = crate::session::ensure_within(&record.folder, path)?;
    let metadata = std::fs::metadata(&resolved).map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            ErrorInfo::new(
                ErrorCode::NotFound,
                format!("{label} file does not exist: {}", resolved.display()),
            )
        } else {
            ErrorInfo::io(&format!("read {label} file metadata"), error)
        }
    })?;
    if !metadata.is_file() {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("{label} file is not a regular file: {}", resolved.display()),
        ));
    }
    if metadata.len() > max_bytes {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!(
                "{label} file is larger than {max_bytes} bytes: {}",
                resolved.display()
            ),
        ));
    }
    let bytes = std::fs::read(&resolved)
        .map_err(|error| ErrorInfo::io(&format!("read {label} file"), error))?;
    String::from_utf8(bytes).map_err(|_| {
        ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("{label} file is not valid UTF-8: {}", resolved.display()),
        )
    })
}

pub fn engine_error(error: EngineError) -> ErrorInfo {
    match error {
        EngineError::Io(error) => ErrorInfo::io("project I/O", error),
        other => ErrorInfo::new(ErrorCode::InvalidArgument, other.to_string()),
    }
}

pub fn scene_error(error: SceneError) -> ErrorInfo {
    let code = match &error {
        SceneError::MissingNode { .. }
        | SceneError::MissingParent { .. }
        | SceneError::UnknownAnimation { .. }
        | SceneError::TrackMatteMissing { .. }
        | SceneError::MissingPrecomp { .. } => ErrorCode::NotFound,
        SceneError::NodeAlreadyExists { .. }
        | SceneError::NodeHasChildren { .. }
        | SceneError::DuplicateAnimation { .. }
        | SceneError::Cycle { .. }
        | SceneError::TrackMatteSelf { .. }
        | SceneError::TrackMatteNotSibling { .. }
        | SceneError::TrackMatteCycle { .. }
        | SceneError::RootHasParent { .. }
        | SceneError::ParentMismatch { .. }
        | SceneError::DuplicateRoot { .. }
        | SceneError::DuplicateChild { .. }
        | SceneError::NodeNotRoot { .. }
        | SceneError::UnlistedChild { .. }
        | SceneError::DuplicatePrecomp { .. }
        | SceneError::PrecompInUse { .. }
        | SceneError::PrecompCycle { .. }
        | SceneError::PrecompDepthExceeded { .. } => ErrorCode::InvalidState,
        _ => ErrorCode::InvalidArgument,
    };
    ErrorInfo::new(code, format!("scene error: {error}"))
}

pub fn anim_error(error: AnimError) -> ErrorInfo {
    let code = match &error {
        AnimError::UnknownTrack { .. } | AnimError::UnknownClip { .. } => ErrorCode::NotFound,
        AnimError::DuplicateTrack { .. }
        | AnimError::DuplicateClip { .. }
        | AnimError::DuplicateChannel { .. }
        | AnimError::DuplicateKeyframeTime { .. } => ErrorCode::InvalidState,
        _ => ErrorCode::InvalidArgument,
    };
    let message = match &error {
        AnimError::KeyframeOutOfRange { .. } => format!(
            "animation error: {error}; hint: extend the clip with `ninocut animation clip update` or move the keyframe with `ninocut animation keyframe update`"
        ),
        _ => format!("animation error: {error}"),
    };
    ErrorInfo::new(code, message)
}

pub fn parse_color_arg(value: &str, label: &str) -> Result<Color, ErrorInfo> {
    let hex = value.trim().strip_prefix('#').ok_or_else(|| {
        ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("{label} must be #rgb, #rgba, #rrggbb, or #rrggbbaa"),
        )
    })?;
    if !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("{label} must be #rgb, #rgba, #rrggbb, or #rrggbbaa"),
        ));
    }
    let expand = |part: &str| -> Result<u8, ErrorInfo> {
        u8::from_str_radix(part, 16).map_err(|_| {
            ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!("{label} must be #rgb, #rgba, #rrggbb, or #rrggbbaa"),
            )
        })
    };
    let (r, g, b, a) = match hex.len() {
        3 => {
            let r = expand(&hex[0..1])? * 17;
            let g = expand(&hex[1..2])? * 17;
            let b = expand(&hex[2..3])? * 17;
            (r, g, b, 255)
        }
        4 => {
            let r = expand(&hex[0..1])? * 17;
            let g = expand(&hex[1..2])? * 17;
            let b = expand(&hex[2..3])? * 17;
            let a = expand(&hex[3..4])? * 17;
            (r, g, b, a)
        }
        6 => (
            expand(&hex[0..2])?,
            expand(&hex[2..4])?,
            expand(&hex[4..6])?,
            255,
        ),
        8 => (
            expand(&hex[0..2])?,
            expand(&hex[2..4])?,
            expand(&hex[4..6])?,
            expand(&hex[6..8])?,
        ),
        _ => {
            return Err(ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!("{label} must be #rgb, #rgba, #rrggbb, or #rrggbbaa"),
            ));
        }
    };
    Ok(Color::from_srgba8(r, g, b, a))
}

pub fn parse_bool_text(value: &str, label: &str) -> Result<bool, ErrorInfo> {
    match value.trim().to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" => Ok(true),
        "false" | "0" | "no" => Ok(false),
        _ => Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("{label} must be true or false"),
        )),
    }
}

pub fn parse_rational_time(value: &str, label: &str) -> Result<Time, ErrorInfo> {
    let text = value.trim();
    if text.is_empty() {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("{label} must not be empty"),
        ));
    }
    if let Some((numerator, denominator)) = text.split_once('/') {
        let numerator = numerator.trim().parse::<i64>().map_err(|_| {
            ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!("{label} numerator must be an integer"),
            )
        })?;
        let denominator = denominator.trim().parse::<i64>().map_err(|_| {
            ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!("{label} denominator must be an integer"),
            )
        })?;
        if denominator == 0 {
            return Err(ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!("{label} denominator must not be zero"),
            ));
        }
        return Time::new(numerator, denominator).map_err(|error| {
            ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!("invalid {label}: {error}"),
            )
        });
    }
    let (sign, digits) = match text.strip_prefix('-') {
        Some(rest) => (-1i128, rest),
        None => (1i128, text.strip_prefix('+').unwrap_or(text)),
    };
    let (whole, fraction) = match digits.split_once('.') {
        Some((whole, fraction)) => (whole, fraction),
        None => (digits, ""),
    };
    if whole.is_empty() && fraction.is_empty() {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("{label} must be rational NUM/DEN or decimal seconds"),
        ));
    }
    if !whole.bytes().all(|byte| byte.is_ascii_digit())
        || !fraction.bytes().all(|byte| byte.is_ascii_digit())
        || fraction.len() > 9
    {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("{label} must be rational NUM/DEN or decimal seconds (up to 9 fractional digits)"),
        ));
    }
    let whole_value = if whole.is_empty() {
        0i128
    } else {
        whole.parse::<i128>().map_err(|_| {
            ErrorInfo::new(ErrorCode::InvalidArgument, format!("invalid {label}"))
        })?
    };
    let fraction_value = if fraction.is_empty() {
        0i128
    } else {
        fraction.parse::<i128>().map_err(|_| {
            ErrorInfo::new(ErrorCode::InvalidArgument, format!("invalid {label}"))
        })?
    };
    let mut denominator = 1i128;
    for _ in 0..fraction.len() {
        denominator *= 10;
    }
    let numerator = sign * (whole_value * denominator + fraction_value);
    let numerator = i64::try_from(numerator)
        .map_err(|_| ErrorInfo::new(ErrorCode::InvalidArgument, format!("{label} is out of range")))?;
    let denominator = i64::try_from(denominator)
        .map_err(|_| ErrorInfo::new(ErrorCode::InvalidArgument, format!("{label} is out of range")))?;
    Time::new(numerator, denominator).map_err(|error| {
        ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("invalid {label}: {error}"),
        )
    })
}

/// Resolve either a rational/decimal time flag or a frame flag.
pub fn optional_time(
    time: Option<String>,
    frame: Option<u64>,
    rate: FrameRate,
    label: &str,
) -> Result<Option<Time>, ErrorInfo> {
    match (time, frame) {
        (Some(_), Some(_)) => Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("specify either {label} or its frame form, not both"),
        )),
        (Some(value), None) => parse_rational_time(&value, label).map(Some),
        (None, Some(frame)) => Ok(Some(Time::from_frames(frame, rate))),
        (None, None) => Ok(None),
    }
}

pub fn required_time(
    time: Option<String>,
    frame: Option<u64>,
    rate: FrameRate,
    label: &str,
) -> Result<Time, ErrorInfo> {
    optional_time(time, frame, rate, label)?.ok_or_else(|| {
        ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("{label} is required (or pass its frame form)"),
        )
    })
}

pub fn parse_easing_arg(value: Option<&str>) -> Result<Easing, ErrorInfo> {
    let Some(value) = value else {
        return Ok(Easing::Linear);
    };
    ninocut_anim::parse_easing(value.trim()).map_err(|error| {
        ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!(
                "{error}; easing must be linear, step, hold, ease, ease-in, ease-out, ease-in-out, back-in, back-out, back-in-out, or cubic-bezier(x1,y1,x2,y2)"
            ),
        )
    })
}

pub fn parse_property_path(value: &str) -> Result<PropertyPath, ErrorInfo> {
    let text = value.trim();
    let path = match text {
        "transform.position" | "position" => PropertyPath::Position,
        "transform.rotation" | "rotation" => PropertyPath::Rotation,
        "transform.scale" | "scale" => PropertyPath::Scale,
        "opacity" => PropertyPath::Opacity,
        "visible" => PropertyPath::Visible,
        "fill_color" | "fill-color" | "fill" => PropertyPath::FillColor,
        "style.color" | "style_color" | "style-color" | "text_color" | "text-color" => {
            PropertyPath::StyleColor
        }
        "style.font_size" | "style_font_size" | "style-font-size" | "font_size" | "font-size" => {
            PropertyPath::FontSize
        }
        "style.letter_spacing"
        | "style_letter_spacing"
        | "style-letter-spacing"
        | "letter_spacing"
        | "letter-spacing" => PropertyPath::LetterSpacing,
        "size" => PropertyPath::Size,
        "corner_radius" | "corner-radius" => PropertyPath::CornerRadius,
        "stroke.width" | "stroke_width" | "stroke-width" => PropertyPath::StrokeWidth,
        "stroke.color" | "stroke_color" | "stroke-color" => PropertyPath::StrokeColor,
        "transform" => PropertyPath::Transform,
        _ => {
            if let Some(rest) = text.strip_prefix("effect.") {
                let mut parts = rest.split('.');
                let index_text = parts.next().unwrap_or_default();
                let field = parts.next().unwrap_or_default();
                let index = if !index_text.is_empty()
                    && index_text.bytes().all(|byte| byte.is_ascii_digit())
                {
                    index_text.parse::<usize>().ok()
                } else {
                    None
                };
                if parts.next().is_some() || index.is_none() {
                    return Err(effect_path_error(value));
                }
                let index = index.unwrap_or_default();
                match field {
                    "radius" | "blur" | "intensity" | "offset_x" | "offset_y"
                    | "brightness" | "contrast" | "saturation" => {
                        PropertyPath::GenericScalar(format!("effect.{index}.{field}"))
                    }
                    "color" => PropertyPath::GenericColor(format!("effect.{index}.{field}")),
                    _ => return Err(effect_path_error(value)),
                }
            } else if let Some(name) = text
                .strip_prefix("generic.scalar:")
                .or_else(|| text.strip_prefix("generic_scalar:"))
                .or_else(|| text.strip_prefix("generic-scalar:"))
            {
                PropertyPath::GenericScalar(name.to_owned())
            } else if let Some(name) = text
                .strip_prefix("generic.color:")
                .or_else(|| text.strip_prefix("generic_color:"))
                .or_else(|| text.strip_prefix("generic-color:"))
            {
                PropertyPath::GenericColor(name.to_owned())
            } else if let Some(name) = text
                .strip_prefix("generic.transform:")
                .or_else(|| text.strip_prefix("generic_transform:"))
                .or_else(|| text.strip_prefix("generic-transform:"))
            {
                PropertyPath::GenericTransform(name.to_owned())
            } else if let Some(name) = text
                .strip_prefix("generic.bool:")
                .or_else(|| text.strip_prefix("generic_bool:"))
                .or_else(|| text.strip_prefix("generic-bool:"))
            {
                PropertyPath::GenericBool(name.to_owned())
            } else if let Some(name) = text
                .strip_prefix("generic.vec2:")
                .or_else(|| text.strip_prefix("generic_vec2:"))
                .or_else(|| text.strip_prefix("generic-vec2:"))
            {
                PropertyPath::GenericVec2(name.to_owned())
            } else if let Some(name) = text
                .strip_prefix("generic.vec3:")
                .or_else(|| text.strip_prefix("generic_vec3:"))
                .or_else(|| text.strip_prefix("generic-vec3:"))
            {
                PropertyPath::GenericVec3(name.to_owned())
            } else if let Some(name) = text
                .strip_prefix("generic.vec4:")
                .or_else(|| text.strip_prefix("generic_vec4:"))
                .or_else(|| text.strip_prefix("generic-vec4:"))
            {
                PropertyPath::GenericVec4(name.to_owned())
            } else {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    format!(
                        "unknown property path `{value}`; use transform.position, transform.rotation, transform.scale, transform, opacity, visible, fill_color, style.color, style.font_size, style.letter_spacing, size, corner_radius, stroke.width, stroke.color, effect.<index>.<field> (radius, blur, intensity, offset_x, offset_y, brightness, contrast, saturation, color), generic.scalar:<name>, generic.color:<name>, generic.transform:<name>, generic.bool:<name>, generic.vec2:<name>, generic.vec3:<name>, or generic.vec4:<name>"
                    ),
                ));
            }
        }
    };
    path.validate().map_err(anim_error)?;
    Ok(path)
}

fn effect_path_error(value: &str) -> ErrorInfo {
    ErrorInfo::new(
        ErrorCode::InvalidArgument,
        format!(
            "unknown effect property path `{value}`; valid effect paths are effect.<index>.radius, effect.<index>.blur, effect.<index>.intensity, effect.<index>.offset_x, effect.<index>.offset_y, effect.<index>.brightness, effect.<index>.contrast, effect.<index>.saturation (scalar) or effect.<index>.color (color) with a zero-based numeric index"
        ),
    )
}

fn strip_vector_brackets(value: &str) -> &str {
    value
        .strip_prefix('[')
        .and_then(|inner| inner.strip_suffix(']'))
        .unwrap_or(value)
}

#[derive(Debug, Default, Deserialize)]
struct TransformPatch {
    position: Option<ninocut_core::Vec3>,
    rotation: Option<ninocut_core::Vec3>,
    scale: Option<ninocut_core::Vec3>,
    anchor: Option<ninocut_core::Vec2>,
}

pub fn parse_anim_value(path: &PropertyPath, value: &str) -> Result<AnimValue, ErrorInfo> {
    use ninocut_anim::ValueKind;
    let value = value.trim();
    let parsed = match path.expected_kind() {
        ValueKind::Scalar => {
            let number = value.parse::<f32>().map_err(|_| {
                ErrorInfo::new(ErrorCode::InvalidArgument, "scalar value must be a number")
            })?;
            if !number.is_finite() {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    "scalar value must be finite",
                ));
            }
            AnimValue::scalar(number)
        }
        ValueKind::Bool => AnimValue::boolean(parse_bool_text(value, "boolean value")?),
        ValueKind::Color => {
            let color = if value.starts_with('{') {
                serde_json::from_str::<Color>(value).map_err(|error| {
                    ErrorInfo::new(
                        ErrorCode::InvalidArgument,
                        format!("color JSON must contain r, g, b, and a: {error}"),
                    )
                })?
            } else {
                parse_color_arg(value, "color value")?
            };
            AnimValue::color(color)
        }
        ValueKind::Vec2 => {
            AnimValue::vec2(crate::parse_vec2(strip_vector_brackets(value), "vec2 value")?)
        }
        ValueKind::Vec3 => AnimValue::vec3(crate::parse_vec3(strip_vector_brackets(value))?),
        ValueKind::Vec4 => AnimValue::vec4(crate::parse_vec4(strip_vector_brackets(value))?),
        ValueKind::Transform => {
            let patch: TransformPatch = serde_json::from_str(value).map_err(|error| {
                ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    format!("transform value must be a JSON object with optional position, rotation, scale, and anchor: {error}"),
                )
            })?;
            let base = Transform::identity();
            let transform = Transform {
                position: patch.position.unwrap_or(base.position),
                rotation: patch.rotation.unwrap_or(base.rotation),
                scale: patch.scale.unwrap_or(base.scale),
                anchor: patch.anchor.unwrap_or(base.anchor),
            };
            AnimValue::transform(transform)
        }
    };
    if !parsed.is_finite() {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            "animation value must be finite",
        ));
    }
    if let AnimValue::Scalar { value: number } = parsed {
        match path {
            PropertyPath::FontSize if number <= 0.0 => {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    "style.font_size must be greater than 0",
                ));
            }
            PropertyPath::StrokeWidth if number < 0.0 => {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    "stroke.width must be non-negative",
                ));
            }
            _ => {}
        }
    }
    Ok(parsed)
}

pub fn finish(
    output: Output,
    command: &str,
    payload: serde_json::Value,
    human: String,
) -> Result<(), ErrorInfo> {
    if output.is_json() {
        output.success(command, &payload)
    } else {
        println!("{human}");
        Ok(())
    }
}

pub fn project_payload(
    project_file: &std::path::Path,
    session_id: Option<&str>,
) -> serde_json::Value {
    let mut payload = serde_json::json!({
        "project": project_file.display().to_string(),
    });
    crate::attach_session(&mut payload, session_id);
    payload
}

pub fn parse_frame_rate_arg(value: &str, label: &str) -> Result<FrameRate, ErrorInfo> {
    crate::parse_frame_rate(value).map_err(|error| {
        ErrorInfo::new(ErrorCode::InvalidArgument, format!("invalid {label}: {}", error.message))
    })
}
