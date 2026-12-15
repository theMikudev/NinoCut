//! OTIO timeline import into a NinoCut project.

use std::collections::BTreeMap;
use std::path::Path;

use ninocut_anim::Timeline as AnimTimeline;
use ninocut_core::AssetId;
use ninocut_engine::Project;
use ninocut_otio::io::{import_timeline, OtioWarning};
use ninocut_otio::media::MediaPolicy;

#[derive(Debug)]
pub struct ImportedTimeline {
    pub timeline: AnimTimeline,
    pub assets: BTreeMap<AssetId, String>,
    pub warnings: Vec<OtioWarning>,
    pub copied_media: usize,
    pub missing_media: usize,
}

pub fn import_into_project(
    project_path: &Path,
    otio_path: &Path,
) -> Result<ImportedTimeline, String> {
    let raw = std::fs::read_to_string(otio_path)
        .map_err(|error| format!("read OTIO document {}: {error}", otio_path.display()))?;
    let imported = import_timeline(&raw).map_err(|error| format!("parse OTIO: {error}"))?;
    let mut converted = ninocut_otio::to_timeline(&imported.timeline)
        .map_err(|error| format!("convert OTIO timeline: {error}"))?;
    converted.warnings.splice(0..0, imported.warnings);

    let mut project = Project::load(project_path)
        .map_err(|error| format!("load project {}: {error}", project_path.display()))?;
    let project_directory = project_path.parent().unwrap_or_else(|| Path::new("."));
    let otio_directory = otio_path.parent().unwrap_or_else(|| Path::new("."));
    let policy = MediaPolicy::rooted(otio_directory);
    let assets_directory = project_directory.join("assets");
    let mut assets = BTreeMap::new();
    let mut copied_media = 0usize;
    let mut missing_media = 0usize;
    for (asset, target) in &converted.assets {
        let resolved = match policy.resolve(target) {
            Ok(path) => path,
            Err(error) => {
                converted.warnings.push(OtioWarning::new(
                    ninocut_otio::io::WarningCode::MissingAsset,
                    target.clone(),
                    format!("asset `{asset}` could not be resolved: {error}"),
                ));
                missing_media += 1;
                continue;
            }
        };
        if !resolved.is_file() {
            converted.warnings.push(OtioWarning::new(
                ninocut_otio::io::WarningCode::MissingAsset,
                target.clone(),
                format!("asset `{asset}` points at a missing file {}", resolved.display()),
            ));
            missing_media += 1;
            continue;
        }
        let file_name = resolved
            .file_name()
            .and_then(|name| name.to_str())
            .filter(|name| !name.is_empty())
            .ok_or_else(|| format!("asset `{asset}` has no usable file name"))?;
        std::fs::create_dir_all(&assets_directory)
            .map_err(|error| format!("create project assets: {error}"))?;
        let destination = assets_directory.join(file_name);
        if destination != resolved {
            copy_if_changed(&resolved, &destination)?;
            copied_media += 1;
        }
        let relative = Path::new("assets")
            .join(file_name)
            .to_string_lossy()
            .replace('\\', "/");
        assets.insert(asset.clone(), relative);
    }
    project.assets.extend(assets.clone());
    project.timeline = Some(converted.timeline.clone());
    project
        .save(project_path)
        .map_err(|error| format!("save project: {error}"))?;
    Ok(ImportedTimeline {
        timeline: converted.timeline,
        assets,
        warnings: converted.warnings,
        copied_media,
        missing_media,
    })
}

fn copy_if_changed(source: &Path, destination: &Path) -> Result<(), String> {
    if destination.is_file() {
        let source_bytes = std::fs::read(source)
            .map_err(|error| format!("read {}: {error}", source.display()))?;
        let destination_bytes = std::fs::read(destination)
            .map_err(|error| format!("read {}: {error}", destination.display()))?;
        if source_bytes == destination_bytes {
            return Ok(());
        }
    }
    let temporary = destination.with_extension("importing");
    std::fs::copy(source, &temporary)
        .map_err(|error| format!("copy {}: {error}", source.display()))?;
    std::fs::rename(&temporary, destination)
        .map_err(|error| format!("move imported media: {error}"))?;
    Ok(())
}

