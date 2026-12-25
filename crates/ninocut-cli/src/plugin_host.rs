//! CLI plugin host for per-node WASM effect attachments.
//!
//! Loads enabled registry plugins up front, validates each node effect's
//! initial JSON params through the installed manifest, and caches one
//! `WasmEffect` instance per `(plugin id, node id, effect index)` so stateful
//! plugins preserve guest state across sequential frames of one render
//! invocation. Incoming frame params, including keyframed scalar, bool,
//! color, vec2, vec3, and vec4 node plugin effect parameters sampled by the
//! engine, are compiled on each apply, caching only the last serialized JSON
//! and compiled bytes per entry. Complex params (curve, gradient, lut, matrix,
//! path) and enum option names remain static and must be supplied through
//! static JSON params.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::PathBuf;

use ninocut_core::{ErrorCode, ErrorInfo, FrameRate, NodeId, Rect};
use ninocut_plugins::{
    EffectFrameContext, EffectInput, EffectInputV2, EffectLimits, HostError, InstalledPlugin,
    PluginError, PluginManifest, PluginRegistry, WasmEffect, WasmHost, MAX_EFFECT_FUEL_LIMIT,
    MIN_EFFECT_FUEL_LIMIT, OUTPUT_FORMAT_RGBA8,
};
use ninocut_render::{
    Frame, LayerPluginEffect, PluginEffectContext, PluginEffectHost, RenderError, RenderResult,
};
use ninocut_scene::{
    scope_node_id, Node, NodeKind, PrecompDefinition, Scene, MAX_PRECOMP_DEPTH,
};
use serde::Serialize;

type EffectKey = (String, NodeId, usize);

struct CachedNodeEffect {
    effect: WasmEffect,
    abi_v2: bool,
    manifest: PluginManifest,
    last_params_json: Option<String>,
    params: Vec<u8>,
}

/// Resolved per-plugin fuel limits with the override precedence recorded for
/// dry-run/preflight reporting.
#[derive(Debug, Clone)]
pub(crate) struct ResolvedFuelLimits {
    pub limits: EffectLimits,
    pub source: &'static str,
    pub manifest_fuel_limit: Option<u64>,
    pub cli_fuel_limit: Option<u64>,
}

pub(crate) fn validate_effect_fuel_limit_arg(fuel_limit: u64) -> Result<(), ErrorInfo> {
    if !(MIN_EFFECT_FUEL_LIMIT..=MAX_EFFECT_FUEL_LIMIT).contains(&fuel_limit) {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!(
                "--effect-fuel-limit must be in {MIN_EFFECT_FUEL_LIMIT}..={MAX_EFFECT_FUEL_LIMIT}, got {fuel_limit}"
            ),
        ));
    }
    Ok(())
}

/// Resolves explicit fuel overrides with precedence CLI > manifest > default.
pub(crate) fn resolve_effect_limits(
    manifest_fuel_limit: Option<u64>,
    cli_fuel_limit: Option<u64>,
) -> Result<ResolvedFuelLimits, ErrorInfo> {
    let effective = match (cli_fuel_limit, manifest_fuel_limit) {
        (Some(cli), _) => {
            validate_effect_fuel_limit_arg(cli)?;
            Some((cli, "cli"))
        }
        (None, Some(manifest)) => {
            if !(MIN_EFFECT_FUEL_LIMIT..=MAX_EFFECT_FUEL_LIMIT).contains(&manifest) {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    format!(
                        "effect.fuel_limit must be in {MIN_EFFECT_FUEL_LIMIT}..={MAX_EFFECT_FUEL_LIMIT}, got {manifest}"
                    ),
                ));
            }
            Some((manifest, "manifest"))
        }
        (None, None) => None,
    };
    let (limits, source) = match effective {
        Some((limit, source)) => {
            let limits = EffectLimits::default()
                .with_fuel_limit(limit)
                .map_err(|error| {
                    ErrorInfo::new(
                        ErrorCode::InvalidArgument,
                        format!("effect fuel limit: {error}"),
                    )
                })?;
            (limits, source)
        }
        None => (EffectLimits::default(), "default"),
    };
    Ok(ResolvedFuelLimits {
        limits,
        source,
        manifest_fuel_limit,
        cli_fuel_limit,
    })
}

pub(crate) const PLUGIN_FUEL_NOTE: &str = "Estimated bounded per-call wasmtime fuel budgets, not predicted fuel_used. Post-effect and explicit-WAV audio budgets are deterministic caps for the planned dimensions/samples; node estimates use static scene bounds and are null when unknown (animation, precomp-scoped nodes, or non-visible/empty bounds). The actual effective budget is computed at render time from the real frame or scratch region.";

#[derive(Debug, Clone, Serialize)]
pub(crate) struct PluginFuelSummary {
    pub post_effect: Option<PostEffectFuelSummary>,
    pub audio_effect: Option<AudioEffectFuelSummary>,
    pub node_effects: Vec<NodeEffectFuelSummary>,
    pub note: &'static str,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct PostEffectFuelSummary {
    pub plugin: String,
    pub source_width: u32,
    pub source_height: u32,
    pub fuel_limit_source: &'static str,
    pub manifest_fuel_limit: Option<u64>,
    pub cli_fuel_limit: Option<u64>,
    pub base_fuel: u64,
    pub fuel_per_pixel: u64,
    pub max_fuel: u64,
    pub estimated_per_call_fuel: u64,
    pub basis: &'static str,
    pub certainty: &'static str,
    pub note: &'static str,
}

impl PostEffectFuelSummary {
    pub(crate) fn new(
        resolved: &ResolvedFuelLimits,
        plugin: &str,
        source_width: u32,
        source_height: u32,
    ) -> Self {
        let limits = &resolved.limits;
        Self {
            plugin: plugin.to_string(),
            source_width,
            source_height,
            fuel_limit_source: resolved.source,
            manifest_fuel_limit: resolved.manifest_fuel_limit,
            cli_fuel_limit: resolved.cli_fuel_limit,
            base_fuel: limits.fuel,
            fuel_per_pixel: limits.fuel_per_pixel,
            max_fuel: limits.max_fuel,
            estimated_per_call_fuel: limits.fuel_for_image(source_width, source_height),
            basis: "render_target_dimensions",
            certainty: "deterministic_per_call_cap",
            note: "Deterministic per-call fuel cap for the planned render target size; actual fuel_used may be lower. Custom output dimensions do not change the source dimensions used for fuel scaling.",
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct AudioEffectFuelSummary {
    pub plugin: String,
    pub interleaved_samples: Option<usize>,
    pub fuel_limit_source: &'static str,
    pub manifest_fuel_limit: Option<u64>,
    pub cli_fuel_limit: Option<u64>,
    pub base_fuel: u64,
    pub fuel_per_audio_sample: u64,
    pub max_fuel: u64,
    pub estimated_per_call_fuel: Option<u64>,
    pub basis: &'static str,
    pub certainty: &'static str,
    pub note: &'static str,
}

impl AudioEffectFuelSummary {
    pub(crate) fn new(
        resolved: &ResolvedFuelLimits,
        plugin: &str,
        interleaved_samples: Option<usize>,
        basis: &'static str,
    ) -> Self {
        let limits = &resolved.limits;
        let (estimated_per_call_fuel, certainty, note) = match interleaved_samples {
            Some(samples) => (
                Some(limits.fuel_for_audio(samples)),
                "deterministic_per_call_cap",
                "Deterministic per-call fuel cap computed from the explicit WAV interleaved sample count; actual fuel_used may be lower.",
            ),
            None if basis == "timeline_audio_not_mixed" => (
                None,
                "unknown",
                "Timeline audio is mixed during rendering, so the interleaved sample count and per-call budget are not known at dry-run; the effective budget is computed from the mixed sample count at render time.",
            ),
            None => (
                None,
                "unknown",
                "No explicit audio sample count is available at dry-run; the effective budget is computed at render time.",
            ),
        };
        Self {
            plugin: plugin.to_string(),
            interleaved_samples,
            fuel_limit_source: resolved.source,
            manifest_fuel_limit: resolved.manifest_fuel_limit,
            cli_fuel_limit: resolved.cli_fuel_limit,
            base_fuel: limits.fuel,
            fuel_per_audio_sample: limits.fuel_per_audio_sample,
            max_fuel: limits.max_fuel,
            estimated_per_call_fuel,
            basis,
            certainty,
            note,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct NodeEffectFuelSummary {
    pub node: NodeId,
    pub effect_index: usize,
    pub attachment_index: usize,
    pub plugin: String,
    pub padding: f32,
    pub fuel_limit_source: &'static str,
    pub manifest_fuel_limit: Option<u64>,
    pub cli_fuel_limit: Option<u64>,
    pub base_fuel: u64,
    pub fuel_per_pixel: u64,
    pub max_fuel: u64,
    pub region_width: Option<u32>,
    pub region_height: Option<u32>,
    pub estimated_per_call_fuel: Option<u64>,
    pub basis: &'static str,
    pub certainty: &'static str,
    pub note: &'static str,
}

struct NodeEffectFuelProfile {
    node: NodeId,
    in_precomp: bool,
    effect_index: usize,
    attachment_index: usize,
    plugin: String,
    padding: f32,
    resolved: ResolvedFuelLimits,
}

pub struct CliPluginHost {
    frame_rate: FrameRate,
    duration_frames: u64,
    effects: RefCell<BTreeMap<EffectKey, CachedNodeEffect>>,
    fuel_profiles: Vec<NodeEffectFuelProfile>,
}

fn registry_error(plugin: &str, error: PluginError) -> ErrorInfo {
    let code = match &error {
        PluginError::NotFound(_) => ErrorCode::NotFound,
        PluginError::AlreadyInstalled(_) => ErrorCode::InvalidState,
        PluginError::Io(_) => ErrorCode::Io,
        PluginError::Invalid(_)
        | PluginError::Checksum(_)
        | PluginError::UnsafePath(_)
        | PluginError::UnsafePackage(_)
        | PluginError::PackageLimit(_)
        | PluginError::IncompatiblePackage(_) => ErrorCode::InvalidArgument,
    };
    ErrorInfo::new(code, format!("node plugin `{plugin}`: {error}"))
}

fn load_error(plugin: &str, error: HostError) -> ErrorInfo {
    let code = match &error {
        HostError::Disabled(_) | HostError::NotEffect(_) => ErrorCode::InvalidState,
        HostError::UnsignedPlugin(_)
        | HostError::Checksum(_)
        | HostError::UnsafeEntrypoint(_)
        | HostError::Manifest(_) => ErrorCode::InvalidArgument,
        HostError::Io(_) => ErrorCode::Io,
        _ => ErrorCode::InvalidState,
    };
    ErrorInfo::new(code, format!("node plugin `{plugin}`: {error}"))
}

fn params_json(params: &serde_json::Value) -> Result<String, String> {
    if params.is_null() {
        return Ok("{}".to_owned());
    }
    if !params.is_object() {
        return Err("plugin effect params must be a JSON object".to_owned());
    }
    serde_json::to_string(params)
        .map_err(|error| format!("serialize plugin effect params: {error}"))
}

impl CliPluginHost {
    /// Validate and load every enabled node plugin effect in `scene`.
    ///
    /// This instantiates all needed WASM effects up front so dry-run and
    /// render validation report missing/disabled/audio/invalid-parameter
    /// errors before any frame is rendered.
    pub fn load(
        scene: &Scene,
        frame_rate: FrameRate,
        duration_frames: u64,
        plugin_root: PathBuf,
        cli_fuel_limit: Option<u64>,
    ) -> Result<Self, ErrorInfo> {
        let registry = PluginRegistry::new(plugin_root)
            .map_err(|error| registry_error("<registry>", error))?;
        let mut effects = BTreeMap::new();
        let mut fuel_profiles = Vec::new();
        let mut wasm_hosts: BTreeMap<(u64, u64), WasmHost> = BTreeMap::new();
        // Validate each unique plugin id once per load; per-attachment params,
        // padding, media, and fuel checks still run below for every attachment.
        let mut installed_plugins: BTreeMap<String, InstalledPlugin> = BTreeMap::new();
        let mut register =
            |display_id: &NodeId, node: &Node, in_precomp: bool| -> Result<(), ErrorInfo> {
            let mut enabled_index = 0usize;
            for (attachment_index, effect) in node.plugin_effects.iter().enumerate() {
                if !effect.enabled {
                    continue;
                }
                let effect_index = enabled_index;
                enabled_index += 1;
                let key = (effect.plugin.clone(), display_id.clone(), effect_index);
                NodeId::new(effect.plugin.as_str()).map_err(|error| {
                    ErrorInfo::new(
                        ErrorCode::InvalidArgument,
                        format!(
                            "node `{display_id}` plugin effect has invalid plugin id `{}`: {error}",
                            effect.plugin
                        ),
                    )
                })?;
                if !effect.padding.is_finite() || !(0.0..=1024.0).contains(&effect.padding) {
                    return Err(ErrorInfo::new(
                        ErrorCode::InvalidArgument,
                        format!(
                            "node `{display_id}` plugin effect `{}` padding must be finite and within 0..=1024, got {}",
                            effect.plugin, effect.padding
                        ),
                    ));
                }
                let installed = if let Some(installed) = installed_plugins.get(&effect.plugin) {
                    installed.clone()
                } else {
                    let installed = registry
                        .get(&effect.plugin)
                        .map_err(|error| registry_error(&effect.plugin, error))?;
                    installed_plugins.insert(effect.plugin.clone(), installed.clone());
                    installed
                };
                let manifest = installed.manifest.clone();
                if manifest.effect.media.is_audio() {
                    return Err(ErrorInfo::new(
                        ErrorCode::InvalidArgument,
                        format!(
                            "node `{display_id}` plugin effect `{}` is an audio effect; node plugin effects require an image effect plugin",
                            effect.plugin
                        ),
                    ));
                }
                let raw_params = params_json(&effect.params).map_err(|message| {
                    ErrorInfo::new(
                        ErrorCode::InvalidArgument,
                        format!(
                            "node `{display_id}` plugin effect `{}`: {message}",
                            effect.plugin
                        ),
                    )
                })?;
                let compiled = manifest.compile_params(&raw_params, None).map_err(|error| {
                    ErrorInfo::new(
                        ErrorCode::InvalidArgument,
                        format!(
                            "node `{display_id}` plugin effect `{}` params: {error}",
                            effect.plugin
                        ),
                    )
                })?;
                if compiled.is_animated() {
                    return Err(ErrorInfo::new(
                        ErrorCode::InvalidArgument,
                        format!(
                            "node `{display_id}` plugin effect `{}` uses animated params; keyframe animation of node plugin effect params is not supported",
                            effect.plugin
                        ),
                    ));
                }
                let params = compiled.bytes_at(0);
                let resolved = resolve_effect_limits(manifest.effect.fuel_limit, cli_fuel_limit)?;
                let host_key = (resolved.limits.fuel, resolved.limits.max_fuel);
                if !wasm_hosts.contains_key(&host_key) {
                    let host = WasmHost::new(resolved.limits.clone()).map_err(|error| {
                        ErrorInfo::new(
                            ErrorCode::InvalidState,
                            format!("node plugin host: {error}"),
                        )
                    })?;
                    wasm_hosts.insert(host_key, host);
                }
                let Some(wasm_host) = wasm_hosts.get(&host_key) else {
                    return Err(ErrorInfo::new(
                        ErrorCode::InvalidState,
                        "node plugin host cache is missing an initialized host",
                    ));
                };
                let wasm = wasm_host
                    .load(&installed)
                    .map_err(|error| load_error(&effect.plugin, error))?;
                let abi_v2 = manifest.is_abi_v2();
                if abi_v2
                    && wasm.abi_version() != ninocut_plugins::EFFECT_ABI_VERSION_V2
                {
                    return Err(ErrorInfo::new(
                        ErrorCode::InvalidState,
                        format!(
                            "node `{display_id}` plugin effect `{}` manifest schema does not match the loaded ABI version",
                            effect.plugin
                        ),
                    ));
                }
                effects.insert(
                    key,
                    CachedNodeEffect {
                        effect: wasm,
                        abi_v2,
                        manifest,
                        last_params_json: Some(raw_params),
                        params,
                    },
                );
                fuel_profiles.push(NodeEffectFuelProfile {
                    node: display_id.clone(),
                    in_precomp,
                    effect_index,
                    attachment_index,
                    plugin: effect.plugin.clone(),
                    padding: effect.padding,
                    resolved,
                });
            }
            Ok(())
        };
        for root in scene.roots() {
            visit_plugin_nodes(
                scene,
                PluginGraph::Scene,
                root,
                root,
                0,
                &mut register,
            )?;
        }
        Ok(Self {
            frame_rate,
            duration_frames,
            effects: RefCell::new(effects),
            fuel_profiles,
        })
    }

    pub(crate) fn node_fuel_estimates(
        &self,
        scene: &Scene,
        width: u32,
        height: u32,
    ) -> Result<Vec<NodeEffectFuelSummary>, ErrorInfo> {
        let animated = scene_has_any_animation(scene);
        let mut summaries = Vec::with_capacity(self.fuel_profiles.len());
        for profile in &self.fuel_profiles {
            let resolved = &profile.resolved;
            let limits = &resolved.limits;
            let (region_width, region_height, estimated, basis, certainty, note) = if animated {
                (
                    None,
                    None,
                    None,
                    "animated_scene_unknown",
                    "unknown",
                    "Scene has animation clips; per-frame transforms, opacity, and keyframed params are sampled at render time, so the node scratch region and per-call budget are not known at dry-run.",
                )
            } else if profile.in_precomp {
                (
                    None,
                    None,
                    None,
                    "precomp_bounds_unavailable",
                    "unknown",
                    "Precomp-scoped node bounds are not resolved by the static scene bounds helper; the per-frame scratch region and per-call budget are computed at render time.",
                )
            } else {
                match ninocut_engine::node_world_bounds(scene, &profile.node, width, height) {
                    Ok(Some(rect)) => match static_region_pixels(rect, width, height) {
                        Some((region_w, region_h)) => (
                            Some(region_w),
                            Some(region_h),
                            Some(limits.fuel_for_image(region_w, region_h)),
                            "static_world_bounds",
                            "static_estimate",
                            "Static node_world_bounds includes the scene-to-target scale, native effect reach, and enabled plugin padding, rounded outward to whole target pixels. Masks/clips, text auto-measure, HTML/3D rasterization, and per-frame pixel rounding can change the actual scratch region; the effective budget is computed at render time.",
                        ),
                        None => (
                            None,
                            None,
                            None,
                            "non_visible_region",
                            "unknown",
                            "Static node bounds do not intersect the render target; no plugin call is expected unless animation changes visibility.",
                        ),
                    },
                    Ok(None) => (
                        None,
                        None,
                        None,
                        "non_visible_node",
                        "unknown",
                        "Node is hidden, has zero opacity, is missing, or has no painted bounds at the static transform; no plugin call is expected unless animation changes visibility.",
                    ),
                    Err(error) => {
                        return Err(ErrorInfo::new(
                            ErrorCode::InvalidArgument,
                            format!(
                                "estimate node `{}` plugin fuel bounds: {error}",
                                profile.node
                            ),
                        ));
                    }
                }
            };
            summaries.push(NodeEffectFuelSummary {
                node: profile.node.clone(),
                effect_index: profile.effect_index,
                attachment_index: profile.attachment_index,
                plugin: profile.plugin.clone(),
                padding: profile.padding,
                fuel_limit_source: resolved.source,
                manifest_fuel_limit: resolved.manifest_fuel_limit,
                cli_fuel_limit: resolved.cli_fuel_limit,
                base_fuel: limits.fuel,
                fuel_per_pixel: limits.fuel_per_pixel,
                max_fuel: limits.max_fuel,
                region_width,
                region_height,
                estimated_per_call_fuel: estimated,
                basis,
                certainty,
                note,
            });
        }
        Ok(summaries)
    }
}

fn scene_has_any_animation(scene: &Scene) -> bool {
    scene
        .nodes()
        .any(|node| !scene.animations_for(&node.id).is_empty())
        || scene.precomps().any(|(_, definition)| {
            definition
                .nodes()
                .any(|node| !definition.animations_for(&node.id).is_empty())
        })
}

fn static_region_pixels(rect: Rect, width: u32, height: u32) -> Option<(u32, u32)> {
    if width == 0 || height == 0 {
        return None;
    }
    if !(rect.x.is_finite()
        && rect.y.is_finite()
        && rect.width.is_finite()
        && rect.height.is_finite())
    {
        return Some((width, height));
    }
    let max_width = width as f32;
    let max_height = height as f32;
    let left = rect.x.floor().clamp(0.0, max_width);
    let top = rect.y.floor().clamp(0.0, max_height);
    let right = (rect.x + rect.width).ceil().clamp(0.0, max_width);
    let bottom = (rect.y + rect.height).ceil().clamp(0.0, max_height);
    let region_width = (right - left).max(0.0) as u32;
    let region_height = (bottom - top).max(0.0) as u32;
    if region_width == 0 || region_height == 0 {
        None
    } else {
        Some((region_width, region_height))
    }
}


#[derive(Clone, Copy)]
enum PluginGraph<'a> {
    Scene,
    Precomp(&'a PrecompDefinition),
}

impl<'a> PluginGraph<'a> {
    fn node(self, scene: &'a Scene, id: &NodeId) -> Option<&'a Node> {
        match self {
            Self::Scene => scene.node(id),
            Self::Precomp(definition) => definition.node(id),
        }
    }

    fn children(self, scene: &'a Scene, id: &NodeId) -> &'a [NodeId] {
        match self {
            Self::Scene => scene.children(id).unwrap_or(&[]),
            Self::Precomp(definition) => definition.children(id).unwrap_or(&[]),
        }
    }

    fn is_precomp(self) -> bool {
        matches!(self, Self::Precomp(_))
    }
}

fn visit_plugin_nodes<F>(
    scene: &Scene,
    graph: PluginGraph<'_>,
    node_id: &NodeId,
    display_id: &NodeId,
    depth: usize,
    visit: &mut F,
) -> Result<(), ErrorInfo>
where
    F: FnMut(&NodeId, &Node, bool) -> Result<(), ErrorInfo>,
{
    let Some(node) = graph.node(scene, node_id) else {
        return Ok(());
    };
    visit(display_id, node, graph.is_precomp())?;
    if let NodeKind::Precomp { precomp, .. } = &node.kind {
        if depth < MAX_PRECOMP_DEPTH {
            if let Some(definition) = scene.precomp(precomp) {
                for root in definition.roots() {
                    let root_display = scope_node_id(display_id, root);
                    visit_plugin_nodes(
                        scene,
                        PluginGraph::Precomp(definition),
                        root,
                        &root_display,
                        depth + 1,
                        visit,
                    )?;
                }
            }
        }
    }
    for child in graph.children(scene, node_id) {
        let child_display = if graph.is_precomp() {
            scope_node_id(display_id, child)
        } else {
            child.clone()
        };
        visit_plugin_nodes(
            scene,
            graph,
            child,
            &child_display,
            depth,
            visit,
        )?;
    }
    Ok(())
}

impl PluginEffectHost for CliPluginHost {
    fn apply(
        &self,
        effect: &LayerPluginEffect,
        context: &PluginEffectContext,
        frame: &Frame,
    ) -> RenderResult<Frame> {
        let key = (
            effect.plugin.clone(),
            context.node.clone(),
            context.effect_index,
        );
        let mut effects = self.effects.borrow_mut();
        let Some(cached) = effects.get_mut(&key) else {
            return Err(RenderError::invalid(format!(
                "node `{}` plugin effect `{}` (index {}) was not loaded by the CLI plugin host",
                context.node, effect.plugin, context.effect_index
            )));
        };
        let raw_params = params_json(&effect.params).map_err(|message| {
            RenderError::invalid(format!(
                "node `{}` plugin effect `{}` (index {}): {}",
                context.node, effect.plugin, context.effect_index, message
            ))
        })?;
        if cached.last_params_json.as_deref() != Some(raw_params.as_str()) {
            let compiled = cached.manifest.compile_params(&raw_params, None).map_err(|error| {
                RenderError::invalid(format!(
                    "node `{}` plugin effect `{}` (index {}) params: {error}",
                    context.node, effect.plugin, context.effect_index
                ))
            })?;
            if compiled.is_animated() {
                return Err(RenderError::invalid(format!(
                    "node `{}` plugin effect `{}` (index {}) uses animated params; keyframe animation of node plugin effect params is not supported",
                    context.node, effect.plugin, context.effect_index
                )));
            }
            cached.params = compiled.bytes_at(0);
            cached.last_params_json = Some(raw_params);
        }
        let CachedNodeEffect {
            effect: wasm,
            abi_v2,
            params,
            ..
        } = cached;
        let output = if *abi_v2 {
            let plugin_context = EffectFrameContext {
                frame_index: context.frame_index,
                fps_num: self.frame_rate.numerator,
                fps_den: self.frame_rate.denominator,
                duration_frames: self.duration_frames,
            };
            let input = EffectInputV2 {
                width: frame.width(),
                height: frame.height(),
                rgba: frame.pixels(),
                params: params.as_slice(),
                context: plugin_context,
                inputs: &[],
            };
            wasm.run_v2(&input)
        } else {
            let input = EffectInput {
                width: frame.width(),
                height: frame.height(),
                rgba: frame.pixels(),
                params: params.as_slice(),
            };
            wasm.run(&input)
        };
        let output = output.map_err(|error| {
            RenderError::invalid(format!(
                "node `{}` plugin effect `{}` (index {}) failed: {error}",
                context.node, effect.plugin, context.effect_index
            ))
        })?;
        if output.format != OUTPUT_FORMAT_RGBA8 {
            return Err(RenderError::invalid(format!(
                "node `{}` plugin effect `{}` (index {}) produced unsupported output format {}; node plugin effects require RGBA8",
                context.node, effect.plugin, context.effect_index, output.format
            )));
        }
        Frame::from_rgba8(output.width, output.height, output.rgba).map_err(|error| {
            RenderError::invalid(format!(
                "node `{}` plugin effect `{}` (index {}) returned an invalid frame: {error}",
                context.node, effect.plugin, context.effect_index
            ))
        })
    }
}
