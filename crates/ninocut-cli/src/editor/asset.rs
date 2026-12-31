//! Project asset management: list, import, remove, relink, and info.

use std::collections::BTreeMap;
use std::io::{BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use ninocut_core::{AssetId, ErrorCode, ErrorInfo};
use serde_json::json;
use sha2::{Digest, Sha256};

use crate::editor::common::{
    finish, load_project, parse_asset_id, project_payload, save_project,
};
use crate::editor_cli::AssetCommand;
use crate::output::Output;

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Per-file SHA-256 limit shared with project context asset summaries.
pub(crate) const MAX_ASSET_HASH_BYTES: u64 = 64 * 1024 * 1024;
/// Aggregate SHA-256 byte budget shared with project context asset summaries.
pub(crate) const MAX_ASSET_HASH_TOTAL_BYTES: u64 = 512 * 1024 * 1024;

const SUPPORTED_ASSET_EXTENSIONS: &[&str] = &[
    "png", "gif", "webp", "jpg", "jpeg", "bmp", "dds", "ktx2", "tga", "ico", "cur", "xbm", "xpm", "pcx", "pict", "pct", "dpx", "cin", "emf", "wmf", "xwd", "ras", "sun", "sgi", "rgb", "bw", "rgba", "tif", "tiff", "exr", "hdr", "pic",
    "icns", "avif", "heic", "heif", "qoi", "jxl", "jp2", "j2k", "j2c", "jph", "pnm", "ppm", "pgm", "pbm", "pam", "psd", "glb", "gltf", "mp4", "mkv", "webm", "avi", "mov", "mxf", "apv", "m2v", "mpv", "m1v", "ogv", "ivf", "h264", "hevc", "h265", "ts", "flv",
    "wav", "aiff", "aif", "aifc", "caf", "mp3", "ac3", "ec3", "wv", "flac", "ogg", "oga", "opus", "m4a",
];
const SUPPORTED_ASSET_EXTENSION_LIST: &str =
    "png, gif, webp, jpg, jpeg, bmp, dds, ktx2, tga, ico, cur, xbm, xpm, pcx, pict, pct, dpx, cin, emf, wmf, xwd, ras, sun, sgi, rgb, bw, rgba, tif, tiff, exr, hdr, pic, icns, avif, heic, heif, qoi, jxl, jp2, j2k, j2c, jph, pnm, ppm, pgm, pbm, pam, psd, glb, gltf, mp4, mkv, webm, avi, mov, mxf, apv, m2v, mpv, m1v, ogv, ivf, h264, hevc, h265, ts, flv, wav, aiff, aif, aifc, caf, mp3, ac3, ec3, wv, flac, ogg, oga, opus, or m4a";

fn extension_of(path: &str) -> Option<String> {
    Path::new(path)
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase)
}

pub(crate) fn asset_kind(relative: &str) -> &'static str {
    match extension_of(relative).as_deref() {
        Some("png") => "image",
        Some("gif") => "image_gif",
        Some("webp") => "image_webp",
        Some("jpg" | "jpeg") => "image_jpeg",
        Some("bmp") => "image_bmp",
        Some("dds") => "image_dds",
        Some("ktx2") => "image_ktx2",
        Some("tga") => "image_tga",
        Some("ico") => "image_ico",
        Some("cur") => "image_cur",
        Some("xbm") => "image_xbm",
        Some("xpm") => "image_xpm",
        Some("pcx") => "image_pcx",
        Some("pict" | "pct") => "image_pict",
        Some("xwd") => "image_xwd",
        Some("dpx") => "image_dpx",
        Some("cin") => "image_cineon",
        Some("emf") => "image_emf",
        Some("wmf") => "image_wmf",
        Some("ras" | "sun") => "image_sunraster",
        Some("sgi" | "rgb" | "bw" | "rgba") => "image_sgi",
        Some("tif" | "tiff") => "image_tiff",
        Some("exr") => "image_exr",
        Some("hdr" | "pic") => "image_hdr",
        Some("icns") => "image_icns",
        Some("avif") => "image_avif",
        Some("heic") => "image_heic",
        Some("heif") => "image_heif",
        Some("qoi") => "image_qoi",
        Some("jxl") => "image_jxl",
        Some("jp2" | "j2k" | "j2c" | "jph") => "image_jpeg2000",
        Some("pnm" | "ppm" | "pgm" | "pbm" | "pam") => "image_netpbm",
        Some("psd") => "image_psd",
        Some("glb" | "gltf") => "mesh",
        Some("mp4") => "video_mp4",
        Some("mkv") => "video_mkv",
        Some("webm") => "video_webm",
        Some("avi") => "video_avi",
        Some("mov") => "video_mov",
        Some("mxf") => "video_mxf",
        Some("apv") => "video_apv",
        Some("m1v") => "video_mpeg1",
        Some("m2v" | "mpv") => "video_mpeg2",
        Some("ogv") => "video_ogv",
        Some("ivf") => "video_ivf",
        Some("h264") => "video_h264",
        Some("hevc" | "h265") => "video_hevc",
        Some("ts") => "video_mpegts",
        Some("flv") => "video_flv",
        Some("wav") => "audio_wav",
        Some("aiff" | "aif" | "aifc") => "audio_aiff",
        Some("caf") => "audio_caf",
        Some("mp3") => "audio_mp3",
        Some("ac3") => "audio_ac3",
        Some("ec3") => "audio_eac3",
        Some("wv") => "audio_wavpack",
        Some("flac") => "audio_flac",
        Some("ogg" | "oga") => "audio_ogg",
        Some("opus") => "audio_opus",
        Some("m4a") => "audio_m4a",
        _ => "unsupported",
    }
}

fn ensure_supported_extension(relative: &str, label: &str) -> Result<(), ErrorInfo> {
    let extension = extension_of(relative).ok_or_else(|| {
        ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!(
                "{label} `{relative}` has no file extension; expected {SUPPORTED_ASSET_EXTENSION_LIST}"
            ),
        )
    })?;
    if !SUPPORTED_ASSET_EXTENSIONS.contains(&extension.as_str()) {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!(
                "{label} `{relative}` has unsupported extension `{extension}`; expected {SUPPORTED_ASSET_EXTENSION_LIST}"
            ),
        ));
    }
    Ok(())
}

fn normalize_relative_path(value: &str) -> Result<String, ErrorInfo> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            "asset path must not be empty",
        ));
    }
    if trimmed.starts_with('/') || trimmed.starts_with('\\') {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            "asset path must be relative",
        ));
    }
    let normalized = trimmed.replace('\\', "/");
    let mut parts = Vec::new();
    for part in normalized.split('/') {
        if part.is_empty() || part == "." || part == ".." {
            return Err(ErrorInfo::new(
                ErrorCode::InvalidArgument,
                "asset path must contain only normal relative path segments",
            ));
        }
        if part.contains(':') || part.chars().any(char::is_control) {
            return Err(ErrorInfo::new(
                ErrorCode::InvalidArgument,
                "asset path contains characters that are not portable",
            ));
        }
        parts.push(part);
    }
    if parts.is_empty() {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            "asset path must not be empty",
        ));
    }
    Ok(parts.join("/"))
}

fn validate_filename(value: &str) -> Result<String, ErrorInfo> {
    let name = value.trim();
    if name.is_empty()
        || name == "."
        || name == ".."
        || name.starts_with('.')
        || name.contains('/')
        || name.contains('\\')
        || name.chars().any(char::is_control)
        || name.chars().any(|character| matches!(character, '<' | '>' | ':' | '"' | '|' | '?' | '*'))
    {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("invalid asset file name `{value}`: use one portable file name without path separators"),
        ));
    }
    ensure_supported_extension(name, "asset file name")?;
    Ok(name.to_owned())
}

fn sanitize_source_filename(source: &Path) -> Result<String, ErrorInfo> {
    let raw = source
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| {
            ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!("source file has no portable file name: {}", source.display()),
            )
        })?;
    let extension = extension_of(raw).ok_or_else(|| {
        ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!(
                "source file has no extension; expected {SUPPORTED_ASSET_EXTENSION_LIST}: {}",
                source.display()
            ),
        )
    })?;
    if !SUPPORTED_ASSET_EXTENSIONS.contains(&extension.as_str()) {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!(
                "unsupported asset extension `{extension}`; expected {SUPPORTED_ASSET_EXTENSION_LIST}"
            ),
        ));
    }
    let stem = Path::new(raw)
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("asset");
    let mut sanitized = String::new();
    for character in stem.chars() {
        if character.is_ascii_alphanumeric() || matches!(character, '.' | '_' | '-') {
            sanitized.push(character);
        } else {
            sanitized.push('-');
        }
    }
    let sanitized = sanitized.trim_matches(|character| character == '.' || character == '-' || character == '_');
    let sanitized = if sanitized.is_empty() {
        "asset"
    } else {
        sanitized
    };
    let candidate = format!("{sanitized}.{extension}");
    validate_filename(&candidate)
}

fn canonical_project_dir(project_file: &Path) -> Result<PathBuf, ErrorInfo> {
    let directory = project_file.parent().unwrap_or_else(|| Path::new("."));
    std::fs::canonicalize(directory)
        .map_err(|error| ErrorInfo::io("resolve project directory", error))
}

fn resolve_relative_in_project(
    project_dir: &Path,
    relative: &str,
    must_exist: bool,
) -> Result<PathBuf, ErrorInfo> {
    if must_exist {
        let candidate = project_dir.join(relative);
        let canonical_dir = std::fs::canonicalize(project_dir)
            .map_err(|error| ErrorInfo::io("resolve project directory", error))?;
        let canonical = std::fs::canonicalize(&candidate).map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                ErrorInfo::new(
                    ErrorCode::NotFound,
                    format!("asset file does not exist: {}", candidate.display()),
                )
            } else {
                ErrorInfo::io("resolve asset file", error)
            }
        })?;
        if !crate::session::is_within(&canonical_dir, &canonical) {
            return Err(ErrorInfo::new(
                ErrorCode::InvalidState,
                format!("asset file escapes the project directory: {relative}"),
            ));
        }
        Ok(candidate)
    } else {
        Ok(project_dir.join(relative))
    }
}

fn hash_file(path: &Path) -> Result<(String, u64), ErrorInfo> {
    let file = std::fs::File::open(path)
        .map_err(|error| ErrorInfo::io("open asset file", error))?;
    let mut reader = BufReader::new(file);
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    let mut size = 0u64;
    loop {
        let read = reader
            .read(&mut buffer)
            .map_err(|error| ErrorInfo::io("read asset file", error))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
        size += read as u64;
    }
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(hex, "{byte:02x}");
    }
    Ok((hex, size))
}

fn sha256_file_capped(path: &Path, max_bytes: u64) -> Option<(String, u64)> {
    let file = std::fs::File::open(path).ok()?;
    let mut reader = file.take(max_bytes.saturating_add(1));
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        let read = reader.read(&mut buffer).ok()?;
        if read == 0 {
            break;
        }
        total += read as u64;
        if total > max_bytes {
            return None;
        }
        hasher.update(&buffer[..read]);
    }
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(hex, "{byte:02x}");
    }
    Some((hex, total))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum AssetHashOutcome {
    Hashed(String),
    SkippedSize,
    SkippedBudget,
    Unreadable,
}

pub(crate) struct AssetHashCache {
    max_file_bytes: u64,
    remaining: u64,
    cache: BTreeMap<PathBuf, AssetHashOutcome>,
    canonical_paths: BTreeMap<PathBuf, PathBuf>,
}

impl AssetHashCache {
    pub(crate) fn new() -> Self {
        Self {
            max_file_bytes: MAX_ASSET_HASH_BYTES,
            remaining: MAX_ASSET_HASH_TOTAL_BYTES,
            cache: BTreeMap::new(),
            canonical_paths: BTreeMap::new(),
        }
    }

    pub(crate) fn hash(&mut self, path: &Path, size: u64) -> AssetHashOutcome {
        let key = if let Some(cached) = self.canonical_paths.get(path) {
            cached.clone()
        } else {
            let canonical = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
            self.canonical_paths
                .insert(path.to_path_buf(), canonical.clone());
            canonical
        };
        if let Some(cached) = self.cache.get(&key) {
            return cached.clone();
        }
        let outcome = if size > self.max_file_bytes {
            AssetHashOutcome::SkippedSize
        } else if size > self.remaining {
            AssetHashOutcome::SkippedBudget
        } else {
            let cap = self.remaining.min(self.max_file_bytes);
            match sha256_file_capped(path, cap) {
                Some((hash, bytes)) => {
                    self.remaining = self.remaining.saturating_sub(bytes);
                    AssetHashOutcome::Hashed(hash)
                }
                None => AssetHashOutcome::Unreadable,
            }
        };
        self.cache.insert(key, outcome.clone());
        outcome
    }
}

fn copy_atomically(source: &Path, destination: &Path) -> Result<(), ErrorInfo> {
    let parent = destination.parent().ok_or_else(|| {
        ErrorInfo::new(ErrorCode::InvalidArgument, "asset destination has no parent directory")
    })?;
    std::fs::create_dir_all(parent)
        .map_err(|error| ErrorInfo::io("create project assets directory", error))?;
    let name = destination
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("asset");
    let counter = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let temporary = parent.join(format!(
        ".{name}.tmp-{}-{counter}",
        std::process::id()
    ));
    let result = (|| -> Result<(), ErrorInfo> {
        let source_file = std::fs::File::open(source)
            .map_err(|error| ErrorInfo::io("open asset source", error))?;
        let mut reader = BufReader::new(source_file);
        let temp_file = std::fs::File::create(&temporary)
            .map_err(|error| ErrorInfo::io("create temporary asset file", error))?;
        let mut writer = std::io::BufWriter::new(temp_file);
        let mut buffer = [0u8; 64 * 1024];
        loop {
            let read = reader
                .read(&mut buffer)
                .map_err(|error| ErrorInfo::io("read asset source", error))?;
            if read == 0 {
                break;
            }
            writer
                .write_all(&buffer[..read])
                .map_err(|error| ErrorInfo::io("write temporary asset file", error))?;
        }
        writer
            .flush()
            .map_err(|error| ErrorInfo::io("flush temporary asset file", error))?;
        writer
            .get_ref()
            .sync_all()
            .map_err(|error| ErrorInfo::io("sync temporary asset file", error))?;
        drop(writer);
        std::fs::rename(&temporary, destination)
            .map_err(|error| ErrorInfo::io("finish asset import", error))?;
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    result
}

pub(crate) fn asset_references(project: &ninocut_engine::Project, asset: &AssetId) -> Vec<serde_json::Value> {
    let mut references = Vec::new();
    for reference in project.scene.asset_references() {
        if &reference.asset == asset {
            let mut entry = json!({
                "kind": if reference.precomp.is_some() { "precomp_node" } else { "node" },
                "node": reference.node.to_string(),
                "usage": reference.usage,
            });
            if let Some(precomp) = &reference.precomp {
                entry["precomp"] = json!(precomp.to_string());
            }
            references.push(entry);
        }
    }
    if let Some(timeline) = &project.timeline {
        for track in &timeline.tracks {
            for clip in &track.clips {
                if clip.asset.as_ref() == Some(asset) {
                    references.push(json!({
                        "kind": "timeline_clip",
                        "track": track.id.to_string(),
                        "clip": clip.id.to_string(),
                    }));
                }
            }
        }
    }
    references
}

fn asset_reference_map(project: &ninocut_engine::Project) -> BTreeMap<String, Vec<serde_json::Value>> {
    let mut references: BTreeMap<String, Vec<serde_json::Value>> = BTreeMap::new();
    for reference in project.scene.asset_references() {
        let mut entry = json!({
            "kind": if reference.precomp.is_some() { "precomp_node" } else { "node" },
            "node": reference.node.to_string(),
            "usage": reference.usage,
        });
        if let Some(precomp) = &reference.precomp {
            entry["precomp"] = json!(precomp.to_string());
        }
        references
            .entry(reference.asset.to_string())
            .or_default()
            .push(entry);
    }
    if let Some(timeline) = &project.timeline {
        for track in &timeline.tracks {
            for clip in &track.clips {
                if let Some(asset) = &clip.asset {
                    references.entry(asset.to_string()).or_default().push(json!({
                        "kind": "timeline_clip",
                        "track": track.id.to_string(),
                        "clip": clip.id.to_string(),
                    }));
                }
            }
        }
    }
    references
}

fn entry_json(
    project_dir: &Path,
    asset: &AssetId,
    relative: &str,
    references: &[serde_json::Value],
    hash_cache: &mut AssetHashCache,
) -> serde_json::Value {
    let path = project_dir.join(relative);
    if !crate::editor::project::safe_relative_asset_path(relative)
        || !ninocut_engine::asset_path_is_contained(project_dir, relative)
    {
        return json!({
            "id": asset.to_string(),
            "path": relative,
            "absolute_path": path.display().to_string(),
            "kind": asset_kind(relative),
            "exists": false,
            "rejected": true,
            "rejection_code": "asset_path_escapes_project",
            "size_bytes": serde_json::Value::Null,
            "sha256": serde_json::Value::Null,
            "references": references,
        });
    }
    let metadata = std::fs::metadata(&path).ok();
    let exists = metadata.as_ref().is_some_and(std::fs::Metadata::is_file);
    let size_bytes = metadata.filter(std::fs::Metadata::is_file).map(|m| m.len());
    let mut hash_skipped_size = false;
    let mut hash_skipped_budget = false;
    let sha256 = if exists {
        match hash_cache.hash(&path, size_bytes.unwrap_or(0)) {
            AssetHashOutcome::Hashed(hash) => Some(hash),
            AssetHashOutcome::SkippedSize => {
                hash_skipped_size = true;
                None
            }
            AssetHashOutcome::SkippedBudget => {
                hash_skipped_budget = true;
                None
            }
            AssetHashOutcome::Unreadable => None,
        }
    } else {
        None
    };
    let mut entry = json!({
        "id": asset.to_string(),
        "path": relative,
        "absolute_path": path.display().to_string(),
        "kind": asset_kind(relative),
        "exists": exists,
        "size_bytes": size_bytes,
        "sha256": sha256,
        "references": references,
    });
    if hash_skipped_size {
        entry["sha256_skipped_size_limit"] = json!(true);
    }
    if hash_skipped_budget {
        entry["sha256_skipped_byte_budget"] = json!(true);
    }
    entry
}

pub fn dispatch(
    command: AssetCommand,
    session_id: Option<&str>,
    output: Output,
) -> Result<(), ErrorInfo> {
    match command {
        AssetCommand::List {
            project: project_arg,
        } => {
            let (project_file, project) = load_project(project_arg.project, session_id)?;
            let project_dir = project_file.parent().unwrap_or_else(|| Path::new("."));
            let references = asset_reference_map(&project);
            let mut hash_cache = AssetHashCache::new();
            let mut assets = Vec::new();
            for (asset, relative) in &project.assets {
                let asset_references = references
                    .get(asset.as_str())
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                assets.push(entry_json(
                    project_dir,
                    asset,
                    relative,
                    asset_references,
                    &mut hash_cache,
                ));
            }
            let count = assets.len();
            let mut payload = project_payload(&project_file, session_id);
            payload["assets"] = json!(assets);
            payload["count"] = json!(count);
            if output.is_json() {
                output.success("asset.list", &payload)
            } else if assets.is_empty() {
                println!("no assets in {}", project_file.display());
                Ok(())
            } else {
                for entry in &assets {
                    println!(
                        "{} {} ({}) exists={} size={} refs={}",
                        entry["id"].as_str().unwrap_or("?"),
                        entry["path"].as_str().unwrap_or("?"),
                        entry["kind"].as_str().unwrap_or("?"),
                        entry["exists"],
                        entry["size_bytes"],
                        entry["references"].as_array().map_or(0, Vec::len)
                    );
                }
                Ok(())
            }
        }
        AssetCommand::Import {
            source,
            id,
            filename,
            overwrite,
            project: project_arg,
        } => {
            let (project_file, mut project) = load_project(project_arg.project, session_id)?;
            let record = crate::active_session(session_id)?;
            let source = crate::session::ensure_within(&record.folder, &source)?;
            let asset_id = parse_asset_id(&id)?;
            let source_metadata = std::fs::metadata(&source).map_err(|error| {
                if error.kind() == std::io::ErrorKind::NotFound {
                    ErrorInfo::new(
                        ErrorCode::NotFound,
                        format!("asset source does not exist: {}", source.display()),
                    )
                } else {
                    ErrorInfo::io("read asset source metadata", error)
                }
            })?;
            if !source_metadata.is_file() {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    format!("asset source is not a regular file: {}", source.display()),
                ));
            }
            let file_name = match filename {
                Some(value) => validate_filename(&value)?,
                None => sanitize_source_filename(&source)?,
            };
            let relative = format!("assets/{file_name}");
            if let Some(existing) = project.assets.get(&asset_id) {
                if existing != &relative && !overwrite {
                    return Err(ErrorInfo::new(
                        ErrorCode::InvalidState,
                        format!(
                            "asset `{asset_id}` already maps to `{existing}`; pass --overwrite to replace the mapping"
                        ),
                    ));
                }
            }
            let project_dir = project_file.parent().unwrap_or_else(|| Path::new("."));
            let destination = project_dir.join("assets").join(&file_name);
            let canonical_source = std::fs::canonicalize(&source)
                .map_err(|error| ErrorInfo::io("resolve asset source", error))?;
            let destination_exists = destination.is_file();
            let same_as_source = destination_exists
                && std::fs::canonicalize(&destination)
                    .map(|canonical| canonical == canonical_source)
                    .unwrap_or(false);
            let (source_sha256, source_size) = hash_file(&source)?;
            let mut copied = false;
            let mut reused = false;
            let mut overwritten = false;
            if same_as_source {
                reused = true;
            } else if destination_exists {
                let (existing_sha256, existing_size) = hash_file(&destination)?;
                if existing_sha256 == source_sha256 && existing_size == source_size {
                    reused = true;
                } else if !overwrite {
                    return Err(ErrorInfo::new(
                        ErrorCode::InvalidState,
                        format!(
                            "asset destination `{}` already exists with different content; pass --overwrite or --filename",
                            destination.display()
                        ),
                    ));
                } else {
                    copy_atomically(&source, &destination)?;
                    copied = true;
                    overwritten = true;
                }
            } else {
                copy_atomically(&source, &destination)?;
                copied = true;
            }
            let previous_path = project.assets.insert(asset_id.clone(), relative.clone());
            save_project(&project_file, &project, session_id)?;
            let mut payload = project_payload(&project_file, session_id);
            payload["id"] = json!(asset_id.to_string());
            payload["path"] = json!(relative);
            payload["absolute_path"] = json!(destination.display().to_string());
            payload["source"] = json!(source.display().to_string());
            payload["kind"] = json!(asset_kind(&relative));
            payload["size_bytes"] = json!(source_size);
            payload["sha256"] = json!(source_sha256);
            payload["copied"] = json!(copied);
            payload["reused"] = json!(reused);
            payload["overwritten"] = json!(overwritten);
            payload["previous_path"] = json!(previous_path);
            payload["assets"] = json!(project.assets.len());
            finish(
                output,
                "asset.import",
                payload,
                format!(
                    "imported asset `{asset_id}` from {} to {}{}",
                    source.display(),
                    relative,
                    if copied {
                        if overwritten { " (overwritten)" } else { "" }
                    } else {
                        " (reused existing bytes)"
                    }
                ),
            )
        }
        AssetCommand::Remove {
            asset,
            delete_file,
            force,
            project: project_arg,
        } => {
            let (project_file, mut project) = load_project(project_arg.project, session_id)?;
            let asset_id = parse_asset_id(&asset)?;
            let relative = project.assets.get(&asset_id).cloned().ok_or_else(|| {
                ErrorInfo::new(
                    ErrorCode::NotFound,
                    format!("asset `{asset_id}` does not exist"),
                )
            })?;
            let references = asset_references(&project, &asset_id);
            if !references.is_empty() && !force {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidState,
                    format!(
                        "asset `{asset_id}` is referenced {} time(s); pass --force to remove the mapping anyway",
                        references.len()
                    ),
                ));
            }
            project.assets.remove(&asset_id);
            let mut deleted = false;
            let mut delete_skipped = None;
            if delete_file {
                let still_used = project.assets.values().any(|other| other == &relative);
                if still_used {
                    delete_skipped = Some("another asset id maps to the same file");
                } else if !relative.starts_with("assets/") {
                    delete_skipped = Some("mapped path is outside the assets/ directory");
                } else {
                    let project_dir = project_file.parent().unwrap_or_else(|| Path::new("."));
                    let assets_dir = canonical_project_dir(&project_file)?.join("assets");
                    let candidate = resolve_relative_in_project(project_dir, &relative, true)?;
                    let canonical = std::fs::canonicalize(&candidate)
                        .map_err(|error| ErrorInfo::io("resolve asset file", error))?;
                    if !crate::session::is_within(&assets_dir, &canonical) {
                        delete_skipped = Some("mapped path escapes the assets/ directory");
                    } else {
                        std::fs::remove_file(&canonical)
                            .map_err(|error| ErrorInfo::io("delete asset file", error))?;
                        deleted = true;
                    }
                }
            }
            save_project(&project_file, &project, session_id)?;
            let mut payload = project_payload(&project_file, session_id);
            payload["id"] = json!(asset_id.to_string());
            payload["removed"] = json!(true);
            payload["path"] = json!(relative);
            payload["references"] = json!(references);
            payload["deleted_file"] = json!(deleted);
            payload["delete_skipped"] = json!(delete_skipped);
            payload["assets"] = json!(project.assets.len());
            finish(
                output,
                "asset.remove",
                payload,
                format!(
                    "removed asset `{asset_id}`{}",
                    if deleted { " and deleted its file" } else { "" }
                ),
            )
        }
        AssetCommand::Relink {
            asset,
            path,
            project: project_arg,
        } => {
            let (project_file, mut project) = load_project(project_arg.project, session_id)?;
            let asset_id = parse_asset_id(&asset)?;
            if !project.assets.contains_key(&asset_id) {
                return Err(ErrorInfo::new(
                    ErrorCode::NotFound,
                    format!("asset `{asset_id}` does not exist"),
                ));
            }
            let relative = normalize_relative_path(&path)?;
            ensure_supported_extension(&relative, "asset path")?;
            let project_dir = project_file.parent().unwrap_or_else(|| Path::new("."));
            let resolved = resolve_relative_in_project(project_dir, &relative, true)?;
            if !resolved.is_file() {
                return Err(ErrorInfo::new(
                    ErrorCode::NotFound,
                    format!("asset file does not exist: {}", resolved.display()),
                ));
            }
            let previous = project
                .assets
                .insert(asset_id.clone(), relative.clone());
            save_project(&project_file, &project, session_id)?;
            let mut payload = project_payload(&project_file, session_id);
            payload["id"] = json!(asset_id.to_string());
            payload["path"] = json!(relative);
            payload["previous_path"] = json!(previous);
            payload["absolute_path"] = json!(resolved.display().to_string());
            payload["relinked"] = json!(true);
            finish(
                output,
                "asset.relink",
                payload,
                format!("relinked asset `{asset_id}` to {relative}"),
            )
        }
        AssetCommand::Info {
            asset,
            project: project_arg,
        } => {
            let (project_file, project) = load_project(project_arg.project, session_id)?;
            let asset_id = parse_asset_id(&asset)?;
            let relative = project.assets.get(&asset_id).cloned().ok_or_else(|| {
                ErrorInfo::new(
                    ErrorCode::NotFound,
                    format!("asset `{asset_id}` does not exist"),
                )
            })?;
            let project_dir = project_file.parent().unwrap_or_else(|| Path::new("."));
            let references = asset_references(&project, &asset_id);
            let mut hash_cache = AssetHashCache::new();
            let entry = entry_json(
                project_dir,
                &asset_id,
                &relative,
                &references,
                &mut hash_cache,
            );
            let mut payload = project_payload(&project_file, session_id);
            payload["asset"] = entry.clone();
            payload["references"] = entry["references"].clone();
            if let (Some(target), Some(source)) = (payload.as_object_mut(), entry.as_object()) {
                for (key, value) in source {
                    if key != "references" {
                        target.insert(key.clone(), value.clone());
                    }
                }
            }
            if output.is_json() {
                output.success("asset.info", &payload)
            } else {
                println!(
                    "asset `{}` {} ({}) exists={} size={} sha256={}",
                    asset_id,
                    relative,
                    asset_kind(&relative),
                    entry["exists"],
                    entry["size_bytes"],
                    entry["sha256"]
                );
                Ok(())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_root(label: &str) -> PathBuf {
        let unique = TEST_TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "ninocut-asset-cache-{}-{unique}-{label}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("create test root");
        root
    }

    fn cache(max_file_bytes: u64, total_bytes: u64) -> AssetHashCache {
        AssetHashCache {
            max_file_bytes,
            remaining: total_bytes,
            cache: BTreeMap::new(),
            canonical_paths: BTreeMap::new(),
        }
    }

    #[test]
    fn hash_cache_deduplicates_canonical_paths_within_budget() {
        let root = temp_root("dedup");
        let nested = root.join("nested");
        std::fs::create_dir_all(&nested).expect("create nested dir");
        let file = nested.join("a.png");
        std::fs::write(&file, b"12345678").expect("write asset");
        let alias = nested.join(".").join("a.png");
        let other = root.join("other.png");
        std::fs::write(&other, b"abcdefgh").expect("write other asset");
        let expected = sha256_file_capped(&file, 8).expect("hash asset").0;

        let mut cache = cache(8, 8);
        assert_eq!(cache.hash(&file, 8), AssetHashOutcome::Hashed(expected.clone()));
        // The alias canonicalizes to the same file and stays cached even after
        // the aggregate byte budget has been spent.
        assert_eq!(cache.hash(&alias, 8), AssetHashOutcome::Hashed(expected));
        assert_eq!(cache.hash(&other, 8), AssetHashOutcome::SkippedBudget);

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn hash_cache_skips_oversized_unreadable_and_over_budget_files() {
        let root = temp_root("limits");
        let big = root.join("big.png");
        std::fs::write(&big, b"12345678").expect("write big asset");
        let small = root.join("small.png");
        std::fs::write(&small, b"1234").expect("write small asset");
        let medium = root.join("medium.png");
        std::fs::write(&medium, b"123456").expect("write medium asset");
        let missing = root.join("missing.png");

        assert_eq!(sha256_file_capped(&big, 4), None);
        let mut cache = cache(6, 5);
        assert_eq!(cache.hash(&big, 8), AssetHashOutcome::SkippedSize);
        assert_eq!(cache.hash(&missing, 1), AssetHashOutcome::Unreadable);
        let small_hash = sha256_file_capped(&small, 4).expect("hash small asset").0;
        assert_eq!(cache.hash(&small, 4), AssetHashOutcome::Hashed(small_hash));
        // 4 of 5 budget bytes are spent; a 6-byte file would exceed the
        // remaining budget and is skipped without a partial hash.
        assert_eq!(cache.hash(&medium, 6), AssetHashOutcome::SkippedBudget);

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn entry_json_reports_hash_skip_flags_without_partial_hashes() {
        let root = temp_root("entry");
        let assets = root.join("assets");
        std::fs::create_dir_all(&assets).expect("create assets dir");
        std::fs::write(assets.join("a.png"), b"12345678").expect("write asset");
        let asset = AssetId::new("logo").expect("asset id");

        let mut size_limited = cache(4, 8);
        let entry = entry_json(&root, &asset, "assets/a.png", &[], &mut size_limited);
        assert_eq!(entry["exists"], true);
        assert_eq!(entry["size_bytes"], 8);
        assert!(entry["sha256"].is_null());
        assert_eq!(entry["sha256_skipped_size_limit"], true);
        assert!(entry.get("sha256_skipped_byte_budget").is_none());

        let mut budget_limited = cache(8, 4);
        let entry = entry_json(&root, &asset, "assets/a.png", &[], &mut budget_limited);
        assert!(entry["sha256"].is_null());
        assert!(entry.get("sha256_skipped_size_limit").is_none());
        assert_eq!(entry["sha256_skipped_byte_budget"], true);

        let _ = std::fs::remove_dir_all(root);
    }
}
