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

use ninocut_core::{ErrorCode, ErrorInfo, FrameRate, NodeId};
use ninocut_plugins::{
    EffectFrameContext, EffectInput, EffectInputV2, EffectLimits, HostError, PluginError,
    PluginManifest, PluginRegistry, WasmEffect, WasmHost, OUTPUT_FORMAT_RGBA8,
};
use ninocut_render::{
    Frame, LayerPluginEffect, PluginEffectContext, PluginEffectHost, RenderError, RenderResult,
};
use ninocut_scene::{
    scope_node_id, Node, NodeKind, PrecompDefinition, Scene, MAX_PRECOMP_DEPTH,
};

type EffectKey = (String, NodeId, usize);

struct CachedNodeEffect {
    effect: WasmEffect,
    abi_v2: bool,
    manifest: PluginManifest,
    last_params_json: Option<String>,
    params: Vec<u8>,
}

pub struct CliPluginHost {
    frame_rate: FrameRate,
    duration_frames: u64,
    effects: RefCell<BTreeMap<EffectKey, CachedNodeEffect>>,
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
    ) -> Result<Self, ErrorInfo> {
        let wasm_host = WasmHost::new(EffectLimits::default()).map_err(|error| {
            ErrorInfo::new(
                ErrorCode::InvalidState,
                format!("node plugin host: {error}"),
            )
        })?;
        let registry = PluginRegistry::new(plugin_root)
            .map_err(|error| registry_error("<registry>", error))?;
        let mut effects = BTreeMap::new();
        let mut register = |display_id: &NodeId, node: &Node| -> Result<(), ErrorInfo> {
            let mut enabled_index = 0usize;
            for effect in &node.plugin_effects {
                if !effect.enabled {
                    continue;
                }
                let key = (effect.plugin.clone(), display_id.clone(), enabled_index);
                enabled_index += 1;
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
                let installed = registry
                    .get(&effect.plugin)
                    .map_err(|error| registry_error(&effect.plugin, error))?;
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
        })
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
    F: FnMut(&NodeId, &Node) -> Result<(), ErrorInfo>,
{
    let Some(node) = graph.node(scene, node_id) else {
        return Ok(());
    };
    visit(display_id, node)?;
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
