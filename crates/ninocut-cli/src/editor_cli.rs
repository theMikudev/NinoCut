//! Clap definitions for the editor CLI command groups.
//!
//! Handlers live in `crate::editor`; this module only defines the stable
//! argument surface.

use std::path::PathBuf;

use clap::{Args, Subcommand};

pub use crate::editor::common::ProjectArg;

#[derive(Debug, Subcommand)]
pub enum ImageCommand {
    /// Open a new editable project from an image or a blank canvas.
    Create {
        /// Project name and folder stem.
        name: String,
        /// Image to copy into the project as the base layer.
        #[arg(long, value_name = "FILE")]
        input: Option<PathBuf>,
        /// Canvas width in pixels (required for a blank canvas).
        #[arg(long, required_unless_present = "input")]
        width: Option<u32>,
        /// Canvas height in pixels (required for a blank canvas).
        #[arg(long, required_unless_present = "input")]
        height: Option<u32>,
        /// Source fit inside the canvas (default contain).
        #[arg(long, requires = "input", value_parser = ["contain", "cover", "fill", "none"])]
        fit: Option<String>,
        /// Canvas color in sRGB hex, transparent by default.
        #[arg(long, default_value = "#00000000")]
        background: String,
    },
    /// Render a single frame, resize, crop, flip and rotate without changing the project.
    Export {
        #[command(flatten)]
        project: ProjectArg,
        /// New PNG, lossless WebP or JPEG file. Existing files are protected.
        #[arg(long, value_name = "FILE")]
        output: PathBuf,
        /// Zero-based frame index.
        #[arg(long, default_value_t = 0)]
        frame: u64,
        /// Render width before cropping. One dimension preserves aspect ratio.
        #[arg(long)]
        width: Option<u32>,
        /// Render height before cropping.
        #[arg(long)]
        height: Option<u32>,
        /// Pixel rectangle inside the rendered frame, measured from top left.
        #[arg(long, value_name = "X,Y,W,H")]
        crop: Option<String>,
        /// Mirror after cropping, before rotation.
        #[arg(long, value_parser = ["horizontal", "vertical"])]
        flip: Option<String>,
        /// Clockwise rotation in degrees.
        #[arg(long, default_value = "0", value_parser = ["0", "90", "180", "270"])]
        rotate: String,
        /// Renderer selection.
        #[arg(long, default_value = "cpu", value_parser = ["cpu", "gpu", "auto"])]
        backend: String,
    },
}

impl ImageCommand {
    pub fn path(&self) -> &'static str {
        match self {
            Self::Create { .. } => "image.create",
            Self::Export { .. } => "image.export",
        }
    }
}

/// Shared node property edit flags used by `node create` and `node update`.
#[derive(Debug, Clone, Args)]
pub struct NodeEditArgs {
    /// Display name.
    #[arg(long, value_name = "NAME")]
    pub name: Option<String>,

    /// Transform position as x,y,z or x,y (z=0).
    #[arg(long, value_name = "X,Y[,Z]", allow_hyphen_values = true)]
    pub position: Option<String>,

    /// Transform rotation in degrees as x,y,z or x,y (z=0).
    #[arg(long, value_name = "X,Y[,Z]", allow_hyphen_values = true)]
    pub rotation: Option<String>,

    /// Transform scale as x,y,z or x,y (z=0).
    #[arg(long, value_name = "X,Y[,Z]", allow_hyphen_values = true)]
    pub scale: Option<String>,

    /// Transform anchor as x,y (normalized 0..1).
    #[arg(long, value_name = "X,Y", allow_hyphen_values = true)]
    pub anchor: Option<String>,

    /// Anchor semantics: legacy (default) or pivot.
    #[arg(
        long,
        value_name = "MODE",
        value_parser = clap::builder::PossibleValuesParser::new(["legacy", "pivot"])
    )]
    pub anchor_mode: Option<String>,

    /// Visibility (true or false).
    #[arg(long, value_name = "BOOL")]
    pub visible: Option<bool>,

    /// Group adjustment layer flag (true or false; bare --adjustment means true).
    /// An adjustment layer applies its effects, plugin effects, masks, opacity,
    /// and blend mode to lower siblings in the same composition scope.
    #[arg(long, value_name = "BOOL", num_args = 0..=1, default_missing_value = "true")]
    pub adjustment: Option<bool>,

    /// Semantic node tag (repeatable; replaces existing tags). Input is trimmed
    /// and lowercased; use lowercase letters/digits, '_', '-', and single '.'
    /// relationship separators (at most 32 tags, 64 characters each).
    #[arg(long = "tag", value_name = "TAG")]
    pub tags: Vec<String>,

    /// Remove all semantic tags from the node (conflicts with --tag).
    #[arg(long)]
    pub clear_tags: bool,

    /// Node opacity within 0..=1.
    #[arg(long, value_name = "OPACITY", allow_hyphen_values = true)]
    pub opacity: Option<f32>,

    /// Blend mode: normal, multiply, screen, add, or overlay.
    #[arg(long, value_name = "MODE")]
    pub blend_mode: Option<String>,

    /// Track matte sibling as LAYER_ID[:alpha|luma|alpha-inverted|luma-inverted]
    /// (mode defaults to alpha). The referenced node must be a sibling in the
    /// same parent scope.
    #[arg(long = "track-matte", value_name = "LAYER[:MODE]")]
    pub track_matte: Option<String>,

    /// Remove the node track matte.
    #[arg(long)]
    pub clear_track_matte: bool,

    /// Material fill color as #rgb, #rrggbb, or #rrggbbaa.
    #[arg(long, value_name = "HEX")]
    pub fill: Option<String>,

    /// Remove the material fill.
    #[arg(long)]
    pub clear_fill: bool,

    /// Stroke color as #rgb, #rrggbb, or #rrggbbaa.
    #[arg(long, value_name = "HEX")]
    pub stroke_color: Option<String>,

    /// Stroke width in pixels.
    #[arg(long, value_name = "PIXELS", allow_hyphen_values = true)]
    pub stroke_width: Option<f32>,

    /// Remove the material stroke.
    #[arg(long)]
    pub clear_stroke: bool,

    /// Shape/media bounding size as width,height.
    #[arg(long, value_name = "W,H")]
    pub size: Option<String>,

    /// Remove the optional mesh3d size.
    #[arg(long)]
    pub clear_size: bool,

    /// Uniform rect or image corner radius in pixels (alias: --corner-radii).
    #[arg(
        long,
        visible_alias = "corner-radii",
        value_name = "PIXELS",
        allow_hyphen_values = true
    )]
    pub corner_radius: Option<f32>,

    /// Rect or image top-left corner radius.
    #[arg(long, value_name = "PIXELS", allow_hyphen_values = true)]
    pub corner_top_left: Option<f32>,

    /// Rect or image top-right corner radius.
    #[arg(long, value_name = "PIXELS", allow_hyphen_values = true)]
    pub corner_top_right: Option<f32>,

    /// Rect or image bottom-right corner radius.
    #[arg(long, value_name = "PIXELS", allow_hyphen_values = true)]
    pub corner_bottom_right: Option<f32>,

    /// Rect or image bottom-left corner radius.
    #[arg(long, value_name = "PIXELS", allow_hyphen_values = true)]
    pub corner_bottom_left: Option<f32>,

    /// Asset id for image, video, or mesh3d nodes.
    #[arg(long, value_name = "ASSET")]
    pub asset: Option<String>,

    /// Image fit: contain, cover, fill, or none.
    #[arg(long, value_name = "FIT")]
    pub fit: Option<String>,

    /// Video source-in rational seconds (NUM/DEN or decimal).
    #[arg(long, value_name = "TIME")]
    pub source_in: Option<String>,

    /// Video source-in frame index at the project frame rate.
    #[arg(long, value_name = "FRAME")]
    pub source_in_frame: Option<u64>,

    /// Video source-out rational seconds (NUM/DEN or decimal).
    #[arg(long, value_name = "TIME")]
    pub source_out: Option<String>,

    /// Video source-out frame index at the project frame rate.
    #[arg(long, value_name = "FRAME")]
    pub source_out_frame: Option<u64>,

    /// Remove the video source-out bound.
    #[arg(long)]
    pub clear_source_out: bool,

    /// Video playback speed.
    #[arg(long, value_name = "SPEED", allow_hyphen_values = true)]
    pub speed: Option<f32>,

    /// Video volume.
    #[arg(long, value_name = "VOLUME", allow_hyphen_values = true)]
    pub volume: Option<f32>,

    /// Video loop flag (true or false).
    #[arg(long, value_name = "BOOL")]
    pub looped: Option<bool>,

    /// Text content (alias: --text).
    #[arg(long, visible_alias = "text", value_name = "TEXT")]
    pub content: Option<String>,

    /// Font family name.
    #[arg(long, value_name = "FAMILY")]
    pub font_family: Option<String>,

    /// Font size in pixels.
    #[arg(long, value_name = "PIXELS", allow_hyphen_values = true)]
    pub font_size: Option<f32>,

    /// Font weight 1..=1000.
    #[arg(long, value_name = "WEIGHT")]
    pub font_weight: Option<u16>,

    /// Font style: normal, italic, or oblique.
    #[arg(
        long,
        value_name = "STYLE",
        value_parser = clap::builder::PossibleValuesParser::new(["normal", "italic", "oblique"])
    )]
    pub font_style: Option<String>,

    /// Text color as #rgb, #rrggbb, or #rrggbbaa.
    #[arg(long, value_name = "HEX")]
    pub text_color: Option<String>,

    /// Line height multiplier.
    #[arg(long, value_name = "FACTOR", allow_hyphen_values = true)]
    pub line_height: Option<f32>,

    /// Letter spacing in pixels.
    #[arg(long, value_name = "PIXELS", allow_hyphen_values = true)]
    pub letter_spacing: Option<f32>,

    /// Text alignment: left, center, right, or justify.
    #[arg(long, value_name = "ALIGN")]
    pub text_align: Option<String>,

    /// Maximum text width in pixels.
    #[arg(long, value_name = "PIXELS", allow_hyphen_values = true)]
    pub max_width: Option<f32>,

    /// Remove the text maximum width.
    #[arg(long)]
    pub clear_max_width: bool,

    /// Text box size as auto or width,height.
    #[arg(long, value_name = "AUTO|W,H")]
    pub box_size: Option<String>,

    /// Remove the text box size.
    #[arg(long)]
    pub clear_box: bool,

    /// Inline HTML markup for an html node.
    #[arg(long, value_name = "HTML")]
    pub markup: Option<String>,

    /// Read HTML markup from a UTF-8 file (size-limited; contained in the active session folder).
    #[arg(long, value_name = "FILE")]
    pub markup_file: Option<PathBuf>,

    /// Native gradient fill as JSON (linear/radial kind, stops, angle or radial shape/center).
    /// Radial center values are node-local pixels relative to the content box top-left, not normalized.
    #[arg(long, value_name = "JSON")]
    pub fill_gradient: Option<String>,
    /// Remove the native gradient fill.
    #[arg(long)]
    pub clear_fill_gradient: bool,
    /// Structured fill gradient kind: linear or radial.
    #[arg(long, value_name = "KIND")]
    pub fill_gradient_kind: Option<String>,
    /// Structured linear fill gradient angle in degrees (CSS convention); applies only to linear gradients (radial gradients reject it).
    #[arg(long, value_name = "DEGREES", allow_hyphen_values = true)]
    pub fill_gradient_angle: Option<f32>,
    /// Structured radial fill gradient shape: circle or ellipse (farthest-corner sizing).
    #[arg(long, value_name = "SHAPE")]
    pub fill_gradient_shape: Option<String>,
    /// Structured radial fill gradient center in node-local pixels (x,y relative to the content box top-left; not normalized).
    #[arg(long, value_name = "X,Y", allow_hyphen_values = true)]
    pub fill_gradient_center: Option<String>,
    /// Structured gradient stop as #color or #color@position; repeat for each stop.
    #[arg(long = "fill-gradient-stop", value_name = "COLOR[@POSITION]")]
    pub fill_gradient_stops: Vec<String>,

    /// Native gradient stroke as JSON (width plus gradient, or structured width flag); radial center is node-local pixels.
    #[arg(long, value_name = "JSON")]
    pub stroke_gradient: Option<String>,
    /// Remove the native gradient stroke.
    #[arg(long)]
    pub clear_stroke_gradient: bool,
    /// Structured stroke gradient kind: linear or radial.
    #[arg(long, value_name = "KIND")]
    pub stroke_gradient_kind: Option<String>,
    /// Structured linear stroke gradient angle in degrees; applies only to linear gradients (radial gradients reject it).
    #[arg(long, value_name = "DEGREES", allow_hyphen_values = true)]
    pub stroke_gradient_angle: Option<f32>,
    /// Structured radial stroke gradient shape: circle or ellipse (farthest-corner sizing).
    #[arg(long, value_name = "SHAPE")]
    pub stroke_gradient_shape: Option<String>,
    /// Structured radial stroke gradient center in node-local pixels (x,y relative to the content box top-left; not normalized).
    #[arg(long, value_name = "X,Y", allow_hyphen_values = true)]
    pub stroke_gradient_center: Option<String>,
    /// Structured stroke gradient width in pixels.
    #[arg(long, value_name = "PIXELS", allow_hyphen_values = true)]
    pub stroke_gradient_width: Option<f32>,
    /// Structured gradient stop for the stroke gradient; repeat for each stop.
    #[arg(long = "stroke-gradient-stop", value_name = "COLOR[@POSITION]")]
    pub stroke_gradient_stops: Vec<String>,

    /// Path commands as a JSON array (move_to/line_to/cubic_to/close); points are normalized to the path's own raw bounding box (minimum offset discarded in pivot mode, bbox centered on anchor).
    #[arg(long, value_name = "JSON")]
    pub commands: Option<String>,
    /// Read path commands JSON from a UTF-8 file (size-limited; contained in the active session folder).
    #[arg(long, value_name = "FILE")]
    pub commands_file: Option<PathBuf>,
    /// Whether the path strokes as closed (true or false).
    #[arg(long, value_name = "BOOL")]
    pub closed: Option<bool>,
    /// Path fill rule: nonzero/non_zero/non-zero or even_odd/evenodd/even-odd.
    #[arg(long, value_name = "RULE")]
    pub fill_rule: Option<String>,

    /// Precomp definition id for a precomp instance node.
    #[arg(long, value_name = "ID")]
    pub precomp: Option<String>,

    /// Precomp instance local time offset (NUM/DEN or decimal seconds).
    #[arg(long, value_name = "TIME", allow_hyphen_values = true)]
    pub time_offset: Option<String>,

    /// Precomp instance rational time scale (NUM/DEN or decimal factor).
    #[arg(long, value_name = "RATIO", allow_hyphen_values = true)]
    pub time_scale: Option<String>,

    /// Precomp instance time remap keyframes as JSON.
    #[arg(long, value_name = "JSON", conflicts_with = "time_remap_file")]
    pub time_remap: Option<String>,

    /// Read precomp time remap JSON from a file inside the active session folder.
    #[arg(long, value_name = "FILE", conflicts_with = "time_remap")]
    pub time_remap_file: Option<PathBuf>,

    /// Remove the precomp instance time remap.
    #[arg(long)]
    pub clear_time_remap: bool,
}

impl Default for NodeEditArgs {
    fn default() -> Self {
        Self {
            name: None,
            position: None,
            rotation: None,
            scale: None,
            anchor: None,
            anchor_mode: None,
            visible: None,
            adjustment: None,
            tags: Vec::new(),
            clear_tags: false,
            opacity: None,
            blend_mode: None,
            track_matte: None,
            clear_track_matte: false,
            fill: None,
            clear_fill: false,
            stroke_color: None,
            stroke_width: None,
            clear_stroke: false,
            size: None,
            clear_size: false,
            corner_radius: None,
            corner_top_left: None,
            corner_top_right: None,
            corner_bottom_right: None,
            corner_bottom_left: None,
            asset: None,
            fit: None,
            source_in: None,
            source_in_frame: None,
            source_out: None,
            source_out_frame: None,
            clear_source_out: false,
            speed: None,
            volume: None,
            looped: None,
            content: None,
            font_family: None,
            font_size: None,
            font_weight: None,
            font_style: None,
            text_color: None,
            line_height: None,
            letter_spacing: None,
            text_align: None,
            max_width: None,
            clear_max_width: false,
            box_size: None,
            clear_box: false,
            markup: None,
            markup_file: None,
            fill_gradient: None,
            clear_fill_gradient: false,
            fill_gradient_kind: None,
            fill_gradient_angle: None,
            fill_gradient_shape: None,
            fill_gradient_center: None,
            fill_gradient_stops: Vec::new(),
            stroke_gradient: None,
            clear_stroke_gradient: false,
            stroke_gradient_kind: None,
            stroke_gradient_angle: None,
            stroke_gradient_shape: None,
            stroke_gradient_center: None,
            stroke_gradient_width: None,
            stroke_gradient_stops: Vec::new(),
            commands: None,
            commands_file: None,
            closed: None,
            fill_rule: None,
            precomp: None,
            time_offset: None,
            time_scale: None,
            time_remap: None,
            time_remap_file: None,
            clear_time_remap: false,
        }
    }
}

impl NodeEditArgs {
    /// True when any non-boolean edit field or change flag was supplied.
    pub fn has_changes(&self) -> bool {
        self.name.is_some()
            || self.position.is_some()
            || self.rotation.is_some()
            || self.scale.is_some()
            || self.anchor.is_some()
            || self.anchor_mode.is_some()
            || self.visible.is_some()
            || self.adjustment.is_some()
            || !self.tags.is_empty()
            || self.clear_tags
            || self.opacity.is_some()
            || self.blend_mode.is_some()
            || self.track_matte.is_some()
            || self.clear_track_matte
            || self.fill.is_some()
            || self.clear_fill
            || self.stroke_color.is_some()
            || self.stroke_width.is_some()
            || self.clear_stroke
            || self.size.is_some()
            || self.clear_size
            || self.corner_radius.is_some()
            || self.corner_top_left.is_some()
            || self.corner_top_right.is_some()
            || self.corner_bottom_right.is_some()
            || self.corner_bottom_left.is_some()
            || self.asset.is_some()
            || self.fit.is_some()
            || self.source_in.is_some()
            || self.source_in_frame.is_some()
            || self.source_out.is_some()
            || self.source_out_frame.is_some()
            || self.clear_source_out
            || self.speed.is_some()
            || self.volume.is_some()
            || self.looped.is_some()
            || self.content.is_some()
            || self.font_family.is_some()
            || self.font_size.is_some()
            || self.font_weight.is_some()
            || self.font_style.is_some()
            || self.text_color.is_some()
            || self.line_height.is_some()
            || self.letter_spacing.is_some()
            || self.text_align.is_some()
            || self.max_width.is_some()
            || self.clear_max_width
            || self.box_size.is_some()
            || self.clear_box
            || self.markup.is_some()
            || self.markup_file.is_some()
            || self.fill_gradient.is_some()
            || self.clear_fill_gradient
            || self.fill_gradient_kind.is_some()
            || self.fill_gradient_angle.is_some()
            || self.fill_gradient_shape.is_some()
            || self.fill_gradient_center.is_some()
            || !self.fill_gradient_stops.is_empty()
            || self.stroke_gradient.is_some()
            || self.clear_stroke_gradient
            || self.stroke_gradient_kind.is_some()
            || self.stroke_gradient_angle.is_some()
            || self.stroke_gradient_shape.is_some()
            || self.stroke_gradient_center.is_some()
            || self.stroke_gradient_width.is_some()
            || !self.stroke_gradient_stops.is_empty()
            || self.commands.is_some()
            || self.commands_file.is_some()
            || self.closed.is_some()
            || self.fill_rule.is_some()
            || self.precomp.is_some()
            || self.time_offset.is_some()
            || self.time_scale.is_some()
            || self.time_remap.is_some()
            || self.time_remap_file.is_some()
            || self.clear_time_remap
    }
}

/// Top-level `node` subcommands.
#[derive(Debug, Subcommand)]
pub enum NodeCommand {
    /// Create a scene node of any existing kind.
    Create {
        /// Node kind: group, rect, ellipse, image, text, video, html, mesh3d, path, or precomp.

        #[arg(long, value_name = "KIND")]
        kind: String,
        /// Stable node id.
        #[arg(long, value_name = "ID")]
        id: String,
        /// Optional parent node id.
        #[arg(long, value_name = "ID")]
        parent: Option<String>,
        #[command(flatten)]
        edit: NodeEditArgs,
        #[command(flatten)]
        project: ProjectArg,
    },
    /// List scene nodes in deterministic pre-order.
    List {
        #[command(flatten)]
        project: ProjectArg,
    },
    /// Show one node with bounds and effective properties.
    Show {
        /// Node id.
        node: String,
        /// Optional frame index for sampled animation and effective values.
        #[arg(long, value_name = "FRAME")]
        frame: Option<u64>,
        /// Frame rate for --frame as an integer or fraction.
        #[arg(long, value_name = "RATE")]
        fps: Option<String>,
        #[command(flatten)]
        project: ProjectArg,
    },
    /// Report bounds and effective properties for one node.
    Bounds {
        /// Node id.
        node: String,
        /// Optional frame index for measured animation bounds.
        #[arg(long, value_name = "FRAME")]
        frame: Option<u64>,
        /// Frame rate for --frame as an integer or fraction.
        #[arg(long, value_name = "RATE")]
        fps: Option<String>,
        #[command(flatten)]
        project: ProjectArg,
    },
    /// Show the scene hierarchy as a nested tree.
    Tree {
        /// Optional subtree root node id.
        #[arg(long, value_name = "ID")]
        node: Option<String>,
        #[command(flatten)]
        project: ProjectArg,
    },
    /// Update node properties transactionally (alias: set).
    #[command(visible_alias = "set")]
    Update {
        /// Node id.
        node: String,
        #[command(flatten)]
        edit: NodeEditArgs,
        #[command(flatten)]
        project: ProjectArg,
    },
    /// Delete a node and its descendants.
    Delete {
        /// Node id.
        node: String,
        #[command(flatten)]
        project: ProjectArg,
    },
    /// Duplicate a node subtree with explicit deterministic ids.
    Duplicate {
        /// Existing node id.
        node: String,
        /// New root id; descendants become NEW_ID:ORIGINAL_ID.
        #[arg(long = "new-id", value_name = "ID")]
        new_id: String,
        #[command(flatten)]
        project: ProjectArg,
    },
    /// Move a node under a new parent or to the root list.
    Reparent {
        /// Node id.
        node: String,
        /// New parent node id.
        #[arg(long, value_name = "ID", conflicts_with = "to_root")]
        parent: Option<String>,
        /// Move the node to the root list.
        #[arg(long = "to-root")]
        to_root: bool,
        /// Final zero-based index among the target siblings (0..=target sibling count); N == length appends (same as omitting --index; moving within the same parent also accepts its pre-move sibling count as append).
        #[arg(long, value_name = "INDEX")]
        index: Option<usize>,
        #[command(flatten)]
        project: ProjectArg,
    },
    /// Reorder a node within its current sibling list.
    Reorder {
        /// Node id.
        node: String,
        /// New zero-based sibling index.
        #[arg(long, value_name = "INDEX")]
        index: usize,
        #[command(flatten)]
        project: ProjectArg,
    },
    /// Import nodes from a UTF-8 JSON array or {"nodes":[...]} atomically.
    Import {
        /// JSON file inside the active session folder (max 16 MiB).
        file: PathBuf,
        /// Existing parent id assigned to imported top-level nodes with parent null.
        #[arg(long, value_name = "ID")]
        parent: Option<String>,
        /// Replace existing scene nodes with matching ids.
        #[arg(long)]
        replace: bool,
        #[command(flatten)]
        project: ProjectArg,
    },
    /// Query nodes with deterministic filters and evaluated bounds/metadata.
    Query {
        /// Filter by node kind: group, rect, ellipse, image, text, video, html, mesh3d, path, or precomp.
        #[arg(long, value_name = "KIND")]
        kind: Option<String>,
        /// Filter by parent node id.
        #[arg(long, value_name = "ID", conflicts_with = "root")]
        parent: Option<String>,
        /// Filter to root nodes (no parent).
        #[arg(long, conflicts_with = "parent")]
        root: bool,
        /// Case-insensitive substring matched against node names.
        #[arg(long, value_name = "TEXT")]
        name_contains: Option<String>,
        /// Exact semantic tag filter (repeatable; AND semantics; exact match).
        #[arg(long = "tag", value_name = "TAG")]
        tags: Vec<String>,
        /// Semantic relationship prefix filter: matches PREFIX or PREFIX.* tags
        /// (repeatable; AND semantics).
        #[arg(long = "tag-prefix", value_name = "PREFIX")]
        tag_prefixes: Vec<String>,
        /// Filter by effective visibility (evaluated at --frame when given).
        #[arg(long, value_name = "BOOL")]
        visible: Option<bool>,
        /// Filter by whether the node has animation clips.
        #[arg(long, value_name = "BOOL")]
        animated: Option<bool>,
        /// Filter by whether the node has masks.
        #[arg(long, value_name = "BOOL")]
        has_masks: Option<bool>,
        /// Filter by whether the node has a track matte.
        #[arg(long, value_name = "BOOL")]
        has_track_matte: Option<bool>,
        /// Filter by whether the node has effects.
        #[arg(long, value_name = "BOOL")]
        has_effects: Option<bool>,
        /// Evaluate animation and measured text bounds at this frame index.
        #[arg(long, value_name = "FRAME")]
        frame: Option<u64>,
        /// Frame rate for --frame as an integer or fraction.
        #[arg(long, value_name = "RATE")]
        fps: Option<String>,
        #[command(flatten)]
        project: ProjectArg,
    },
    /// Add, update, remove, or list node effects.
    Effect {
        #[command(subcommand)]
        command: NodeEffectCommand,
    },
    /// Add, update, remove, or list per-node WASM plugin effects.
    PluginEffect {
        #[command(subcommand)]
        command: NodePluginEffectCommand,
    },
    /// Add, update, remove, or list node masks.
    Mask {
        #[command(subcommand)]
        command: NodeMaskCommand,
    },
}

impl NodeCommand {
    pub fn path(&self) -> &'static str {
        match self {
            Self::Create { .. } => "node.create",
            Self::List { .. } => "node.list",
            Self::Show { .. } => "node.show",
            Self::Bounds { .. } => "node.bounds",
            Self::Tree { .. } => "node.tree",
            Self::Update { .. } => "node.update",
            Self::Delete { .. } => "node.delete",
            Self::Duplicate { .. } => "node.duplicate",
            Self::Reparent { .. } => "node.reparent",
            Self::Reorder { .. } => "node.reorder",
            Self::Import { .. } => "node.import",
            Self::Query { .. } => "node.query",
            Self::Effect { command } => command.path(),
            Self::PluginEffect { command } => command.path(),
            Self::Mask { command } => command.path(),
        }
    }
}

/// Node mask subcommands.
#[derive(Debug, Subcommand)]
pub enum NodeMaskCommand {
    /// Append a rect, ellipse, or polygon mask to a node.
    Add {
        /// Target node id.
        node: String,
        /// Stable mask id.
        #[arg(long, value_name = "ID")]
        id: String,
        /// Mask name (defaults to the id).
        #[arg(long, value_name = "NAME")]
        name: Option<String>,
        /// Enabled flag (true or false; default true).
        #[arg(long, value_name = "BOOL")]
        enabled: Option<bool>,
        /// Mask shape: rect, ellipse, or polygon.
        #[arg(long, value_name = "TYPE")]
        shape: Option<String>,
        /// Full mask shape JSON (mutually exclusive with --shape and coordinate flags).
        #[arg(long, value_name = "JSON")]
        shape_json: Option<String>,
        /// Rect left coordinate.
        #[arg(long, value_name = "PIXELS", allow_hyphen_values = true)]
        x: Option<f32>,
        /// Rect top coordinate.
        #[arg(long, value_name = "PIXELS", allow_hyphen_values = true)]
        y: Option<f32>,
        /// Rect width.
        #[arg(long, value_name = "PIXELS", allow_hyphen_values = true)]
        width: Option<f32>,
        /// Rect height.
        #[arg(long, value_name = "PIXELS", allow_hyphen_values = true)]
        height: Option<f32>,
        /// Rect corner radius.
        #[arg(long, value_name = "PIXELS", allow_hyphen_values = true)]
        corner_radius: Option<f32>,
        /// Ellipse center as x,y in node-local pixels (same space as node bounds `local_bounds`; pivot-local with `--anchor-mode pivot`).
        #[arg(long, value_name = "X,Y", allow_hyphen_values = true)]
        center: Option<String>,
        /// Ellipse radii as x,y in node-local pixels.
        #[arg(long, value_name = "X,Y", allow_hyphen_values = true)]
        radii: Option<String>,
        /// Polygon points as JSON array or x,y;x,y;... coordinates.
        #[arg(long, value_name = "POINTS")]
        points: Option<String>,
        /// Mask transform position as x,y,z or x,y (z=0).
        #[arg(long, value_name = "X,Y[,Z]", allow_hyphen_values = true)]
        position: Option<String>,
        /// Mask transform rotation in degrees as x,y,z or x,y (z=0).
        #[arg(long, value_name = "X,Y[,Z]", allow_hyphen_values = true)]
        rotation: Option<String>,
        /// Mask transform scale as x,y,z or x,y (z=0).
        #[arg(long, value_name = "X,Y[,Z]", allow_hyphen_values = true)]
        scale: Option<String>,
        /// Mask transform anchor as x,y.
        #[arg(long, value_name = "X,Y", allow_hyphen_values = true)]
        anchor: Option<String>,
        /// Mask feather distance in node-local pixels (scaled with the node transform).
        #[arg(long, value_name = "PIXELS", allow_hyphen_values = true)]
        feather: Option<f32>,
        /// Invert mask coverage (true or false).
        #[arg(long, value_name = "BOOL")]
        invert: Option<bool>,
        /// Mask opacity within 0..=1.
        #[arg(long, value_name = "OPACITY", allow_hyphen_values = true)]
        opacity: Option<f32>,
        /// Mask combine mode: add, subtract, or intersect.
        #[arg(long, value_name = "MODE")]
        mode: Option<String>,
        #[command(flatten)]
        project: ProjectArg,
    },
    /// Update a mask by stable id.
    Update {
        /// Target node id.
        node: String,
        /// Mask id.
        #[arg(long, value_name = "ID")]
        id: String,
        /// Mask name.
        #[arg(long, value_name = "NAME")]
        name: Option<String>,
        /// Enabled flag (true or false).
        #[arg(long, value_name = "BOOL")]
        enabled: Option<bool>,
        /// Replace or change shape type: rect, ellipse, or polygon.
        #[arg(long, value_name = "TYPE")]
        shape: Option<String>,
        /// Replace shape with full mask shape JSON.
        #[arg(long, value_name = "JSON")]
        shape_json: Option<String>,
        /// Rect left coordinate.
        #[arg(long, value_name = "PIXELS", allow_hyphen_values = true)]
        x: Option<f32>,
        /// Rect top coordinate.
        #[arg(long, value_name = "PIXELS", allow_hyphen_values = true)]
        y: Option<f32>,
        /// Rect width.
        #[arg(long, value_name = "PIXELS", allow_hyphen_values = true)]
        width: Option<f32>,
        /// Rect height.
        #[arg(long, value_name = "PIXELS", allow_hyphen_values = true)]
        height: Option<f32>,
        /// Rect corner radius.
        #[arg(long, value_name = "PIXELS", allow_hyphen_values = true)]
        corner_radius: Option<f32>,
        /// Ellipse center as x,y in node-local pixels (same space as node bounds `local_bounds`; pivot-local with `--anchor-mode pivot`).
        #[arg(long, value_name = "X,Y", allow_hyphen_values = true)]
        center: Option<String>,
        /// Ellipse radii as x,y in node-local pixels.
        #[arg(long, value_name = "X,Y", allow_hyphen_values = true)]
        radii: Option<String>,
        /// Polygon points as JSON array or x,y;x,y;... coordinates.
        #[arg(long, value_name = "POINTS")]
        points: Option<String>,
        /// Mask transform position as x,y,z or x,y (z=0).
        #[arg(long, value_name = "X,Y[,Z]", allow_hyphen_values = true)]
        position: Option<String>,
        /// Mask transform rotation in degrees as x,y,z or x,y (z=0).
        #[arg(long, value_name = "X,Y[,Z]", allow_hyphen_values = true)]
        rotation: Option<String>,
        /// Mask transform scale as x,y,z or x,y (z=0).
        #[arg(long, value_name = "X,Y[,Z]", allow_hyphen_values = true)]
        scale: Option<String>,
        /// Mask transform anchor as x,y.
        #[arg(long, value_name = "X,Y", allow_hyphen_values = true)]
        anchor: Option<String>,
        /// Mask feather distance in node-local pixels (scaled with the node transform).
        #[arg(long, value_name = "PIXELS", allow_hyphen_values = true)]
        feather: Option<f32>,
        /// Invert mask coverage (true or false).
        #[arg(long, value_name = "BOOL")]
        invert: Option<bool>,
        /// Mask opacity within 0..=1.
        #[arg(long, value_name = "OPACITY", allow_hyphen_values = true)]
        opacity: Option<f32>,
        /// Mask combine mode: add, subtract, or intersect.
        #[arg(long, value_name = "MODE")]
        mode: Option<String>,
        #[command(flatten)]
        project: ProjectArg,
    },
    /// Remove a mask by stable id.
    Remove {
        /// Target node id.
        node: String,
        /// Mask id.
        #[arg(long, value_name = "ID")]
        id: String,
        #[command(flatten)]
        project: ProjectArg,
    },
    /// List masks attached to a node.
    List {
        /// Target node id.
        node: String,
        #[command(flatten)]
        project: ProjectArg,
    },
}

impl NodeMaskCommand {
    pub fn path(&self) -> &'static str {
        match self {
            Self::Add { .. } => "node.mask.add",
            Self::Update { .. } => "node.mask.update",
            Self::Remove { .. } => "node.mask.remove",
            Self::List { .. } => "node.mask.list",
        }
    }
}

/// Node effect subcommands.
#[derive(Debug, Subcommand)]
pub enum NodeEffectCommand {
    /// Append a blur, shadow, color_adjust, or glow effect to a node.
    Add {
        /// Target node id.
        node: String,
        /// Effect type: blur, shadow, color_adjust, or glow.
        #[arg(long = "type", value_name = "TYPE")]
        effect_type: String,
        /// Blur radius (blur effect).
        #[arg(long, value_name = "PIXELS", allow_hyphen_values = true)]
        radius: Option<f32>,
        /// Shadow color as #rgb, #rrggbb, or #rrggbbaa.
        #[arg(long, value_name = "HEX")]
        color: Option<String>,
        /// Shadow offset as x,y.
        #[arg(long, value_name = "X,Y", allow_hyphen_values = true)]
        offset: Option<String>,
        /// Shadow blur radius.
        #[arg(long, value_name = "PIXELS", allow_hyphen_values = true)]
        blur: Option<f32>,
        /// Color-adjust brightness multiplier (1.0 is identity).
        #[arg(long, value_name = "FACTOR", allow_hyphen_values = true)]
        brightness: Option<f32>,
        /// Color-adjust contrast multiplier (1.0 is identity).
        #[arg(long, value_name = "FACTOR", allow_hyphen_values = true)]
        contrast: Option<f32>,
        /// Color-adjust saturation multiplier (1.0 is identity).
        #[arg(long, value_name = "FACTOR", allow_hyphen_values = true)]
        saturation: Option<f32>,
        /// Glow intensity multiplier (1.0 is identity).
        #[arg(long, value_name = "FACTOR", allow_hyphen_values = true)]
        intensity: Option<f32>,
        #[command(flatten)]
        project: ProjectArg,
    },
    /// Update one effect by its zero-based index.
    Update {
        /// Target node id.
        node: String,
        /// Effect index.
        #[arg(long, value_name = "INDEX")]
        index: usize,
        /// Blur radius (blur effect).
        #[arg(long, value_name = "PIXELS", allow_hyphen_values = true)]
        radius: Option<f32>,
        /// Shadow color (shadow effect).
        #[arg(long, value_name = "HEX")]
        color: Option<String>,
        /// Shadow offset as x,y (shadow effect).
        #[arg(long, value_name = "X,Y", allow_hyphen_values = true)]
        offset: Option<String>,
        /// Shadow blur radius (shadow effect).
        #[arg(long, value_name = "PIXELS", allow_hyphen_values = true)]
        blur: Option<f32>,
        /// Color-adjust brightness multiplier (color_adjust effect).
        #[arg(long, value_name = "FACTOR", allow_hyphen_values = true)]
        brightness: Option<f32>,
        /// Color-adjust contrast multiplier (color_adjust effect).
        #[arg(long, value_name = "FACTOR", allow_hyphen_values = true)]
        contrast: Option<f32>,
        /// Color-adjust saturation multiplier (color_adjust effect).
        #[arg(long, value_name = "FACTOR", allow_hyphen_values = true)]
        saturation: Option<f32>,
        /// Glow intensity multiplier (glow effect).
        #[arg(long, value_name = "FACTOR", allow_hyphen_values = true)]
        intensity: Option<f32>,
        #[command(flatten)]
        project: ProjectArg,
    },
    /// Remove one effect by its zero-based index.
    Remove {
        /// Target node id.
        node: String,
        /// Effect index.
        #[arg(long, value_name = "INDEX")]
        index: usize,
        #[command(flatten)]
        project: ProjectArg,
    },
    /// List effects attached to a node.
    List {
        /// Target node id.
        node: String,
        #[command(flatten)]
        project: ProjectArg,
    },
}

impl NodeEffectCommand {
    pub fn path(&self) -> &'static str {
        match self {
            Self::Add { .. } => "node.effect.add",
            Self::Update { .. } => "node.effect.update",
            Self::Remove { .. } => "node.effect.remove",
            Self::List { .. } => "node.effect.list",
        }
    }
}

/// Node plugin effect subcommands.
#[derive(Debug, Subcommand)]
pub enum NodePluginEffectCommand {
    /// Append a WASM plugin effect attachment to a node.
    Add {
        /// Target node id.
        node: String,
        /// Installed plugin id (NodeId grammar).
        #[arg(long, value_name = "ID")]
        plugin: String,
        /// Static parameter object as JSON (default {}).
        #[arg(long, value_name = "JSON")]
        params: Option<String>,
        /// Whether the effect is enabled (true or false; default true).
        #[arg(long, value_name = "BOOL")]
        enabled: Option<bool>,
        /// Target-pixel padding reach for the effect region (0..=1024; default 0).
        #[arg(long, value_name = "PX", allow_hyphen_values = true)]
        padding: Option<f32>,
        #[command(flatten)]
        project: ProjectArg,
    },
    /// Update one plugin effect attachment by zero-based index.
    Update {
        /// Target node id.
        node: String,
        /// Plugin effect index.
        #[arg(long, value_name = "INDEX")]
        index: usize,
        /// Replacement installed plugin id.
        #[arg(long, value_name = "ID")]
        plugin: Option<String>,
        /// Replacement static parameter object as JSON.
        #[arg(long, value_name = "JSON")]
        params: Option<String>,
        /// Enabled flag (true or false).
        #[arg(long, value_name = "BOOL")]
        enabled: Option<bool>,
        /// Target-pixel padding reach (0..=1024).
        #[arg(long, value_name = "PX", allow_hyphen_values = true)]
        padding: Option<f32>,
        #[command(flatten)]
        project: ProjectArg,
    },
    /// Remove one plugin effect attachment by zero-based index.
    Remove {
        /// Target node id.
        node: String,
        /// Plugin effect index.
        #[arg(long, value_name = "INDEX")]
        index: usize,
        #[command(flatten)]
        project: ProjectArg,
    },
    /// List plugin effect attachments on a node.
    List {
        /// Target node id.
        node: String,
        #[command(flatten)]
        project: ProjectArg,
    },
}

impl NodePluginEffectCommand {
    pub fn path(&self) -> &'static str {
        match self {
            Self::Add { .. } => "node.plugin-effect.add",
            Self::Update { .. } => "node.plugin-effect.update",
            Self::Remove { .. } => "node.plugin-effect.remove",
            Self::List { .. } => "node.plugin-effect.list",
        }
    }
}

/// Asset management commands.
#[derive(Debug, Subcommand)]
pub enum AssetCommand {
    /// List project assets and their resolved state.
    List {
        #[command(flatten)]
        project: ProjectArg,
    },
    /// Copy a source file into the project asset folder and map an asset id (GIF/WebP/JPEG images use their first frame/still; AVIF, HEIC/HEIF, JPEG XL, and JPEG 2000 are still images).
    Import {
        /// Source file to copy (png, gif, webp, jpg, jpeg, bmp, dds, ktx2, tga, ico, cur, xbm, xpm, pcx, pict, pct, dpx, cin, emf, wmf, xwd, ras, sun, sgi, rgb, bw, rgba, tif, tiff, exr, hdr, pic, icns, avif, heic, heif, qoi, jxl, jp2, j2k, j2c, jph, pnm, ppm, pgm, pbm, pam, psd, glb, gltf, mp4, mkv, webm, avi, mov, mxf, apv, m2v, mpv, m1v, ogv, ivf, h264, hevc, h265, ts, flv, wav, aiff, aif, aifc, caf, mp3, ac3, ec3, wv, flac, ogg, oga, opus, or m4a).
        source: PathBuf,
        /// Asset id to map.
        #[arg(long, value_name = "ID")]
        id: String,
        /// Destination file name inside assets/ (defaults to sanitized source name).
        #[arg(long, value_name = "NAME")]
        filename: Option<String>,
        /// Overwrite an existing destination with different bytes.
        #[arg(long)]
        overwrite: bool,
        #[command(flatten)]
        project: ProjectArg,
    },
    /// Remove an asset mapping and optionally its project file.
    Remove {
        /// Asset id.
        asset: String,
        /// Also delete the mapped project asset file when unreferenced.
        #[arg(long)]
        delete_file: bool,
        /// Remove even when scene nodes or timeline clips reference the asset.
        #[arg(long)]
        force: bool,
        #[command(flatten)]
        project: ProjectArg,
    },
    /// Point an asset id at another existing project-relative file.
    Relink {
        /// Asset id.
        asset: String,
        /// Existing relative path inside the project directory (for example assets/logo.png).
        #[arg(long, value_name = "RELATIVE_PATH")]
        path: String,
        #[command(flatten)]
        project: ProjectArg,
    },
    /// Show one asset entry with size, hash, and references.
    Info {
        /// Asset id.
        asset: String,
        #[command(flatten)]
        project: ProjectArg,
    },
}

impl AssetCommand {
    pub fn path(&self) -> &'static str {
        match self {
            Self::List { .. } => "asset.list",
            Self::Import { .. } => "asset.import",
            Self::Remove { .. } => "asset.remove",
            Self::Relink { .. } => "asset.relink",
            Self::Info { .. } => "asset.info",
        }
    }
}

/// Animation authoring commands.
#[derive(Debug, Subcommand)]
pub enum AnimationCommand {
    /// Animation clip commands.
    Clip {
        #[command(subcommand)]
        command: AnimationClipCommand,
    },
    /// Animation channel commands.
    Channel {
        #[command(subcommand)]
        command: AnimationChannelCommand,
    },
    /// Animation keyframe commands.
    Keyframe {
        #[command(subcommand)]
        command: AnimationKeyframeCommand,
    },
    /// Animation channel modifier commands.
    Modifier {
        #[command(subcommand)]
        command: AnimationModifierCommand,
    },
    /// Evaluate one node's animation at a timeline frame/time without rendering.
    Evaluate {
        /// Target node id.
        node: String,
        /// Restrict evaluation to one animation clip on the node.
        #[arg(long, value_name = "ID")]
        clip: Option<String>,
        /// Restrict values to one exact property path.
        #[arg(long, value_name = "PATH")]
        path: Option<String>,
        /// Timeline frame index at the project frame rate or --fps.
        #[arg(long, value_name = "FRAME", conflicts_with = "time")]
        frame: Option<u64>,
        /// Timeline time as rational seconds (NUM/DEN) or decimal seconds.
        #[arg(long, value_name = "TIME", conflicts_with = "frame")]
        time: Option<String>,
        /// Frame rate for --frame as an integer or fraction (defaults to project fps).
        #[arg(long, value_name = "RATE")]
        fps: Option<String>,
        #[command(flatten)]
        project: ProjectArg,
    },
}

impl AnimationCommand {
    pub fn path(&self) -> &'static str {
        match self {
            Self::Clip { command } => command.path(),
            Self::Channel { command } => command.path(),
            Self::Keyframe { command } => command.path(),
            Self::Modifier { command } => command.path(),
            Self::Evaluate { .. } => "animation.evaluate",
        }
    }
}

#[derive(Debug, Subcommand)]
pub enum AnimationClipCommand {
    /// Attach a new empty animation clip to a node.
    Add {
        /// Target node id.
        node: String,
        /// Stable clip id.
        #[arg(long, value_name = "ID")]
        id: String,
        /// Clip name (defaults to the clip id).
        #[arg(long, value_name = "NAME")]
        name: Option<String>,
        /// Clip start rational seconds (NUM/DEN or decimal); defaults to zero.
        #[arg(long, value_name = "TIME")]
        start: Option<String>,
        /// Clip start frame index at the project frame rate.
        #[arg(long, value_name = "FRAME")]
        start_frame: Option<u64>,
        /// Clip duration rational seconds (NUM/DEN or decimal).
        #[arg(long, value_name = "TIME")]
        duration: Option<String>,
        /// Clip duration in frames at the project frame rate.
        #[arg(long, value_name = "FRAMES")]
        duration_frames: Option<u64>,
        #[command(flatten)]
        project: ProjectArg,
    },
    /// Detach and remove an animation clip.
    Remove {
        /// Target node id.
        node: String,
        /// Clip id.
        clip: String,
        #[command(flatten)]
        project: ProjectArg,
    },
    /// List animation clips, optionally for one node.
    List {
        /// Restrict to one node id.
        #[arg(id = "node", value_name = "NODE")]
        node_positional: Option<String>,
        /// Restrict to one node id (equivalent to the positional NODE form).
        #[arg(
            id = "node_option",
            long = "node",
            value_name = "NODE",
            conflicts_with = "node"
        )]
        node: Option<String>,
        #[command(flatten)]
        project: ProjectArg,
    },
    /// Show one animation clip.
    Show {
        /// Target node id.
        node: String,
        /// Clip id.
        clip: String,
        #[command(flatten)]
        project: ProjectArg,
    },
    /// Update a clip's name, start, or duration.
    Update {
        /// Target node id.
        node: String,
        /// Clip id.
        clip: String,
        /// New clip name.
        #[arg(long, value_name = "NAME")]
        name: Option<String>,
        /// New clip start rational seconds (NUM/DEN or decimal).
        #[arg(long, value_name = "TIME")]
        start: Option<String>,
        /// New clip start frame index at the project frame rate.
        #[arg(long, value_name = "FRAME")]
        start_frame: Option<u64>,
        /// New clip duration rational seconds (NUM/DEN or decimal).
        #[arg(long, value_name = "TIME")]
        duration: Option<String>,
        /// New clip duration in frames at the project frame rate.
        #[arg(long, value_name = "FRAMES")]
        duration_frames: Option<u64>,
        #[command(flatten)]
        project: ProjectArg,
    },
    /// Duplicate a clip to a new id at the same, absolute, or offset start.
    Duplicate {
        /// Source node id.
        node: String,
        /// Source clip id.
        clip: String,
        /// New explicit clip id.
        #[arg(long = "new-id", value_name = "ID")]
        new_id: String,
        /// New clip name (defaults to the source clip name).
        #[arg(long, value_name = "NAME")]
        name: Option<String>,
        /// Absolute new clip start rational seconds.
        #[arg(long, value_name = "TIME")]
        start: Option<String>,
        /// Absolute new clip start frame index.
        #[arg(long, value_name = "FRAME")]
        start_frame: Option<u64>,
        /// Relative start offset in frames (negative offsets allowed).
        #[arg(long, value_name = "N", allow_hyphen_values = true)]
        offset_frames: Option<i64>,
        /// Relative start offset rational seconds (signed).
        #[arg(long, value_name = "TIME", allow_hyphen_values = true)]
        offset_time: Option<String>,
        #[command(flatten)]
        project: ProjectArg,
    },
    /// Copy a clip to multiple nodes with staggered starts.
    Stagger {
        /// Source node id.
        source_node: String,
        /// Source clip id.
        clip: String,
        /// Comma-separated target node ids in stagger order.
        #[arg(long, value_name = "NODE1,NODE2,...")]
        nodes: String,
        /// Frame offset applied cumulatively per target index.
        #[arg(long, value_name = "N", allow_hyphen_values = true)]
        offset_frames: i64,
        /// Generated clip id prefix (defaults to the source clip id).
        #[arg(long, value_name = "PREFIX")]
        id_prefix: Option<String>,
        #[command(flatten)]
        project: ProjectArg,
    },
    /// Import one complete animation clip from JSON atomically.
    Import {
        /// Target node id.
        node: String,
        /// AnimationClip JSON file inside the active session folder (max 16 MiB).
        #[arg(long, value_name = "FILE")]
        file: PathBuf,
        /// Replace an existing clip with the same id.
        #[arg(long)]
        replace: bool,
        #[command(flatten)]
        project: ProjectArg,
    },
}

impl AnimationClipCommand {
    pub fn path(&self) -> &'static str {
        match self {
            Self::Add { .. } => "animation.clip.add",
            Self::Remove { .. } => "animation.clip.remove",
            Self::List { .. } => "animation.clip.list",
            Self::Show { .. } => "animation.clip.show",
            Self::Update { .. } => "animation.clip.update",
            Self::Duplicate { .. } => "animation.clip.duplicate",
            Self::Stagger { .. } => "animation.clip.stagger",
            Self::Import { .. } => "animation.clip.import",
        }
    }
}

#[derive(Debug, Subcommand)]
pub enum AnimationChannelCommand {
    /// Add a channel with its first keyframe (channels cannot be empty).
    Add {
        /// Target node id.
        node: String,
        /// Clip id.
        clip: String,
        /// Property path (for example transform.position, opacity, visible, fill_color, style.color, style.font_size, style.letter_spacing, size, corner_radius, stroke.width, stroke.color, generic.scalar:name).
        #[arg(long, value_name = "PATH")]
        path: String,
        /// Keyframe time rational seconds (NUM/DEN or decimal).
        #[arg(long, value_name = "TIME")]
        time: Option<String>,
        /// Keyframe frame index at the project frame rate.
        #[arg(long, value_name = "FRAME")]
        frame: Option<u64>,
        /// Typed keyframe value.
        #[arg(long, value_name = "VALUE", allow_hyphen_values = true)]
        value: String,
        /// Easing: linear, step, hold, ease, ease-in, ease-out, ease-in-out, back-in, back-out, back-in-out, or cubic-bezier(x1,y1,x2,y2).
        #[arg(long, value_name = "EASING")]
        easing: Option<String>,
        #[command(flatten)]
        project: ProjectArg,
    },
    /// Remove a channel from a clip.
    Remove {
        /// Target node id.
        node: String,
        /// Clip id.
        clip: String,
        /// Property path.
        #[arg(long, value_name = "PATH")]
        path: String,
        #[command(flatten)]
        project: ProjectArg,
    },
    /// List channels of a clip.
    List {
        /// Target node id.
        node: String,
        /// Clip id.
        clip: String,
        #[command(flatten)]
        project: ProjectArg,
    },
    /// Shift every keyframe of one channel by a uniform time delta.
    Shift {
        /// Target node id.
        node: String,
        /// Clip id.
        clip: String,
        /// Property path of the channel.
        #[arg(long, value_name = "PATH")]
        path: String,
        /// Signed shift in frames (negative allowed).
        #[arg(long, value_name = "N", allow_hyphen_values = true)]
        frames: Option<i64>,
        /// Signed shift rational seconds (negative allowed).
        #[arg(long, value_name = "TIME", allow_hyphen_values = true)]
        time: Option<String>,
        #[command(flatten)]
        project: ProjectArg,
    },
    /// Replace all keyframes of one channel from a JSON array or {"keyframes":[...]}.
    SetKeyframes {
        /// Target node id.
        node: String,
        /// Clip id.
        clip: String,
        /// Property path of the channel.
        #[arg(long, value_name = "PATH")]
        path: String,
        /// JSON file with keyframes inside the active session folder (max 16 MiB).
        #[arg(long, value_name = "FILE")]
        file: PathBuf,
        /// Create the channel with empty modifiers if it does not exist.
        #[arg(long)]
        create: bool,
        #[command(flatten)]
        project: ProjectArg,
    },
}

impl AnimationChannelCommand {
    pub fn path(&self) -> &'static str {
        match self {
            Self::Add { .. } => "animation.channel.add",
            Self::Remove { .. } => "animation.channel.remove",
            Self::List { .. } => "animation.channel.list",
            Self::Shift { .. } => "animation.channel.shift",
            Self::SetKeyframes { .. } => "animation.channel.set-keyframes",
        }
    }
}

#[derive(Debug, Subcommand)]
pub enum AnimationKeyframeCommand {
    /// Add a keyframe to an existing channel.
    Add {
        /// Target node id.
        node: String,
        /// Clip id.
        clip: String,
        /// Property path.
        #[arg(long, value_name = "PATH")]
        path: String,
        /// Keyframe time rational seconds (NUM/DEN or decimal).
        #[arg(long, value_name = "TIME")]
        time: Option<String>,
        /// Keyframe frame index at the project frame rate.
        #[arg(long, value_name = "FRAME")]
        frame: Option<u64>,
        /// Typed keyframe value.
        #[arg(long, value_name = "VALUE", allow_hyphen_values = true)]
        value: String,
        /// Easing: linear, step, hold, ease, ease-in, ease-out, ease-in-out, back-in, back-out, back-in-out, or cubic-bezier(x1,y1,x2,y2).
        #[arg(long, value_name = "EASING")]
        easing: Option<String>,
        #[command(flatten)]
        project: ProjectArg,
    },
    /// Update a keyframe identified by exact time.
    Update {
        /// Target node id.
        node: String,
        /// Clip id.
        clip: String,
        /// Property path.
        #[arg(long, value_name = "PATH")]
        path: String,
        /// Existing keyframe time rational seconds (NUM/DEN or decimal).
        #[arg(long, value_name = "TIME")]
        time: Option<String>,
        /// Existing keyframe frame index at the project frame rate.
        #[arg(long, value_name = "FRAME")]
        frame: Option<u64>,
        /// New keyframe time rational seconds.
        #[arg(long = "new-time", value_name = "TIME")]
        new_time: Option<String>,
        /// New keyframe frame index at the project frame rate.
        #[arg(long = "new-frame", value_name = "FRAME")]
        new_frame: Option<u64>,
        /// New typed value.
        #[arg(long, value_name = "VALUE", allow_hyphen_values = true)]
        value: Option<String>,
        /// New easing: linear, step, hold, ease, ease-in, ease-out, ease-in-out, back-in, back-out, back-in-out, or cubic-bezier(x1,y1,x2,y2).
        #[arg(long, value_name = "EASING")]
        easing: Option<String>,
        #[command(flatten)]
        project: ProjectArg,
    },
    /// Remove a keyframe identified by exact time.
    Remove {
        /// Target node id.
        node: String,
        /// Clip id.
        clip: String,
        /// Property path.
        #[arg(long, value_name = "PATH")]
        path: String,
        /// Keyframe time rational seconds (NUM/DEN or decimal).
        #[arg(long, value_name = "TIME")]
        time: Option<String>,
        /// Keyframe frame index at the project frame rate.
        #[arg(long, value_name = "FRAME")]
        frame: Option<u64>,
        #[command(flatten)]
        project: ProjectArg,
    },
    /// List keyframes of a clip or one channel.
    List {
        /// Target node id.
        node: String,
        /// Clip id.
        clip: String,
        /// Optional property path filter.
        #[arg(long, value_name = "PATH")]
        path: Option<String>,
        #[command(flatten)]
        project: ProjectArg,
    },
}

impl AnimationKeyframeCommand {
    pub fn path(&self) -> &'static str {
        match self {
            Self::Add { .. } => "animation.keyframe.add",
            Self::Update { .. } => "animation.keyframe.update",
            Self::Remove { .. } => "animation.keyframe.remove",
            Self::List { .. } => "animation.keyframe.list",
        }
    }
}

/// Channel modifier type for `animation modifier add`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum ChannelModifierArg {
    Loop,
    #[value(name = "ping-pong", alias = "ping_pong")]
    PingPong,
}

/// Animation channel modifier commands.
#[derive(Debug, Subcommand)]
pub enum AnimationModifierCommand {
    /// List channel modifiers in a clip, optionally filtered by path.
    List {
        /// Target node id.
        node: String,
        /// Clip id.
        clip: String,
        /// Optional property path filter.
        #[arg(long, value_name = "PATH")]
        path: Option<String>,
        #[command(flatten)]
        project: ProjectArg,
    },
    /// Attach a loop or ping-pong modifier to a channel.
    Add {
        /// Target node id.
        node: String,
        /// Clip id.
        clip: String,
        /// Property path of the channel.
        #[arg(long, value_name = "PATH")]
        path: String,
        /// Modifier type: loop or ping-pong.
        #[arg(long = "type", value_name = "TYPE")]
        modifier_type: ChannelModifierArg,
        /// Total traversals including the initial forward traversal (>= 1; omit for whole clip).
        #[arg(long, value_name = "N")]
        count: Option<u32>,
        #[command(flatten)]
        project: ProjectArg,
    },
    /// Remove the modifier from a channel.
    Remove {
        /// Target node id.
        node: String,
        /// Clip id.
        clip: String,
        /// Property path of the channel.
        #[arg(long, value_name = "PATH")]
        path: String,
        #[command(flatten)]
        project: ProjectArg,
    },
}

impl AnimationModifierCommand {
    pub fn path(&self) -> &'static str {
        match self {
            Self::List { .. } => "animation.modifier.list",
            Self::Add { .. } => "animation.modifier.add",
            Self::Remove { .. } => "animation.modifier.remove",
        }
    }
}

/// Timeline authoring commands.
#[derive(Debug, Subcommand)]
pub enum TimelineCommand {
    /// Show the project timeline or report that it is absent.
    Info {
        #[command(flatten)]
        project: ProjectArg,
    },
    /// Create a timeline on the project.
    Create {
        /// Timeline duration rational seconds (NUM/DEN or decimal).
        #[arg(long, value_name = "TIME")]
        duration: Option<String>,
        /// Timeline duration in frames at the timeline frame rate.
        #[arg(long, value_name = "FRAMES")]
        duration_frames: Option<u64>,
        /// Timeline frame rate; defaults to the project frame rate.
        #[arg(long, value_name = "RATE")]
        fps: Option<String>,
        #[command(flatten)]
        project: ProjectArg,
    },
    /// Set the timeline duration (creates the timeline from the project frame rate if absent).
    SetDuration {
        /// Timeline duration rational seconds (NUM/DEN or decimal).
        #[arg(long, value_name = "TIME")]
        duration: Option<String>,
        /// Timeline duration in frames at the timeline frame rate.
        #[arg(long, value_name = "FRAMES")]
        duration_frames: Option<u64>,
        #[command(flatten)]
        project: ProjectArg,
    },
    /// Set or clear timeline in/out points.
    SetInOut {
        /// In point rational seconds.
        #[arg(long = "in", value_name = "TIME")]
        in_time: Option<String>,
        /// In point frame index.
        #[arg(long, value_name = "FRAME")]
        in_frame: Option<u64>,
        /// Out point rational seconds.
        #[arg(long = "out", value_name = "TIME")]
        out_time: Option<String>,
        /// Out point frame index.
        #[arg(long, value_name = "FRAME")]
        out_frame: Option<u64>,
        /// Clear the in point.
        #[arg(long)]
        clear_in: bool,
        /// Clear the out point.
        #[arg(long)]
        clear_out: bool,
        #[command(flatten)]
        project: ProjectArg,
    },
    /// Track commands.
    Track {
        #[command(subcommand)]
        command: TimelineTrackCommand,
    },
    /// Clip commands.
    Clip {
        #[command(subcommand)]
        command: TimelineClipCommand,
    },
    /// Transition commands.
    Transition {
        #[command(subcommand)]
        command: TimelineTransitionCommand,
    },
    /// Marker commands.
    Marker {
        #[command(subcommand)]
        command: TimelineMarkerCommand,
    },
    /// Report audio tracks, clips, asset availability, mix analysis, and warnings.
    Audio {
        #[command(flatten)]
        project: ProjectArg,
    },
}

impl TimelineCommand {
    pub fn path(&self) -> &'static str {
        match self {
            Self::Info { .. } => "timeline.info",
            Self::Create { .. } => "timeline.create",
            Self::SetDuration { .. } => "timeline.set-duration",
            Self::SetInOut { .. } => "timeline.set-in-out",
            Self::Track { command } => command.path(),
            Self::Clip { command } => command.path(),
            Self::Transition { command } => command.path(),
            Self::Marker { command } => command.path(),
            Self::Audio { .. } => "timeline.audio",
        }
    }
}

#[derive(Debug, Subcommand)]
pub enum TimelineTrackCommand {
    /// Add a track to the timeline.
    Add {
        /// Stable track id.
        #[arg(long, value_name = "ID")]
        id: String,
        /// Track name (defaults to the id).
        #[arg(long, value_name = "NAME")]
        name: Option<String>,
        /// Track kind: video, audio, text, or group.
        #[arg(long, value_name = "KIND")]
        kind: String,
        /// Muted flag (true or false).
        #[arg(long, value_name = "BOOL")]
        muted: Option<bool>,
        /// Locked flag (true or false).
        #[arg(long, value_name = "BOOL")]
        locked: Option<bool>,
        /// Linear track gain for audio mixing (1.0 is unity).
        #[arg(long, value_name = "GAIN", allow_hyphen_values = true)]
        gain: Option<f32>,
        /// Stereo pan in -1..=1 (0.0 is center).
        #[arg(long, value_name = "PAN", allow_hyphen_values = true)]
        pan: Option<f32>,
        /// Solo flag (true or false).
        #[arg(long, value_name = "BOOL")]
        solo: Option<bool>,
        #[command(flatten)]
        project: ProjectArg,
    },
    /// Update a track's name, muted, locked, gain, pan, or solo flags.
    Update {
        /// Track id.
        track: String,
        /// New name.
        #[arg(long, value_name = "NAME")]
        name: Option<String>,
        /// Muted flag (true or false).
        #[arg(long, value_name = "BOOL")]
        muted: Option<bool>,
        /// Locked flag (true or false).
        #[arg(long, value_name = "BOOL")]
        locked: Option<bool>,
        /// Linear track gain for audio mixing (1.0 is unity).
        #[arg(long, value_name = "GAIN", allow_hyphen_values = true)]
        gain: Option<f32>,
        /// Stereo pan in -1..=1 (0.0 is center).
        #[arg(long, value_name = "PAN", allow_hyphen_values = true)]
        pan: Option<f32>,
        /// Solo flag (true or false).
        #[arg(long, value_name = "BOOL")]
        solo: Option<bool>,
        #[command(flatten)]
        project: ProjectArg,
    },
    /// Remove a track and its clips.
    Remove {
        /// Track id.
        track: String,
        #[command(flatten)]
        project: ProjectArg,
    },
    /// List timeline tracks.
    List {
        #[command(flatten)]
        project: ProjectArg,
    },
}

impl TimelineTrackCommand {
    pub fn path(&self) -> &'static str {
        match self {
            Self::Add { .. } => "timeline.track.add",
            Self::Update { .. } => "timeline.track.update",
            Self::Remove { .. } => "timeline.track.remove",
            Self::List { .. } => "timeline.track.list",
        }
    }
}

#[derive(Debug, Subcommand)]
pub enum TimelineClipCommand {
    /// Add a clip to a track.
    Add {
        /// Track id.
        track: String,
        /// Stable clip id.
        #[arg(long, value_name = "ID")]
        id: String,
        /// Clip name (defaults to the id).
        #[arg(long, value_name = "NAME")]
        name: Option<String>,
        /// Clip kind: video, audio, text, group, or image.
        #[arg(long, value_name = "KIND")]
        kind: String,
        /// Asset id (required for media clips and stored for any clip when supplied).
        #[arg(long, value_name = "ASSET")]
        asset: Option<String>,
        /// Clip start rational seconds (defaults to zero).
        #[arg(long, value_name = "TIME")]
        start: Option<String>,
        /// Clip start frame index.
        #[arg(long, value_name = "FRAME")]
        start_frame: Option<u64>,
        /// Clip duration rational seconds.
        #[arg(long, value_name = "TIME")]
        duration: Option<String>,
        /// Clip duration in frames.
        #[arg(long, value_name = "FRAMES")]
        duration_frames: Option<u64>,
        /// Source in point rational seconds.
        #[arg(long, value_name = "TIME")]
        source_in: Option<String>,
        /// Source in frame index.
        #[arg(long, value_name = "FRAME")]
        source_in_frame: Option<u64>,
        /// Source out point rational seconds (exclusive).
        #[arg(long, value_name = "TIME")]
        source_out: Option<String>,
        /// Source out frame index (exclusive).
        #[arg(long, value_name = "FRAME")]
        source_out_frame: Option<u64>,
        /// Playback speed.
        #[arg(long, value_name = "SPEED", allow_hyphen_values = true)]
        speed: Option<f32>,
        /// Linear audio gain.
        #[arg(long, value_name = "GAIN", allow_hyphen_values = true)]
        gain: Option<f32>,
        /// Clip fade-in duration rational seconds.
        #[arg(long, value_name = "TIME")]
        fade_in: Option<String>,
        /// Clip fade-in duration in frames.
        #[arg(long, value_name = "FRAMES")]
        fade_in_frames: Option<u64>,
        /// Clip fade-out duration rational seconds.
        #[arg(long, value_name = "TIME")]
        fade_out: Option<String>,
        /// Clip fade-out duration in frames.
        #[arg(long, value_name = "FRAMES")]
        fade_out_frames: Option<u64>,
        /// Transition-in kind: cross_dissolve, fade, wipe, slide, or dip_to_color.
        #[arg(long, value_name = "KIND")]
        transition_in_kind: Option<String>,
        /// Transition-in duration rational seconds.
        #[arg(long, value_name = "TIME")]
        transition_in_duration: Option<String>,
        /// Transition-in duration in frames.
        #[arg(long, value_name = "FRAMES")]
        transition_in_duration_frames: Option<u64>,
        /// Transition-out kind: cross_dissolve, fade, wipe, slide, or dip_to_color.
        #[arg(long, value_name = "KIND")]
        transition_out_kind: Option<String>,
        /// Transition-out duration rational seconds.
        #[arg(long, value_name = "TIME")]
        transition_out_duration: Option<String>,
        /// Transition-out duration in frames.
        #[arg(long, value_name = "FRAMES")]
        transition_out_duration_frames: Option<u64>,
        #[command(flatten)]
        project: ProjectArg,
    },
    /// Update a clip's fields or move it to another track.
    Update {
        /// Clip id.
        clip: String,
        /// Move the clip to this track id.
        #[arg(long, value_name = "TRACK")]
        track: Option<String>,
        /// New clip name.
        #[arg(long, value_name = "NAME")]
        name: Option<String>,
        /// New clip kind: video, audio, text, group, or image.
        #[arg(long, value_name = "KIND")]
        kind: Option<String>,
        /// New asset id.
        #[arg(long, value_name = "ASSET", conflicts_with = "clear_asset")]
        asset: Option<String>,
        /// Clear the clip asset.
        #[arg(long)]
        clear_asset: bool,
        /// New clip start rational seconds.
        #[arg(long, value_name = "TIME")]
        start: Option<String>,
        /// New clip start frame index.
        #[arg(long, value_name = "FRAME")]
        start_frame: Option<u64>,
        /// New clip duration rational seconds.
        #[arg(long, value_name = "TIME")]
        duration: Option<String>,
        /// New clip duration in frames.
        #[arg(long, value_name = "FRAMES")]
        duration_frames: Option<u64>,
        /// New source in rational seconds.
        #[arg(long, value_name = "TIME")]
        source_in: Option<String>,
        /// New source in frame index.
        #[arg(long, value_name = "FRAME")]
        source_in_frame: Option<u64>,
        /// New source out rational seconds.
        #[arg(long, value_name = "TIME")]
        source_out: Option<String>,
        /// New source out frame index.
        #[arg(long, value_name = "FRAME")]
        source_out_frame: Option<u64>,
        /// Clear the source out bound.
        #[arg(long)]
        clear_source_out: bool,
        /// New playback speed.
        #[arg(long, value_name = "SPEED", allow_hyphen_values = true)]
        speed: Option<f32>,
        /// New linear audio gain.
        #[arg(long, value_name = "GAIN", allow_hyphen_values = true)]
        gain: Option<f32>,
        /// New clip fade-in duration rational seconds.
        #[arg(long, value_name = "TIME")]
        fade_in: Option<String>,
        /// New clip fade-in duration in frames.
        #[arg(long, value_name = "FRAMES")]
        fade_in_frames: Option<u64>,
        /// Clear the clip fade-in.
        #[arg(long)]
        clear_fade_in: bool,
        /// New clip fade-out duration rational seconds.
        #[arg(long, value_name = "TIME")]
        fade_out: Option<String>,
        /// New clip fade-out duration in frames.
        #[arg(long, value_name = "FRAMES")]
        fade_out_frames: Option<u64>,
        /// Clear the clip fade-out.
        #[arg(long)]
        clear_fade_out: bool,
        /// New transition-in kind.
        #[arg(long, value_name = "KIND")]
        transition_in_kind: Option<String>,
        /// New transition-in duration rational seconds.
        #[arg(long, value_name = "TIME")]
        transition_in_duration: Option<String>,
        /// New transition-in duration in frames.
        #[arg(long, value_name = "FRAMES")]
        transition_in_duration_frames: Option<u64>,
        /// Clear the transition-in.
        #[arg(long)]
        clear_transition_in: bool,
        /// New transition-out kind.
        #[arg(long, value_name = "KIND")]
        transition_out_kind: Option<String>,
        /// New transition-out duration rational seconds.
        #[arg(long, value_name = "TIME")]
        transition_out_duration: Option<String>,
        /// New transition-out duration in frames.
        #[arg(long, value_name = "FRAMES")]
        transition_out_duration_frames: Option<u64>,
        /// Clear the transition-out.
        #[arg(long)]
        clear_transition_out: bool,
        #[command(flatten)]
        project: ProjectArg,
    },
    /// Remove a timeline clip.
    Remove {
        /// Clip id.
        clip: String,
        #[command(flatten)]
        project: ProjectArg,
    },
    /// List timeline clips, optionally for one track.
    List {
        /// Restrict to one track id.
        #[arg(long, value_name = "TRACK")]
        track: Option<String>,
        #[command(flatten)]
        project: ProjectArg,
    },
}

impl TimelineClipCommand {
    pub fn path(&self) -> &'static str {
        match self {
            Self::Add { .. } => "timeline.clip.add",
            Self::Update { .. } => "timeline.clip.update",
            Self::Remove { .. } => "timeline.clip.remove",
            Self::List { .. } => "timeline.clip.list",
        }
    }
}

#[derive(Debug, Subcommand)]
pub enum TimelineTransitionCommand {
    /// Set or update one edge transition of a clip.
    Set {
        /// Clip id.
        clip: String,
        /// Clip edge: in or out.
        #[arg(long, value_name = "EDGE")]
        edge: String,
        /// Transition kind: cross_dissolve, fade, wipe, slide, or dip_to_color.
        #[arg(long, value_name = "KIND")]
        kind: String,
        /// Transition duration rational seconds.
        #[arg(long, value_name = "TIME")]
        duration: Option<String>,
        /// Transition duration in frames.
        #[arg(long, value_name = "FRAMES")]
        duration_frames: Option<u64>,
        #[command(flatten)]
        project: ProjectArg,
    },
    /// Clear one edge transition of a clip.
    Clear {
        /// Clip id.
        clip: String,
        /// Clip edge: in or out.
        #[arg(long, value_name = "EDGE")]
        edge: String,
        #[command(flatten)]
        project: ProjectArg,
    },
}

impl TimelineTransitionCommand {
    pub fn path(&self) -> &'static str {
        match self {
            Self::Set { .. } => "timeline.transition.set",
            Self::Clear { .. } => "timeline.transition.clear",
        }
    }
}

#[derive(Debug, Subcommand)]
pub enum TimelineMarkerCommand {
    /// Add a marker.
    Add {
        /// Marker time rational seconds.
        #[arg(long, value_name = "TIME")]
        time: Option<String>,
        /// Marker frame index.
        #[arg(long, value_name = "FRAME")]
        frame: Option<u64>,
        /// Marker name.
        #[arg(long, value_name = "NAME")]
        name: Option<String>,
        #[command(flatten)]
        project: ProjectArg,
    },
    /// Update a marker identified by exact time.
    Update {
        /// Existing marker time rational seconds.
        #[arg(long, value_name = "TIME")]
        time: Option<String>,
        /// Existing marker frame index.
        #[arg(long, value_name = "FRAME")]
        frame: Option<u64>,
        /// New marker time rational seconds.
        #[arg(long = "new-time", value_name = "TIME")]
        new_time: Option<String>,
        /// New marker frame index.
        #[arg(long = "new-frame", value_name = "FRAME")]
        new_frame: Option<u64>,
        /// New marker name.
        #[arg(long, value_name = "NAME")]
        name: Option<String>,
        #[command(flatten)]
        project: ProjectArg,
    },
    /// Remove a marker identified by exact time.
    Remove {
        /// Marker time rational seconds.
        #[arg(long, value_name = "TIME")]
        time: Option<String>,
        /// Marker frame index.
        #[arg(long, value_name = "FRAME")]
        frame: Option<u64>,
        #[command(flatten)]
        project: ProjectArg,
    },
    /// List timeline markers.
    List {
        #[command(flatten)]
        project: ProjectArg,
    },
}

impl TimelineMarkerCommand {
    pub fn path(&self) -> &'static str {
        match self {
            Self::Add { .. } => "timeline.marker.add",
            Self::Update { .. } => "timeline.marker.update",
            Self::Remove { .. } => "timeline.marker.remove",
            Self::List { .. } => "timeline.marker.list",
        }
    }
}

/// Project update flags used by `project update`.
#[derive(Debug, Clone, Args)]
pub struct ProjectEditArgs {
    /// New project name.
    #[arg(long, value_name = "NAME")]
    pub name: Option<String>,
    /// New project frame rate as an integer or fraction (for example 30 or 30000/1001).
    #[arg(long, value_name = "RATE")]
    pub fps: Option<String>,
    /// New scene width in pixels.
    #[arg(long, value_name = "PIXELS", allow_hyphen_values = true)]
    pub width: Option<f32>,
    /// New scene height in pixels.
    #[arg(long, value_name = "PIXELS", allow_hyphen_values = true)]
    pub height: Option<f32>,
    /// New scene background color as #rgb, #rrggbb, or #rrggbbaa.
    #[arg(long, value_name = "HEX")]
    pub background: Option<String>,
    /// Replace scene metadata with a JSON object.
    #[arg(long, value_name = "JSON", conflicts_with = "metadata_file")]
    pub metadata: Option<String>,
    /// Replace scene metadata from a JSON object file.
    #[arg(long, value_name = "FILE", conflicts_with = "metadata")]
    pub metadata_file: Option<PathBuf>,
    /// Remove scene metadata.
    #[arg(long, conflicts_with_all = ["metadata", "metadata_file"])]
    pub clear_metadata: bool,
}

/// Shared definition edit flags used by `precomp create` and `precomp update`.
#[derive(Debug, Clone, Args)]
pub struct PrecompEditArgs {
    /// Definition display name.
    #[arg(long, value_name = "NAME")]
    pub name: Option<String>,

    /// Definition canvas width in pixels (create defaults to the scene width).
    #[arg(long, value_name = "PIXELS", allow_hyphen_values = true)]
    pub width: Option<f32>,

    /// Definition canvas height in pixels (create defaults to the scene height).
    #[arg(long, value_name = "PIXELS", allow_hyphen_values = true)]
    pub height: Option<f32>,

    /// Definition background color as #rgb, #rrggbb, or #rrggbbaa (create default transparent).
    #[arg(long, value_name = "HEX")]
    pub background: Option<String>,

    /// Replace definition content from JSON ({nodes, roots, animations}).
    #[arg(long, value_name = "JSON", conflicts_with = "definition_file")]
    pub definition: Option<String>,

    /// Read replacement definition content JSON from a file inside the active session folder (max 16 MiB).
    #[arg(long, value_name = "FILE")]
    pub definition_file: Option<PathBuf>,
}

/// Top-level `precomp` subcommands.
#[derive(Debug, Subcommand)]
pub enum PrecompCommand {
    /// Create a reusable precomposition definition.
    Create {
        /// Stable precomp definition id.
        #[arg(long, value_name = "ID")]
        id: String,
        #[command(flatten)]
        edit: PrecompEditArgs,
        #[command(flatten)]
        project: ProjectArg,
    },
    /// Update a precomposition definition transactionally.
    Update {
        /// Existing precomp definition id.
        #[arg(long, value_name = "ID")]
        id: String,
        #[command(flatten)]
        edit: PrecompEditArgs,
        #[command(flatten)]
        project: ProjectArg,
    },
    /// Remove an unreferenced precomposition definition.
    Remove {
        /// Existing precomp definition id.
        #[arg(long, value_name = "ID")]
        id: String,
        #[command(flatten)]
        project: ProjectArg,
    },
    /// List precomposition definitions.
    List {
        #[command(flatten)]
        project: ProjectArg,
    },
    /// Show one precomposition definition and its references.
    Show {
        /// Existing precomp definition id.
        #[arg(long, value_name = "ID")]
        id: String,
        #[command(flatten)]
        project: ProjectArg,
    },
}

impl PrecompCommand {
    pub fn path(&self) -> &'static str {
        match self {
            Self::Create { .. } => "precomp.create",
            Self::Update { .. } => "precomp.update",
            Self::Remove { .. } => "precomp.remove",
            Self::List { .. } => "precomp.list",
            Self::Show { .. } => "precomp.show",
        }
    }
}
