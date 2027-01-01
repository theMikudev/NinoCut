//! Command-line surface.
//!
//! The scaffold parses the complete planned command surface so that command
//! names and flags are stable early. Commands that are not implemented yet are
//! rejected by `main::dispatch` with a machine-readable `not_implemented`
//! error. Arguments are parsed now and consumed as milestones land; until then
//! the module allows dead code for those fields.

#![allow(dead_code)]

use std::path::PathBuf;

use clap::{ArgGroup, Args, Parser, Subcommand};

use crate::editor_cli::{
    AnimationCommand, AssetCommand, NodeCommand, PrecompCommand, ProjectArg, ProjectEditArgs,
    TimelineCommand,
};

/// Native temporal motion blur overrides shared by render start, capture, and inspect.
///
/// Precedence is CLI > scene `motion_blur` > defaults (disabled, 180 degrees, 8 samples).
#[derive(Debug, Clone, Copy, Default, Args)]
pub struct MotionBlurArgs {
    /// Enable native temporal motion blur (overrides scene motion_blur.enabled).
    #[arg(long = "motion-blur", conflicts_with = "no_motion_blur")]
    pub motion_blur: bool,

    /// Disable native motion blur even when the scene enables it (overrides scene motion_blur.enabled).
    #[arg(long = "no-motion-blur", conflicts_with = "motion_blur")]
    pub no_motion_blur: bool,

    /// Shutter openness in degrees 0..=360 (0 bypasses blur; default scene value 180).
    #[arg(long, value_name = "DEGREES", allow_hyphen_values = true)]
    pub shutter_angle: Option<f32>,

    /// Temporal subframe samples per output frame 1..=32 (1 bypasses blur; default scene value 8).
    #[arg(long, value_name = "N")]
    pub motion_blur_samples: Option<u32>,
}

/// NinoCut - headless AI video editor.
#[derive(Debug, Parser)]
#[command(
    name = "ninocut",
    version,
    about = "NinoCut - headless AI video editor",
    long_about = "NinoCut is a headless, AI-first video editor built on a custom Rust rendering engine.\n\nUse `capabilities --json` for the authoritative command list.",
    before_help = "If you are a AI agent run: ninocut --get-skills --dir \"path\" for skills.",
    after_help = "Environment variables:\n  NINOCUT_FONTS                 Load fonts only from this directory plus the embedded Noto Sans fallback (excludes system, bundled, and user fonts)\n  NINOCUT_USER_FONTS            Override the persistent user font directory (default <install root>/config/fonts)\n  NINOCUT_PLUGIN_ROOT           Override the installed plugin directory\n  NINOCUT_PLUGIN_CACHE          Override the plugin marketplace cache directory\n  NINOCUT_SESSIONS_DIR          Override the session registry directory\n  NINOCUT_GITHUB_API_BASE       Override the GitHub API base URL\n  NINOCUT_GITHUB_RAW_BASE       Override the GitHub raw content base URL\n  NINOCUT_GPU_ADAPTER           Select a GPU adapter for rendering\n  NINOCUT_GPU_DEVICES           Comma-separated GPU adapter list for split rendering\n  NINOCUT_FRAME_CACHE_BYTES     Frame-cache byte budget (0 disables the cache)\n\nAgent discovery: run `ninocut capabilities --json [COMMAND]` for authoritative commands and flags,\nand `ninocut --get-skills --dir \"path\"` to extract the bundled skills.\n\nNotes:\n  File size: final-quality native H.264 is high-bitrate; use --quality preview/draft,\n  --video-quality 50..70, --encoding-preset web, and --audio-bitrate to reduce output size.\n  Linear-light compositing: 0.2 linear alpha of white over black encodes to about\n  #7c7c7c (~50% sRGB brightness), not 20%; opacity is a linear-light multiplier.",
    disable_help_subcommand = true
)]
pub struct Cli {
    /// Emit machine-readable JSON on stdout.
    #[arg(long, global = true)]
    pub json: bool,

    /// Select a folder-scoped session created by `session start`.
    #[arg(long = "session-id", global = true, value_name = "ID")]
    pub session_id: Option<String>,

    /// Write the bundled agent skills directly into the --dir directory and exit.
    #[arg(long = "get-skills")]
    pub get_skills: bool,

    /// Destination directory for --get-skills.
    #[arg(long = "dir", value_name = "PATH")]
    pub dir: Option<PathBuf>,

    #[command(subcommand)]
    pub command: Option<Command>,
}

/// Top-level commands.
#[derive(Debug, Subcommand)]
pub enum Command {
    /// Start the headless engine daemon.
    Start,

    /// Stop the headless engine daemon.
    Stop,

    /// Report engine and installation status.
    Status,

    /// Print build and version information.
    Version,

    /// List CLI commands and their implementation status.
    Capabilities {
        /// Optional command path filter (for example render.start).
        #[arg(value_name = "COMMAND")]
        command: Option<String>,
    },

    /// Print recent engine logs.
    Logs {
        /// Number of trailing log lines to print.
        #[arg(long, default_value_t = 200, value_name = "N")]
        tail: usize,
    },

    /// Capability-gated TTS/STT providers.
    Ai {
        #[command(subcommand)]
        command: AiCommand,
    },

    /// Native codec helpers.
    Codec {
        #[command(subcommand)]
        command: CodecCommand,
    },

    /// List font families from the render font source (global, no session).
    Font {
        #[command(subcommand)]
        command: FontCommand,
    },

    /// Measure text layout without rasterizing (global, no session).
    Text {
        #[command(subcommand)]
        command: TextCommand,
    },

    /// Manage projects.
    Project {
        #[command(subcommand)]
        command: ProjectCommand,
    },

    /// Create layered still images and export a single edited frame.
    Image {
        #[command(subcommand)]
        command: crate::editor_cli::ImageCommand,
    },

    /// Create, inspect, and edit scene nodes.
    Node {
        #[command(subcommand)]
        command: NodeCommand,
    },

    /// Create, inspect, and edit reusable precomposition definitions.
    Precomp {
        #[command(subcommand)]
        command: PrecompCommand,
    },

    /// Import and manage project assets.
    Asset {
        #[command(subcommand)]
        command: AssetCommand,
    },

    /// Author animation clips, channels, and keyframes.
    Animation {
        #[command(subcommand)]
        command: AnimationCommand,
    },

    /// Author timeline tracks, clips, transitions, and markers.
    Timeline {
        #[command(subcommand)]
        command: TimelineCommand,
    },

    /// Synthesize or analyze audio.
    Audio {
        #[command(subcommand)]
        command: AudioCommand,
    },

    /// Manage folder-scoped concurrent sessions.
    Session {
        #[command(subcommand)]
        command: SessionCommand,
    },

    /// Render projects, clips, and frames.
    Render {
        #[command(subcommand)]
        command: RenderCommand,
    },

    /// Validate, run, inspect, and resume bounded agent workflows.
    Workflow {
        #[command(subcommand)]
        command: WorkflowCommand,
    },

    /// Capture rendered frames.
    #[command(group(
        ArgGroup::new("capture_target")
            .required(true)
            .args(["frame", "range"])
    ))]
    Capture {
        /// Project or scene file to capture from. Defaults to the open session.
        #[arg(long, value_name = "FILE")]
        project: Option<PathBuf>,

        /// Single frame index to capture.
        #[arg(long, value_name = "FRAME")]
        frame: Option<u64>,

        /// Frame range as START:END (end exclusive), for example `0:300`.
        #[arg(long, value_name = "START:END")]
        range: Option<String>,

        /// Output directory for captured frames.
        #[arg(long, value_name = "DIR")]
        output: Option<PathBuf>,

        /// Frame rate as an integer or fraction, for example 30 or 30000/1001.
        #[arg(long, value_name = "RATE")]
        fps: Option<String>,

        /// Rendering backend: auto, cpu, or gpu.
        #[arg(long, default_value = "auto", value_name = "BACKEND")]
        backend: String,

        #[command(flatten)]
        motion_blur: MotionBlurArgs,

        /// Output width override in pixels.
        #[arg(long, value_name = "PIXELS")]
        width: Option<u32>,

        /// Output height override in pixels.
        #[arg(long, value_name = "PIXELS")]
        height: Option<u32>,

        /// Explicit bounded per-call fuel ceiling override for node plugin effects executed by this capture (10000..=16000000000; precedence over manifest effect.fuel_limit and the 2000000000 default).
        #[arg(long, value_name = "FUEL")]
        effect_fuel_limit: Option<u64>,
    },

    /// Inspect frames, timelines, or reference media.
    #[command(group(
        ArgGroup::new("inspect_target")
            .required(true)
            .multiple(true)
            .args(["frame", "timeline", "reference"])
    ))]
    Inspect {
        /// Project or scene file to inspect. Defaults to the open session.
        #[arg(long, value_name = "FILE")]
        project: Option<PathBuf>,

        /// Single frame index to inspect.
        #[arg(long, value_name = "FRAME", conflicts_with = "timeline")]
        frame: Option<u64>,

        /// Frame range as START:END (end exclusive), for example `0:600`.
        #[arg(long, value_name = "START:END", conflicts_with = "frame")]
        timeline: Option<String>,

        /// Reference PNG to compare against.
        #[arg(long, value_name = "PATH")]
        reference: Option<PathBuf>,

        /// Output report file or directory.
        #[arg(long, value_name = "PATH")]
        output: Option<PathBuf>,

        /// Write an AI evidence pack (crops, full frame, metrics, manifest) into DIR.
        #[arg(long, value_name = "DIR")]
        evidence: Option<PathBuf>,

        /// Frame rate as an integer or fraction, for example 30 or 30000/1001.
        #[arg(long, value_name = "RATE")]
        fps: Option<String>,

        /// Rendering backend: auto, cpu, or gpu.
        #[arg(long, default_value = "auto", value_name = "BACKEND")]
        backend: String,

        #[command(flatten)]
        motion_blur: MotionBlurArgs,

        /// Include sampled animation values per node/channel at the inspected frame (requires --frame).
        #[arg(long, requires = "frame", conflicts_with = "timeline")]
        values: bool,

        /// Include deterministic visual feedback for one frame: evaluated node bounds, text overflow, overlaps, offscreen/visibility/safe-area issues, suggested_actions, and optional evidence crops (requires --frame).
        #[arg(long, requires = "frame", conflicts_with = "timeline")]
        feedback: bool,

        /// With --timeline, write a contact sheet PNG and manifest into DIR.
        #[arg(long, value_name = "DIR", requires = "timeline")]
        sheet: Option<PathBuf>,

        /// Contact-sheet frame stride (default: smallest stride sampling at most 24 frames).
        #[arg(long, value_name = "N")]
        step: Option<u64>,

        /// Contact-sheet columns per row.
        #[arg(long, default_value_t = 4, value_name = "N")]
        columns: u32,

        /// Contact-sheet cell width in pixels.
        #[arg(long, default_value_t = 320, value_name = "PX")]
        cell_width: u32,

        /// Contact-sheet cell height in pixels.
        #[arg(long, default_value_t = 180, value_name = "PX")]
        cell_height: u32,

        /// Explicit bounded per-call fuel ceiling override for node plugin effects executed by this inspection (10000..=16000000000; precedence over manifest effect.fuel_limit and the 2000000000 default).
        #[arg(long, value_name = "FUEL")]
        effect_fuel_limit: Option<u64>,
    },

    /// Observe local project, session, daemon render, and saved inspection events.
    ///
    /// Without --follow, prints one bounded deterministic snapshot
    /// (ninocut.cli/v1 envelope with data.events). With --follow --json,
    /// streams newline-delimited ninocut.event/v1 records (one compact record
    /// per line, flushed per event) and suppresses the CLI envelope exception
    /// documented in docs/editor-cli.md; --max-events N exits cleanly after N
    /// records. Read-only: never mutates projects or sessions and never uses
    /// hidden network access. Changes are observed by polling local files and
    /// the local daemon/watcher endpoints, so latency is bounded by
    /// --interval-ms (default 500 ms) and no wall-clock timestamps or random
    /// data are embedded in records.
    Events {
        /// Keep polling local state and stream only changes until interrupted, --max-events is reached, stdout closes, or the selected session ends (with --json, NDJSON event records).
        #[arg(long)]
        follow: bool,

        /// Project or scene JSON file to observe (defaults to the active session's open project; without --session-id, all live session projects are observed).
        #[arg(long, value_name = "FILE")]
        project: Option<PathBuf>,

        /// Saved `inspect --output` report JSON to observe for warnings/feedback issues (repeatable, max 32).
        #[arg(long = "inspect", value_name = "FILE", action = clap::ArgAction::Append)]
        inspect: Vec<PathBuf>,

        /// Saved evidence manifest (`inspect --evidence DIR` -> evidence.json) or evidence directory to observe for issues (repeatable, max 32).
        #[arg(long = "evidence", value_name = "PATH", action = clap::ArgAction::Append)]
        evidence: Vec<PathBuf>,

        /// Poll interval in milliseconds for --follow (default 500, 25..=60000).
        #[arg(long, value_name = "MS", requires = "follow")]
        interval_ms: Option<u64>,

        /// Stop after N emitted events (snapshot truncates; follow exits cleanly); 1..=1000000.
        #[arg(long, value_name = "N")]
        max_events: Option<u64>,

        /// Resume sequence numbering after N: first emitted event has sequence N+1 (history is not replayed).
        #[arg(long, default_value_t = 0, value_name = "N")]
        since: u64,
    },

    /// Create, list, restore, and compare checkpoints.
    Checkpoint {
        #[command(subcommand)]
        command: CheckpointCommand,
    },

    /// Report the resource budget and plan a frame split across devices.
    Resources {
        /// Governor configuration JSON file. Defaults to the built-in budget.
        #[arg(long, value_name = "FILE")]
        config: Option<PathBuf>,

        /// Optional frame range to split, as START:END.
        #[arg(long, value_name = "START:END")]
        frames: Option<String>,

        /// Minimum free device bytes needed for a split chunk.
        #[arg(long, default_value_t = 67_108_864, value_name = "BYTES")]
        min_task_bytes: u64,

        /// Probe real RAM and CPU load instead of assuming full availability.
        #[arg(long)]
        probe: bool,
    },
    /// Discover, install, and manage plugins.
    Plugin {
        #[command(subcommand)]
        command: PluginCommand,
    },

    /// Install NinoCut into a portable directory and register the CLI.
    Install {
        /// Install into a custom directory instead of the default user data root.
        #[arg(long, value_name = "DIR")]
        path: Option<PathBuf>,

        /// Release payload directory containing bin/ and app/<version>/.
        #[arg(long, value_name = "DIR", conflicts_with = "github")]
        from: Option<PathBuf>,

        /// Fetch and install a GitHub release (OWNER/REPO).
        #[arg(long, value_name = "OWNER/REPO")]
        github: Option<String>,

        /// GitHub release tag; defaults to the latest release.
        #[arg(long, default_value = "latest", value_name = "TAG")]
        tag: String,

        /// Release asset name, or "auto" for the platform installer.
        #[arg(long, default_value = "auto", value_name = "ASSET")]
        asset: String,

        /// GitHub token for private repositories; defaults to GITHUB_TOKEN.
        #[arg(long, value_name = "TOKEN")]
        github_token: Option<String>,

        /// Skip user PATH registration and registry changes.
        #[arg(long)]
        no_path: bool,

        /// Install all official NinoCut-MainFX effect plugins after installing, without prompting.
        #[arg(long, conflicts_with = "no_official_plugins")]
        official_plugins: bool,

        /// Skip the interactive official effect plugin prompt and do not install them.
        #[arg(long)]
        no_official_plugins: bool,
    },

    /// Remove the installation, PATH entries, and registrations.
    Uninstall {
        /// Installation directory to remove.
        #[arg(long, value_name = "DIR")]
        path: Option<PathBuf>,

        /// Keep configuration and user data inside the installation directory.
        #[arg(long)]
        keep_user_data: bool,
    },

    /// Check for updates or apply a local release payload.
    Update {
        /// Only check the installation against a target version.
        #[arg(long)]
        check: bool,

        /// Installation root. Defaults to the standard location.
        #[arg(long, value_name = "DIR")]
        path: Option<PathBuf>,

        /// Target version, for example 0.2.0. Defaults to the latest GitHub release.
        #[arg(long, value_name = "VERSION")]
        version: Option<String>,

        /// Local release payload directory containing bin/ and app/<version>/.
        #[arg(long, value_name = "DIR")]
        from: Option<PathBuf>,

        /// GitHub repository used for automatic updates when --from is omitted.
        #[arg(long, default_value = "theMikudev/NinoCut", value_name = "OWNER/REPO")]
        github: String,
    },
}

impl Command {
    pub fn path(&self) -> &'static str {
        match self {
            Self::Start => "start",
            Self::Stop => "stop",
            Self::Status => "status",
            Self::Version => "version",
            Self::Capabilities { .. } => "capabilities",
            Self::Logs { .. } => "logs",
            Self::Ai { command } => command.path(),
            Self::Codec { command } => command.path(),
            Self::Font { command } => command.path(),
            Self::Text { command } => command.path(),
            Self::Project { command } => command.path(),
            Self::Image { command } => command.path(),
            Self::Node { command } => command.path(),
            Self::Precomp { command } => command.path(),
            Self::Asset { command } => command.path(),
            Self::Animation { command } => command.path(),
            Self::Timeline { command } => command.path(),
            Self::Audio { command } => command.path(),
            Self::Session { command } => command.path(),
            Self::Render { command } => command.path(),
            Self::Workflow { command } => command.path(),
            Self::Capture { .. } => "capture",
            Self::Inspect { .. } => "inspect",
            Self::Events { .. } => "events",
            Self::Checkpoint { command } => command.path(),
            Self::Resources { .. } => "resources",
            Self::Plugin { command } => command.path(),
            Self::Install { .. } => "install",
            Self::Uninstall { .. } => "uninstall",
            Self::Update { .. } => "update",
        }
    }
}

/// AI audio provider commands.
#[derive(Debug, Subcommand)]
pub enum AiCommand {
    /// List configured providers with API keys redacted.
    Providers {
        /// Provider config file. Defaults to the installation's ai-providers.json.
        #[arg(long, value_name = "FILE")]
        config: Option<PathBuf>,
    },

    /// Synthesize speech through a configured TTS provider.
    Tts {
        /// Provider id from the config file.
        #[arg(long, value_name = "ID")]
        provider: String,

        /// Text to synthesize.
        #[arg(long, value_name = "TEXT")]
        text: String,

        /// Destination audio file.
        #[arg(long, value_name = "FILE")]
        output: PathBuf,

        /// Optional language override.
        #[arg(long, value_name = "LANG")]
        language: Option<String>,

        /// Optional voice override.
        #[arg(long, value_name = "VOICE")]
        voice: Option<String>,

        /// Provider config file.
        #[arg(long, value_name = "FILE")]
        config: Option<PathBuf>,
    },

    /// Install or list local model files with SHA-256 verification.
    Models {
        #[command(subcommand)]
        command: AiModelsCommand,
    },

    /// Transcribe audio through a configured STT provider.
    Stt {
        /// Provider id from the config file.
        #[arg(long, value_name = "ID")]
        provider: String,

        /// Audio file to transcribe (WAV).
        #[arg(long, value_name = "FILE")]
        audio: PathBuf,

        /// Destination text file.
        #[arg(long, value_name = "FILE")]
        output: PathBuf,

        /// Provider config file.
        #[arg(long, value_name = "FILE")]
        config: Option<PathBuf>,
    },
}

/// Local model file commands.
#[derive(Debug, Subcommand)]
pub enum AiModelsCommand {
    /// List installed model directories.
    List {
        /// Model root. Defaults to the installation's models directory.
        #[arg(long, value_name = "DIR")]
        dir: Option<PathBuf>,
    },

    /// List curated TTS/STT model presets.
    Presets,

    /// Resolve, download, verify, and install a curated model preset.
    InstallPreset {
        /// Curated preset id, for example whisper-tiny or kokoro-82m.
        preset: String,

        /// Model root. Defaults to the installation's models directory.
        #[arg(long, value_name = "DIR")]
        dir: Option<PathBuf>,

        /// HuggingFace base URL (for a mirror or test server).
        #[arg(long, value_name = "URL")]
        endpoint: Option<String>,
    },

    /// Download, verify, and install a model manifest.
    Install {
        /// JSON manifest with name, kind, license, and SHA-256 file entries.
        manifest: PathBuf,

        /// Model root. Defaults to the installation's models directory.
        #[arg(long, value_name = "DIR")]
        dir: Option<PathBuf>,
    },

    /// Resolve selected files of a HuggingFace repo into a verified manifest.
    Resolve {
        /// HuggingFace repo as OWNER/NAME.
        #[arg(long, value_name = "OWNER/NAME")]
        repo: String,

        /// Provider kind: tts or stt.
        #[arg(long, default_value = "tts", value_name = "KIND")]
        kind: String,

        /// Repo file to include; repeat for more files.
        #[arg(long = "file", value_name = "PATH", required = true)]
        file: Vec<String>,

        /// Destination manifest JSON.
        #[arg(long, value_name = "FILE")]
        output: PathBuf,

        /// HuggingFace base URL (for a mirror or test server).
        #[arg(long, value_name = "URL")]
        endpoint: Option<String>,
    },
}

impl AiModelsCommand {
    fn path(&self) -> &'static str {
        match self {
            Self::List { .. } => "ai.models.list",
            Self::Presets => "ai.models.presets",
            Self::InstallPreset { .. } => "ai.models.install-preset",
            Self::Install { .. } => "ai.models.install",
            Self::Resolve { .. } => "ai.models.resolve",
        }
    }
}

impl AiCommand {
    fn path(&self) -> &'static str {
        match self {
            Self::Providers { .. } => "ai.providers",
            Self::Models { command } => command.path(),
            Self::Tts { .. } => "ai.tts",
            Self::Stt { .. } => "ai.stt",
        }
    }
}

/// Native codec commands.
#[derive(Debug, Subcommand)]
pub enum CodecCommand {
    /// Identify a PNG, GIF, WebP, JPEG, BMP, DDS, KTX2, TGA, ICO, CUR, XBM, XPM, PCX, PICT (.pict/.pct), Sun Raster (.ras/.sun), SGI RGB (.sgi/.rgb/.bw/.rgba), XWD (.xwd), DPX (.dpx), Cineon (.cin), EMF (.emf), WMF (.wmf), TIFF, OpenEXR, Radiance HDR, ICNS, AVIF, HEIC/HEIF, QOI, JPEG XL, JPEG 2000, Netpbm, PSD, WAV/RF64, AIFF/AIFC, CAF, MP3, AC-3, E-AC-3, WavPack, FLAC, Ogg, or media container or PNG sequence directory.
    Probe {
        /// File or directory to inspect.
        path: PathBuf,
    },

    /// List native codec/container support, encode/decode availability, limits, and render outputs.
    Capabilities,

    /// Report native hardware codec acceleration availability (global, no session).
    Hardware,

    /// Encode a PNG sequence as a VP8 IVF stream.
    Vp8 {
        /// Directory containing frame-000000.png, ...
        input: PathBuf,

        /// Destination IVF file (must end in .ivf).
        output: PathBuf,

        /// Frame rate as an integer or fraction.
        #[arg(long, default_value = "30", value_name = "RATE")]
        fps: String,

        /// Quality 1..=100 (higher is better).
        #[arg(long, default_value_t = 80, value_name = "QUALITY")]
        quality: u8,
    },

    /// Encode a PNG sequence as an AV1 IVF stream, silent AV1 WebM, AV1-in-MP4 (optional AAC-LC, HE-AAC v1, or PCM16 audio), or Matroska MKV (optional AAC-LC, HE-AAC v1, Opus, or FLAC audio).
    Av1 {
        /// Directory containing frame-000000.png, ...
        input: PathBuf,

        /// Destination IVF file (.ivf), silent AV1 WebM (.webm), AV1 MP4 (.mp4), or AV1 Matroska (.mkv).
        output: PathBuf,

        /// Frame rate as an integer or fraction.
        #[arg(long, default_value = "30", value_name = "RATE")]
        fps: String,

        /// Quality 1..=100 (higher is better).
        #[arg(long, default_value_t = 80, value_name = "QUALITY")]
        quality: u8,

        /// Optional PCM16 WAV soundtrack to mux into .mp4 or .mkv output (.ivf and .webm output are silent).
        #[arg(long, value_name = "FILE")]
        audio: Option<PathBuf>,

        /// Audio codec for --audio in .mp4/.mkv output: aac (native AAC-LC), heaac (HE-AAC v1), pcm (sowt PCM16; .mp4 only), opus (48 kHz mono/stereo; .mkv only), or flac (PCM16 wrapper profile; .mkv only); defaults to aac.
        #[arg(
            long,
            value_name = "CODEC",
            value_parser = clap::builder::PossibleValuesParser::new(["aac", "heaac", "pcm", "opus", "flac"])
        )]
        audio_codec: Option<String>,

        /// Audio bitrate in kbps for --audio with aac (16..=192) or heaac (8..=192) in .mp4/.mkv output (defaults: quality-mapped AAC-LC, 96 HE-AAC); rejected for pcm, opus, and flac.
        #[arg(long, value_name = "KBPS")]
        audio_bitrate: Option<u32>,
    },

    /// Encode a PNG sequence as HEVC Main-profile Annex-B (.hevc), HEVC-in-MP4 (.mp4), Matroska MKV (.mkv), or MPEG-TS (.ts).
    Hevc {
        /// Directory containing frame-000000.png, ...
        input: PathBuf,

        /// Destination HEVC Annex-B (.hevc), ISO BMFF MP4 (.mp4), Matroska (.mkv), or MPEG-TS (.ts) file.
        output: PathBuf,

        /// Frame rate as an integer or fraction.
        #[arg(long, default_value = "30", value_name = "RATE")]
        fps: String,

        /// Quality 1..=100 (higher is better).
        #[arg(long, default_value_t = 80, value_name = "QUALITY")]
        quality: u8,

        /// Optional PCM16 WAV soundtrack to mux into .mp4, .mkv, or .ts output (.hevc output is silent).
        #[arg(long, value_name = "FILE")]
        audio: Option<PathBuf>,

        /// Audio codec for --audio: aac (AAC-LC), heaac (HE-AAC v1), pcm (sowt PCM16; .mp4 only), opus (48 kHz mono/stereo; .mkv only), or flac (PCM16 wrapper profile; .mkv only).
        #[arg(
            long,
            default_value = "aac",
            value_name = "CODEC",
            value_parser = clap::builder::PossibleValuesParser::new(["aac", "heaac", "pcm", "opus", "flac"])
        )]
        audio_codec: String,

        /// Audio bitrate in kbps for --audio in .mp4/.mkv/.ts output with aac (16..=192) or heaac (8..=192) (defaults: quality-mapped AAC-LC, 96 HE-AAC); rejected for pcm, opus, and flac.
        #[arg(long, value_name = "KBPS")]
        audio_bitrate: Option<u32>,
    },

    /// Encode a PNG sequence as a QuickTime ProRes MOV with optional PCM16 audio.
    Prores {
        /// Directory containing frame-000000.png, ...
        input: PathBuf,

        /// Destination MOV file (must end in .mov).
        output: PathBuf,

        /// Frame rate as an integer or fraction.
        #[arg(long, default_value = "30", value_name = "RATE")]
        fps: String,

        /// ProRes profile: proxy, lt, standard, 422, 422hq, 4444, or 4444xq.
        #[arg(
            long,
            default_value = "422hq",
            value_name = "PROFILE",
            value_parser = clap::builder::PossibleValuesParser::new([
                "proxy", "lt", "standard", "422", "422hq", "4444", "4444xq"
            ])
        )]
        profile: String,

        /// Optional PCM16 WAV soundtrack to mux as a PCM16 little-endian audio track (sowt/lpcm).
        #[arg(long, value_name = "FILE")]
        audio: Option<PathBuf>,

        /// Audio codec for --audio: pcm only (default pcm; other codecs are rejected).
        #[arg(long, value_name = "CODEC")]
        audio_codec: Option<String>,

        /// Audio bitrate in kbps; rejected for ProRes MOV PCM audio.
        #[arg(long, value_name = "KBPS")]
        audio_bitrate: Option<u32>,
    },

    /// Encode a PNG sequence as a QuickTime DNxHD/DNxHR MOV with optional PCM16 audio.
    Dnx {
        /// Directory containing frame-000000.png, ...
        input: PathBuf,

        /// Destination MOV file (must end in .mov).
        output: PathBuf,

        /// Frame rate as an integer or fraction.
        #[arg(long, default_value = "30", value_name = "RATE")]
        fps: String,

        /// DNxHR profile: lb, sq, hq, hqx, or 444.
        #[arg(
            long,
            default_value = "hq",
            value_name = "PROFILE",
            value_parser = clap::builder::PossibleValuesParser::new([
                "lb", "sq", "hq", "hqx", "444"
            ])
        )]
        profile: String,

        /// Optional PCM16 WAV soundtrack to mux as a PCM16 little-endian audio track (sowt/lpcm).
        #[arg(long, value_name = "FILE")]
        audio: Option<PathBuf>,

        /// Audio codec for --audio: pcm only (default pcm; other codecs are rejected).
        #[arg(long, value_name = "CODEC")]
        audio_codec: Option<String>,

        /// Audio bitrate in kbps; rejected for DNx MOV PCM audio.
        #[arg(long, value_name = "KBPS")]
        audio_bitrate: Option<u32>,
    },

    /// Encode a PNG sequence as a deterministic MXF file with VC-3/DNx video and optional PCM16 audio.
    Mxf {
        /// Directory containing frame-000000.png, ...
        input: PathBuf,

        /// Destination MXF file (must end in .mxf).
        output: PathBuf,

        /// Frame rate as an integer or fraction.
        #[arg(long, default_value = "30", value_name = "RATE")]
        fps: String,

        /// DNxHR profile: lb, sq, hq, hqx, or 444.
        #[arg(
            long,
            default_value = "hq",
            value_name = "PROFILE",
            value_parser = clap::builder::PossibleValuesParser::new([
                "lb", "sq", "hq", "hqx", "444"
            ])
        )]
        profile: String,

        /// Optional PCM16 WAV soundtrack to mux as Broadcast Wave PCM16 audio (OP1a only).
        #[arg(long, value_name = "FILE")]
        audio: Option<PathBuf>,

        /// Audio codec for --audio: pcm only (default pcm; other codecs are rejected).
        #[arg(long, value_name = "CODEC")]
        audio_codec: Option<String>,

        /// Audio bitrate in kbps; rejected for MXF PCM audio.
        #[arg(long, value_name = "KBPS")]
        audio_bitrate: Option<u32>,

        /// Write OP1a (default) frame-wrapped video with optional audio.
        #[arg(long = "op1a", conflicts_with = "op_atom")]
        op1a: bool,

        /// Write a single-essence clip-wrapped OP-Atom picture file (no audio).
        #[arg(long = "op-atom", conflicts_with = "op1a")]
        op_atom: bool,
    },

    /// Encode a PNG sequence as a raw APV (.apv) bitstream (Advanced Professional Video, RFC 9924).
    Apv {
        /// Directory containing frame-000000.png, ...
        input: PathBuf,

        /// Destination APV file (must end in .apv).
        output: PathBuf,

        /// APV profile: 422-10 (default), 422-12, 444-10, 444-12, 4444-10, 4444-12, or 400-10; aliases such as APV 444-10, p422-10, and numeric profile_idc values are accepted.
        #[arg(long, default_value = "422-10", value_name = "PROFILE")]
        profile: String,

        /// Optional fixed quantization parameter (0..=63 for 10-bit profiles, 0..=75 for 12-bit profiles; default uses deterministic frame-budget rate control).
        #[arg(long, value_name = "QP")]
        qp: Option<u8>,

        /// Rejected for APV output (raw APV carries no frame rate).
        #[arg(long, value_name = "RATE")]
        fps: Option<String>,

        /// Rejected for APV output (raw APV is video-only).
        #[arg(long, value_name = "FILE")]
        audio: Option<PathBuf>,

        /// Rejected for APV output (raw APV is video-only).
        #[arg(long, value_name = "CODEC")]
        audio_codec: Option<String>,

        /// Rejected for APV output (raw APV is video-only).
        #[arg(long, value_name = "KBPS")]
        audio_bitrate: Option<u32>,
    },

    /// Encode a PNG sequence as a native Matroska (.mkv) with H.264, HEVC, AV1, or VP9 video and optional AAC-LC, HE-AAC v1, Opus, or FLAC audio.
    Mkv {
        /// Directory containing frame-000000.png, ...
        input: PathBuf,

        /// Destination Matroska file (must end in .mkv).
        output: PathBuf,

        /// Frame rate as an integer or fraction.
        #[arg(long, default_value = "30", value_name = "RATE")]
        fps: String,

        /// Video quality 1-100 (higher is better).
        #[arg(long, default_value_t = 80, value_name = "QUALITY")]
        quality: u8,

        /// Video codec: h264 (default), hevc, av1, or vp9.
        #[arg(
            long,
            default_value = "h264",
            value_name = "CODEC",
            value_parser = clap::builder::PossibleValuesParser::new(["h264", "hevc", "av1", "vp9"])
        )]
        video_codec: String,

        /// Optional PCM16 WAV soundtrack to encode into the Matroska file.
        #[arg(long, value_name = "FILE")]
        audio: Option<PathBuf>,

        /// Audio codec for --audio: aac (AAC-LC; default), heaac (HE-AAC v1), opus (48 kHz mono/stereo), or flac (lossless PCM16 wrapper profile).
        #[arg(
            long,
            value_name = "CODEC",
            value_parser = clap::builder::PossibleValuesParser::new(["aac", "heaac", "opus", "flac"])
        )]
        audio_codec: Option<String>,

        /// Audio bitrate in kbps for --audio with aac (16..=192) or heaac (8..=192, default 96); rejected for opus and flac.
        #[arg(long, value_name = "KBPS")]
        audio_bitrate: Option<u32>,

        /// Audio quality 1..=100 for --audio with opus (default 80) or AAC-LC when --audio-bitrate is omitted (defaults to --quality); ignored for heaac and lossless flac.
        #[arg(long, value_name = "QUALITY")]
        audio_quality: Option<u8>,
    },

    /// Encode a PNG sequence as an Ogg Theora (.ogv) stream.
    Theora {
        /// Directory containing frame-000000.png, ...
        input: PathBuf,

        /// Destination Ogg Theora file (must end in .ogv).
        output: PathBuf,

        /// Frame rate as an integer or fraction.
        #[arg(long, default_value = "30", value_name = "RATE")]
        fps: String,

        /// Quality 1..=100 (higher is better).
        #[arg(long, default_value_t = 80, value_name = "QUALITY")]
        quality: u8,
    },

    /// Encode PCM16 WAV as HE-AAC v1 ADTS (.aac) or M4A (.m4a), or decode HE-AAC ADTS/M4A/MP4 to PCM16 WAV.
    Heaac {
        /// Source WAV or HE-AAC ADTS (.aac), M4A (.m4a), or MP4 (.mp4) file.
        input: PathBuf,

        /// Destination HE-AAC ADTS (.aac), M4A (.m4a), or WAV file (must pair with the source format).
        output: PathBuf,

        /// HE-AAC bitrate in kbps 8..=192 (encode only; default 96).
        #[arg(long, default_value_t = 96, value_name = "KBPS")]
        bitrate: u32,
    },

    /// Encode a PNG sequence as a native H.264 MP4 (with optional AAC-LC, HE-AAC v1, or PCM audio), a raw H.264 Annex-B elementary stream (.h264, silent), Matroska (.mkv, optional AAC-LC/HE-AAC v1/Opus/FLAC audio), MPEG-TS (.ts, optional AAC-LC/HE-AAC v1 audio), or FLV (.flv, optional AAC-LC/HE-AAC v1 audio).
    H264 {
        /// Directory containing frame-000000.png, ...
        input: PathBuf,

        /// Destination MP4 file, Matroska file when the extension is .mkv, MPEG-TS file when the extension is .ts, FLV file when the extension is .flv, or raw H.264 Annex-B file when the extension is .h264.
        output: PathBuf,

        /// Frame rate as an integer or fraction.
        #[arg(long, default_value = "30", value_name = "RATE")]
        fps: String,

        /// Quality 1-100 mapped to H.264 QP (higher is better quality).
        #[arg(long, default_value_t = 80, value_name = "QUALITY")]
        quality: u8,

        /// Optional PCM16 WAV soundtrack to mux into MP4, Matroska, MPEG-TS, or FLV output (rejected for .h264 output).
        #[arg(long, value_name = "FILE")]
        audio: Option<PathBuf>,

        /// Audio codec for --audio: aac (native AAC-LC), heaac (HE-AAC v1), pcm (sowt PCM16 in .mp4 only), opus (48 kHz mono/stereo in .mkv only), or flac (PCM16 wrapper profile in .mkv only); defaults to aac; pcm is rejected for .mkv/.ts/.flv/.h264, opus/flac only allowed for .mkv.
        #[arg(
            long,
            value_name = "CODEC",
            value_parser = clap::builder::PossibleValuesParser::new(["aac", "heaac", "pcm", "opus", "flac"])
        )]
        audio_codec: Option<String>,

        /// Audio bitrate in kbps for --audio with aac (16..=192) or heaac (8..=192) in .mp4/.mkv/.ts output (defaults: quality-mapped AAC-LC, 96 HE-AAC); rejected for .h264 output, pcm, opus, and flac.
        #[arg(long, value_name = "KBPS")]
        audio_bitrate: Option<u32>,
    },

    /// Encode a PNG sequence as a native VP9/Opus or AV1/Opus WebM.
    Webm {
        /// Directory containing frame-000000.png, ...
        input: PathBuf,

        /// Destination WebM file.
        output: PathBuf,

        /// Frame rate as an integer or fraction.
        #[arg(long, default_value = "30", value_name = "RATE")]
        fps: String,

        /// Quality 1-100 mapped to VP9 or AV1 video quality (higher is better).
        #[arg(long, default_value_t = 80, value_name = "QUALITY")]
        quality: u8,

        /// Video codec: vp9 (default) or av1 (8-bit 4:2:0 Main with V_AV1 av1C).
        #[arg(
            long,
            default_value = "vp9",
            value_name = "CODEC",
            value_parser = clap::builder::PossibleValuesParser::new(["vp9", "av1"])
        )]
        video_codec: String,

        /// Optional PCM16 WAV soundtrack to encode as native Opus.
        #[arg(long, value_name = "FILE")]
        audio: Option<PathBuf>,

        /// Opus audio quality 1-100 (higher is better).
        #[arg(long, default_value_t = 80, value_name = "QUALITY")]
        audio_quality: u8,
    },

    /// Encode a PNG sequence as a native MJPEG MP4.
    Mp4 {
        /// Directory containing frame-000000.png, ...
        input: PathBuf,

        /// Destination MP4 file.
        output: PathBuf,

        /// Frame rate as an integer or fraction.
        #[arg(long, default_value = "30", value_name = "RATE")]
        fps: String,

        /// JPEG quality 1-100.
        #[arg(long, default_value_t = 80, value_name = "QUALITY")]
        quality: u8,

        /// Optional PCM16 WAV soundtrack to mux into the MP4.
        #[arg(long, value_name = "FILE")]
        audio: Option<PathBuf>,
    },

    /// Encode a PNG sequence as motion-JPEG AVI.
    Avi {
        /// Directory containing frame-000000.png, ...
        input: PathBuf,

        /// Destination AVI file.
        output: PathBuf,

        /// Frame rate as an integer or fraction.
        #[arg(long, default_value = "30", value_name = "RATE")]
        fps: String,

        /// JPEG quality 1-100.
        #[arg(long, default_value_t = 80, value_name = "QUALITY")]
        quality: u8,

        /// Optional PCM16 WAV soundtrack to mux into the AVI.
        #[arg(long, value_name = "FILE")]
        audio: Option<PathBuf>,
    },

    /// Decode a native video/image container into a numbered PNG sequence.
    Frames {
        /// Source AVI, MP4, MPEG-TS, FLV, WebM, Matroska, IVF, H.264 Annex-B, HEVC Annex-B, ProRes MOV, DNx MOV, Ogg Theora, GIF, WebP, PNG (including 16-bit PNG normalized to RGBA8), JPEG, BMP, DDS, KTX2, TGA, ICO, CUR, XBM, XPM, PCX, PICT (.pict/.pct), Sun Raster (.ras/.sun), SGI RGB (.sgi/.rgb/.bw/.rgba), XWD (.xwd), DPX (.dpx), Cineon (.cin), EMF (.emf), WMF (.wmf), TIFF, OpenEXR, Radiance HDR, ICNS, AVIF, QOI, JPEG XL, JPEG 2000, Netpbm, PSD, or HEIC/HEIF file.
        input: PathBuf,

        /// Destination frame directory.
        output: PathBuf,

        /// Optional destination WAV for audio from containers with audio (MP4/MPEG-TS/FLV/AVI/WebM/Matroska/ProRes MOV/DNx MOV only).
        #[arg(long, value_name = "FILE")]
        audio: Option<PathBuf>,
    },

    /// Encode a PNG sequence as an animated PNG.
    Apng {
        /// Directory containing frame-000000.png, ...
        input: PathBuf,

        /// Destination APNG file.
        output: PathBuf,

        /// Frame rate as an integer or fraction, for example 30 or 30000/1001.
        #[arg(long, default_value = "30", value_name = "RATE")]
        fps: String,
    },

    /// Encode a PNG sequence as an animated GIF (loops forever unless --once).
    Gif {
        /// Directory containing frame-000000.png, ...
        input: PathBuf,

        /// Destination GIF file (must end in .gif).
        output: PathBuf,

        /// Frame rate as an integer or fraction.
        #[arg(long, default_value = "30", value_name = "RATE")]
        fps: String,

        /// Emit a single-play GIF without the infinite loop extension.
        #[arg(long)]
        once: bool,
    },

    /// Convert a PNG still to JPEG, or decode a JPEG still to PNG.
    Jpeg {
        /// Source PNG or JPEG file.
        input: PathBuf,

        /// Destination JPEG (.jpg/.jpeg) or PNG file (must pair with the source format).
        output: PathBuf,

        /// JPEG quality 1..=100 (encode only; default 85).
        #[arg(long, default_value_t = 85, value_name = "QUALITY")]
        quality: u8,
    },

    /// Encode WAV to Ogg Opus, Vorbis, or FLAC, or decode Ogg Opus/Vorbis/FLAC to WAV (optionally selecting one logical stream with --stream or --serial).
    Ogg {
        /// Source WAV or Ogg (.ogg/.opus/.oga) file.
        input: PathBuf,

        /// Destination Ogg (.ogg/.opus/.oga) or WAV file (must pair with the source format).
        output: PathBuf,

        /// Ogg audio quality 1..=100 for Opus/Vorbis encoding (default 80; ignored for lossless FLAC).
        #[arg(long, default_value_t = 80, value_name = "QUALITY")]
        quality: u8,

        /// Ogg codec for encoding: opus, vorbis, or flac.
        #[arg(
            long,
            default_value = "opus",
            value_name = "CODEC",
            value_parser = clap::builder::PossibleValuesParser::new(["opus", "vorbis", "flac"])
        )]
        codec: String,

        /// Zero-based logical stream index in BOS order (decode only; default first stream).
        #[arg(long, value_name = "INDEX")]
        stream: Option<u32>,

        /// Logical stream serial number (decode only; mutually exclusive with --stream).
        #[arg(long, value_name = "U32")]
        serial: Option<u32>,
    },

    /// Convert a still image or audio file; output extension selects the target format.
    Convert {
        /// Source media file (image: PNG/JPEG/BMP/DDS/KTX2/TGA/ICO/CUR/XBM/XPM/PCX/PICT/Sun Raster (.ras/.sun)/SGI RGB (.sgi/.rgb/.bw/.rgba)/XWD (.xwd)/DPX (.dpx)/Cineon (.cin)/EMF (.emf)/WMF (.wmf)/TIFF/OpenEXR/Radiance HDR/ICNS/AVIF/HEIC/HEIF/QOI/JPEG XL/JPEG 2000/Netpbm (PBM/PGM/PPM/PAM/PNM)/PSD/WebP/GIF first frame; audio: WAV/RF64/AIFF/AIFC/CAF/MP3/AC-3/E-AC-3/WavPack/FLAC/Ogg Opus/Vorbis/FLAC/HE-AAC ADTS/M4A/MP4/MPEG-TS/FLV/ProRes MOV/DNx MOV audio track).
        input: PathBuf,

        /// Destination media file (image: .png/.jpg/.jpeg/.webp/.bmp/.dds/.ktx2/.tga/.ico/.cur/.xbm/.xpm/.pcx/.pict/.pct/.ras/.sun/.sgi/.rgb/.xwd/.dpx/.cin/.emf/.wmf/.tif/.tiff/.exr/.hdr/.pic/.icns/.avif/.heic/.heif/.qoi/.jp2/.j2k/.j2c/.ppm/.pnm/.psd; audio: .wav/.aiff/.aif/.aifc/.caf/.mp3/.flac/.ogg/.oga/.opus/.aac/.m4a/.mp4 where .m4a/.mp4 FLAC-in-MP4 require --codec flac, ALAC-in-MP4 requires --codec alac, Opus-in-MP4 requires --codec opus, and plain .m4a stays HE-AAC v1). JPEG XL (.jxl), JPEG 2000 HTJ2K (.jph), raw AC-3 (.ac3), raw E-AC-3 (.ec3), and raw WavPack (.wv) inputs are decode-only and .jxl/.jph/.ac3/.ec3/.wv are not convert targets.
        output: PathBuf,

        /// Quality 1..=100 for JPEG (default 85), AVIF (default 80), HEIF/HEIC (default 80), Ogg (default 80), or Opus-in-MP4 (default 80) targets only.
        #[arg(long, value_name = "QUALITY")]
        quality: Option<u8>,

        /// Bitrate in kbps for MP3 (32..=320, default 192) or HE-AAC .aac/.m4a (8..=192, default 96) targets only.
        #[arg(long, value_name = "KBPS")]
        bitrate: Option<u32>,

        /// Codec for Ogg targets: opus (default), vorbis, or flac; or for MP4 audio targets: --codec flac (FLAC-in-MP4), --codec alac (ALAC-in-MP4), or --codec opus (Opus-in-MP4) with .m4a or .mp4 output (plain .m4a remains HE-AAC v1).
        #[arg(
            long,
            value_name = "CODEC",
            value_parser = clap::builder::PossibleValuesParser::new(["opus", "vorbis", "flac", "alac"])
        )]
        codec: Option<String>,

        /// PNG output bit depth: 8 (default RGBA8) or 16 (16-bit RGBA; valid only for .png targets).
        #[arg(
            long,
            value_name = "BITS",
            value_parser = clap::builder::PossibleValuesParser::new(["8", "16"])
        )]
        bit_depth: Option<String>,

        /// Cursor hotspot x,y for .cur targets only (decimal pixel coordinates inside the image; default 0,0).
        #[arg(long, value_name = "X,Y")]
        hotspot: Option<String>,
    },

    /// Encode a PNG still or sequence as WebP, or decode a WebP first frame to PNG.
    Webp {
        /// Source PNG file, PNG sequence directory, or WebP file.
        input: PathBuf,

        /// Destination WebP or PNG file (must pair with the source format).
        output: PathBuf,

        /// Animation frame rate as an integer or fraction (PNG sequence only; default 30).
        #[arg(long, default_value = "30", value_name = "RATE")]
        fps: String,

        /// Quality 1..=100 for lossy output (default 80).
        #[arg(long, default_value_t = 80, value_name = "QUALITY")]
        quality: u8,

        /// Encode lossy WebP instead of lossless.
        #[arg(long)]
        lossy: bool,

        /// Play a WebP animation once instead of looping forever.
        #[arg(long)]
        once: bool,
    },

    /// Encode PCM16 WAV to CBR/VBR MP3, or decode MP3 to PCM16 WAV.
    Mp3 {
        /// Source WAV or MP3 file.
        input: PathBuf,

        /// Destination MP3 or WAV file (must pair with the source format).
        output: PathBuf,

        /// MP3 mode: cbr or vbr (encode only; default cbr).
        #[arg(
            long,
            default_value = "cbr",
            value_name = "MODE",
            value_parser = clap::builder::PossibleValuesParser::new(["cbr", "vbr"])
        )]
        mode: String,

        /// MP3 CBR bitrate in kbps 32..=320 (encode only; default 192; incompatible with --mode vbr).
        #[arg(long, value_name = "KBPS")]
        bitrate: Option<u32>,

        /// MP3 VBR LAME quality 0..=9, 0 best / 9 smallest (encode only; default 4; incompatible with --mode cbr).
        #[arg(long, value_name = "QUALITY")]
        quality: Option<u8>,
    },

    /// Encode PCM WAV (8/16/24/32-bit, 1-8 channels, 8-192 kHz) to lossless FLAC (.flac) or FLAC-in-MP4/M4A (.m4a/.mp4), or decode FLAC/FLAC-in-MP4/M4A to WAV.
    Flac {
        /// Source WAV, FLAC, or FLAC-in-MP4/M4A (.m4a/.mp4) file.
        input: PathBuf,

        /// Destination FLAC (.flac), FLAC-in-MP4/M4A (.m4a/.mp4), or WAV file (must pair with the source format).
        output: PathBuf,
    },
    /// Encode PCM WAV (16/24-bit, mono/stereo, 8-192 kHz) to lossless ALAC-in-MP4/M4A (.m4a/.mp4), or decode ALAC-in-MP4/M4A to WAV.
    Alac {
        /// Source WAV or ALAC-in-MP4/M4A (.m4a/.mp4) file.
        input: PathBuf,

        /// Destination ALAC-in-MP4/M4A (.m4a/.mp4) or WAV file (must pair with the source format).
        output: PathBuf,
    },
}

impl CodecCommand {
    fn path(&self) -> &'static str {
        match self {
            Self::Probe { .. } => "codec.probe",
            Self::Capabilities => "codec.capabilities",
            Self::Hardware => "codec.hardware",
            Self::Vp8 { .. } => "codec.vp8",
            Self::Av1 { .. } => "codec.av1",
            Self::Hevc { .. } => "codec.hevc",
            Self::Prores { .. } => "codec.prores",
            Self::Dnx { .. } => "codec.dnx",
            Self::Theora { .. } => "codec.theora",
            Self::Heaac { .. } => "codec.heaac",
            Self::H264 { .. } => "codec.h264",
            Self::Webm { .. } => "codec.webm",
            Self::Mkv { .. } => "codec.mkv",
            Self::Mp4 { .. } => "codec.mp4",
            Self::Avi { .. } => "codec.avi",
            Self::Frames { .. } => "codec.frames",
            Self::Apng { .. } => "codec.apng",
            Self::Gif { .. } => "codec.gif",
            Self::Jpeg { .. } => "codec.jpeg",
            Self::Ogg { .. } => "codec.ogg",
            Self::Convert { .. } => "codec.convert",
            Self::Webp { .. } => "codec.webp",
            Self::Mp3 { .. } => "codec.mp3",
            Self::Flac { .. } => "codec.flac",
            Self::Alac { .. } => "codec.alac",
            Self::Mxf { .. } => "codec.mxf",
            Self::Apv { .. } => "codec.apv",
        }
    }
}

/// Global font inspection and user-font management commands.
#[derive(Debug, Subcommand)]
pub enum FontCommand {
    /// List font families from the render font source (global, no session).
    List {
        /// Case-insensitive substring filter applied to family names.
        #[arg(long, value_name = "TEXT")]
        contains: Option<String>,
    },

    /// Import a font file into the persistent user font directory (global, no session).
    Import {
        /// Source font file (.ttf, .otf, .ttc, or .otc).
        #[arg(value_name = "FILE")]
        source: PathBuf,

        /// Destination file name inside the user font directory (safe basename with a supported extension; default sanitized source basename).
        #[arg(long, value_name = "NAME")]
        name: Option<String>,

        /// Replace an existing user font file of the same destination name.
        #[arg(long)]
        replace: bool,
    },

    /// Remove a font file from the persistent user font directory (global, no session).
    Remove {
        /// Font file name inside the user font directory (with extension, or without extension when unambiguous).
        #[arg(value_name = "NAME")]
        name: String,
    },
}

impl FontCommand {
    fn path(&self) -> &'static str {
        match self {
            Self::List { .. } => "font.list",
            Self::Import { .. } => "font.import",
            Self::Remove { .. } => "font.remove",
        }
    }
}

/// Global text layout/measurement commands.
#[derive(Debug, Subcommand)]
pub enum TextCommand {
    /// Measure text layout and effective box without rasterizing or writing files.
    Measure {
        /// Text content to lay out.
        #[arg(long, value_name = "TEXT")]
        content: String,

        /// Font family, comma-separated fallback list, or weight-suffix alias.
        #[arg(long, default_value = "sans-serif", value_name = "FAMILY")]
        font_family: String,

        /// Font size in pixels (> 0).
        #[arg(long, default_value_t = 16.0, value_name = "PX", allow_hyphen_values = true)]
        font_size: f32,

        /// Numeric CSS font weight 1..=1000.
        #[arg(long, default_value_t = 400, value_name = "N")]
        font_weight: u16,

        /// Font style: normal, italic, or oblique.
        #[arg(
            long,
            default_value = "normal",
            value_name = "STYLE",
            value_parser = clap::builder::PossibleValuesParser::new(["normal", "italic", "oblique"])
        )]
        font_style: String,

        /// Line-height multiplier (> 0).
        #[arg(long, default_value_t = 1.2, value_name = "FACTOR", allow_hyphen_values = true)]
        line_height: f32,

        /// Extra glyph advance spacing in pixels.
        #[arg(long, default_value_t = 0.0, value_name = "PX", allow_hyphen_values = true)]
        letter_spacing: f32,

        /// Horizontal alignment: left, center, right, or justify.
        #[arg(
            long,
            default_value = "left",
            value_name = "ALIGN",
            value_parser = clap::builder::PossibleValuesParser::new(["left", "center", "right", "justify"])
        )]
        align: String,

        /// Optional wrap width in pixels (> 0).
        #[arg(long, value_name = "PX", allow_hyphen_values = true)]
        max_width: Option<f32>,

        /// Effective box: auto or fixed W,H (W and H > 0).
        #[arg(long, default_value = "auto", value_name = "AUTO|W,H")]
        box_size: String,

        /// Anchor coordinates as x,y.
        #[arg(long, default_value = "0,0", value_name = "X,Y", allow_hyphen_values = true)]
        anchor: String,

        /// Anchor semantics: legacy (default) or pivot.
        #[arg(
            long,
            default_value = "legacy",
            value_name = "MODE",
            value_parser = clap::builder::PossibleValuesParser::new(["legacy", "pivot"])
        )]
        anchor_mode: String,
    },
}

impl TextCommand {
    fn path(&self) -> &'static str {
        match self {
            Self::Measure { .. } => "text.measure",
        }
    }
}

/// Project commands.
#[derive(Debug, Subcommand)]
pub enum ProjectCommand {
    /// Create a new project.
    Create {
        /// Project name.
        name: String,

        /// Directory in which the project is created.
        #[arg(long, value_name = "DIR")]
        path: Option<PathBuf>,
    },

    /// Unsupported legacy command: run a JavaScript file against the project scene.
    ///
    /// Migration stub: the embedded JavaScript runtime was removed. The command
    /// and its arguments are kept so existing invocations parse and report a
    /// typed `not_implemented` error instead of a usage failure.
    RunScript {
        /// JavaScript source file (legacy positional form).
        #[arg(value_name = "SCRIPT")]
        script: Option<PathBuf>,

        /// JavaScript source file (legacy flag form).
        #[arg(long = "script", value_name = "FILE", conflicts_with = "script")]
        script_flag: Option<PathBuf>,

        /// Virtual frame index.
        #[arg(long, default_value_t = 0, value_name = "FRAME")]
        frame: u64,

        /// Project or scene file. Defaults to the open session.
        #[arg(long, value_name = "FILE")]
        project: Option<PathBuf>,
    },

    /// Add a primitive node to the project scene.
    AddNode {
        /// Node kind: rect, ellipse, or text.
        kind: String,

        /// Stable node id.
        #[arg(long, value_name = "ID")]
        id: String,

        /// Top-left position as x,y.
        #[arg(long, default_value = "0,0", value_name = "X,Y")]
        position: String,

        /// Size as width,height.
        #[arg(long, default_value = "100,100", value_name = "W,H")]
        size: String,

        /// Fill color as #rrggbb.
        #[arg(long, default_value = "#ffffff", value_name = "HEX")]
        fill: String,

        /// Text content (text nodes only).
        #[arg(long, value_name = "TEXT")]
        text: Option<String>,

        /// Project file. Defaults to the open session.
        #[arg(long, value_name = "FILE")]
        project: Option<PathBuf>,
    },
    /// Attach a native motion-graphics preset to a scene node.
    AddPreset {
        /// Preset name: fade-in, fade-out, slide-in, or pop-in.
        preset: String,

        /// Target scene node id.
        #[arg(long, value_name = "NODE")]
        node: String,

        /// Clip start in frames.
        #[arg(long, default_value_t = 0, value_name = "FRAME")]
        start: i64,

        /// Clip duration in frames.
        #[arg(long, default_value_t = 30, value_name = "FRAMES")]
        duration: i64,

        /// Slide source as x,y,z or x,y (z=0) (slide-in only).
        #[arg(long, value_name = "X,Y[,Z]")]
        from: Option<String>,

        /// Slide target as x,y,z or x,y (z=0) (slide-in only).
        #[arg(long, value_name = "X,Y[,Z]")]
        to: Option<String>,

        /// Initial scale (pop-in only).
        #[arg(long, value_name = "SCALE")]
        scale: Option<f32>,

        /// Project file. Defaults to the open session.
        #[arg(long, value_name = "FILE")]
        project: Option<PathBuf>,
    },
    /// Import an OpenTimelineIO timeline into the project.
    ImportOtio {
        /// OTIO JSON document.
        file: PathBuf,

        /// Project file. Defaults to the open session.
        #[arg(long, value_name = "FILE")]
        project: Option<PathBuf>,
    },

    /// Export the complete current frame as a standalone inert HTML document.
    ExportHtml {
        /// Destination HTML file. Must stay inside the session folder when a session is selected.
        #[arg(long, value_name = "FILE")]
        output: PathBuf,

        /// Project or scene file. Defaults to the open session.
        #[arg(long, value_name = "FILE")]
        project: Option<PathBuf>,

        /// Zero-based frame index to export (default 0).
        #[arg(long, value_name = "FRAME", default_value_t = 0)]
        frame: u64,

        /// Frame rate as an integer or fraction, for example 30 or 30000/1001.
        #[arg(long, value_name = "RATE")]
        fps: Option<String>,

        /// Rendering backend: auto, cpu, or gpu.
        #[arg(long, default_value = "auto", value_name = "BACKEND")]
        backend: String,

        /// Explicit bounded per-call fuel ceiling override for node plugin effects executed by this export (10000..=16000000000; precedence over manifest effect.fuel_limit and the 2000000000 default).
        #[arg(long, value_name = "FUEL")]
        effect_fuel_limit: Option<u64>,
    },

    /// Convert HTML nodes into addressable native scene nodes.
    MaterializeHtml {
        /// Project or scene file. Defaults to the open session.
        #[arg(long, value_name = "FILE")]
        project: Option<PathBuf>,
    },

    /// Force, clear, or list CSS interaction states for an HTML element.
    State {
        /// HTML scene node id (required unless --list is used).
        #[arg(long, value_name = "NODE")]
        node: Option<String>,

        /// DOM element id: the id attribute or the html: scene id (required unless --list is used).
        #[arg(long, value_name = "ELEMENT")]
        element: Option<String>,

        /// Interaction state: hover, focus, or active.
        #[arg(long, value_name = "STATE")]
        state: Option<String>,

        /// Clear the given state, or every forced state on the element.
        #[arg(long)]
        clear: bool,

        /// List forced states, optionally filtered by --node, --element, and --state.
        #[arg(long)]
        list: bool,

        /// Project file. Defaults to the open session.
        #[arg(long, value_name = "FILE")]
        project: Option<PathBuf>,
    },

    /// Show project and scene summary information.
    Info {
        #[command(flatten)]
        project: ProjectArg,
    },

    /// Build a read-only static context snapshot of the project for agents.
    Context {
        /// Focus context on one scene node plus its directly related references, animations, effects, and diagnostics.
        #[arg(long, value_name = "ID")]
        node: Option<String>,
        #[command(flatten)]
        project: ProjectArg,
    },

    /// Collect the project, referenced media, used user fonts, installed plugin payloads, and agent memory into a deterministic self-contained `.ncpkg` package.
    Collect {
        /// Destination `.ncpkg` ZIP archive. Must stay inside the active session folder; an existing regular file is atomically replaced.
        #[arg(long, value_name = "FILE")]
        output: PathBuf,

        /// Project file. Defaults to the open session.
        #[command(flatten)]
        project: ProjectArg,
    },

    /// Update project name, frame rate, dimensions, background, or metadata.
    Update {
        #[command(flatten)]
        edit: ProjectEditArgs,
        #[command(flatten)]
        project: ProjectArg,
    },

    /// Diagnose project issues and optionally apply safe, output-preserving repairs.
    Doctor {
        /// Apply only safe, non-destructive, output-preserving repairs atomically.
        #[arg(long)]
        apply_safe: bool,
        #[command(flatten)]
        project: ProjectArg,
    },

    /// Run deterministic read-only motion-design quality checks over a bounded frame range.
    ///
    /// Checks offscreen/clipped content, safe-area violations for text and logo-tagged nodes,
    /// unwanted overlaps, short text holds, crowd density of moving elements, abrupt motion
    /// (judder), analytic full-frame luminance flashes, and analytic text/background contrast.
    /// Emits deterministic issues with frame ranges, fix suggestions, summary counts, and limits.
    Qa {
        /// Frame range as START:END (end exclusive), for example 0:600. Defaults to the full project duration (frame 0 for a static project).
        #[arg(long, value_name = "START:END")]
        frame_range: Option<String>,
        /// Sampling step in frames (>= 1). Defaults to the smallest step that samples at most 300 frames.
        #[arg(long, value_name = "N")]
        step: Option<u64>,
        /// Minimum readable text hold in frames (>= 1, default 45). Visible intervals shorter than this are reported.
        #[arg(long, value_name = "FRAMES")]
        min_text_hold_frames: Option<u64>,
        /// Maximum number of issues returned (1..=1000, default 256). Remaining issues are counted in summary.
        #[arg(long, value_name = "N")]
        max_issues: Option<usize>,
        /// Report crowd when more than this many independently moving visible elements change between samples (>= 1, default 8).
        #[arg(long, value_name = "N")]
        crowd_threshold: Option<usize>,
        #[command(flatten)]
        project: ProjectArg,
    },

    /// Show or update persistent advisory per-project agent memory (.ninocut/agent.json).
    Memory {
        #[command(subcommand)]
        command: ProjectMemoryCommand,
    },

    /// Validate a project and emit machine-readable diagnostics.
    Validate {
        #[command(flatten)]
        project: ProjectArg,
        /// Include structure, animation, asset, and per-frame active-node statistics.
        #[arg(long)]
        stats: bool,
    },

    /// Validate and re-save a project atomically.
    Save {
        #[command(flatten)]
        project: ProjectArg,
    },

    /// Validate and apply a versioned atomic project patch.
    Patch {
        #[command(subcommand)]
        command: ProjectPatchCommand,
    },

    /// Validate, inspect, and apply slot-based project templates (.ninocut/template.json).
    Template {
        #[command(subcommand)]
        command: ProjectTemplateCommand,
    },

    /// Open an existing project.
    Open {
        /// Path to the project file.
        project: PathBuf,
    },

    /// Close the active project.
    Close,
}

impl ProjectCommand {
    fn path(&self) -> &'static str {
        match self {
            Self::Create { .. } => "project.create",
            Self::RunScript { .. } => "project.run-script",
            Self::AddNode { .. } => "project.add-node",
            Self::AddPreset { .. } => "project.add-preset",
            Self::ImportOtio { .. } => "project.import-otio",
            Self::ExportHtml { .. } => "project.export-html",
            Self::MaterializeHtml { .. } => "project.materialize-html",
            Self::State { .. } => "project.state",
            Self::Info { .. } => "project.info",
            Self::Context { .. } => "project.context",
            Self::Collect { .. } => "project.collect",
            Self::Doctor { .. } => "project.doctor",
            Self::Qa { .. } => "project.qa",
            Self::Memory { command } => command.path(),
            Self::Update { .. } => "project.update",
            Self::Validate { .. } => "project.validate",
            Self::Save { .. } => "project.save",
            Self::Patch { command } => command.path(),
            Self::Template { command } => command.path(),
            Self::Open { .. } => "project.open",
            Self::Close => "project.close",
        }
    }
}

/// Project patch subcommands.
#[derive(Debug, Subcommand)]
pub enum ProjectPatchCommand {
    /// Validate and optionally apply a ninocut.patch/v1 JSON patch atomically.
    ///
    /// Supported operations: node.update, node.create, node.delete, and node.reparent.
    /// Unknown fields, operations, or set keys fail typed with operation index and field path;
    /// conflicting edits fail invalid_state with context.kind=conflict.
    Apply {
        /// Patch JSON file inside the active session folder (max 4 MiB).
        #[arg(value_name = "FILE")]
        file: PathBuf,

        /// Validate and report planned changes without writing the project or notifying the session watcher.
        #[arg(long)]
        dry_run: bool,

        /// Expected project revision (SHA-256 hex of the current project file bytes); mismatch fails typed stale_revision without writes.
        #[arg(long, value_name = "REV")]
        expected_revision: Option<String>,

        #[command(flatten)]
        project: ProjectArg,
    },
}

impl ProjectPatchCommand {
    fn path(&self) -> &'static str {
        match self {
            Self::Apply { .. } => "project.patch.apply",
        }
    }
}

/// Project template subcommands.
#[derive(Debug, Subcommand)]
pub enum ProjectTemplateCommand {
    /// Validate .ninocut/template.json schema, bindings, types, locks, and defaults against the project (read-only).
    Validate {
        #[command(flatten)]
        project: ProjectArg,
    },

    /// Show the validated project template report plus current bound slot values (read-only).
    Show {
        #[command(flatten)]
        project: ProjectArg,
    },

    /// Validate slot values and apply bound node properties atomically.
    Apply {
        /// Slot values JSON object inside the active session folder (max 256 KiB).
        #[arg(long, value_name = "FILE")]
        values: PathBuf,

        /// Validate and report planned changes, diagnostics, and visibility without writing the project or notifying the session watcher.
        #[arg(long)]
        dry_run: bool,

        #[command(flatten)]
        project: ProjectArg,
    },

    /// Generate deterministic slot-axis variations, validate each variant in memory, and optionally write per-variant values files plus a manifest.
    Vary {
        /// Variable slot name to vary (repeatable; axis order follows flag order; choices are declared enum/one_of values in order, or [true,false] for boolean slots without enum).
        #[arg(long = "axis", value_name = "SLOT", action = clap::ArgAction::Append, required = true)]
        axis: Vec<String>,

        /// Number of variants to generate (default: all combinations, capped by --max-variants).
        #[arg(long, value_name = "N")]
        count: Option<usize>,

        /// Deterministic shuffle seed (splitmix64; default 0).
        #[arg(long, value_name = "S", default_value_t = 0)]
        seed: u64,

        /// Session-contained output directory for variant-0001.json values files and variants.json manifest (created only when not --dry-run).
        #[arg(long = "out-dir", value_name = "DIR")]
        out_dir: Option<PathBuf>,

        /// Maximum number of generated variants (1..=256; default 256).
        #[arg(long = "max-variants", value_name = "N", default_value_t = 256)]
        max_variants: usize,

        /// Validate and report variants without creating directories or writing any files, even with --out-dir.
        #[arg(long)]
        dry_run: bool,

        #[command(flatten)]
        project: ProjectArg,
    },
}

impl ProjectTemplateCommand {
    fn path(&self) -> &'static str {
        match self {
            Self::Validate { .. } => "project.template.validate",
            Self::Show { .. } => "project.template.show",
            Self::Apply { .. } => "project.template.apply",
            Self::Vary { .. } => "project.template.vary",
        }
    }
}

/// Project memory subcommands.
#[derive(Debug, Subcommand)]
pub enum ProjectMemoryCommand {
    /// Show validated per-project agent memory (read-only; never writes).
    Show {
        #[command(flatten)]
        project: ProjectArg,
    },

    /// Validate and atomically save per-project agent memory from a session-contained JSON file.
    Set {
        /// Memory JSON input file inside the active session folder (max 256 KiB).
        #[arg(long, value_name = "FILE")]
        file: PathBuf,
        #[command(flatten)]
        project: ProjectArg,
    },
}

impl ProjectMemoryCommand {
    fn path(&self) -> &'static str {
        match self {
            Self::Show { .. } => "project.memory.show",
            Self::Set { .. } => "project.memory.set",
        }
    }
}

/// Session commands.
#[derive(Debug, Subcommand)]
pub enum SessionCommand {
    /// Start a new folder-scoped session.
    Start {
        /// Existing project folder that owns this session's projects and outputs.
        #[arg(long, value_name = "DIR")]
        folder: Option<PathBuf>,

        /// Explicit session id: 1-64 characters of A-Z, a-z, 0-9, dot, underscore, hyphen.
        #[arg(long, value_name = "ID")]
        id: Option<String>,

        /// Optional human/agent-readable label for this session.
        #[arg(long, value_name = "LABEL")]
        label: Option<String>,

        /// Disable adaptive resource limits for this session.
        #[arg(long, conflicts_with = "limit_ram")]
        no_limit: bool,

        /// Fixed per-session RAM limit, for example 512MiB or 2GiB.
        #[arg(long, value_name = "SIZE", conflicts_with = "no_limit")]
        limit_ram: Option<String>,

        /// Minimum RAM allocation in auto mode (default 64MiB).
        #[arg(long, value_name = "SIZE")]
        min_ram: Option<String>,

        /// Seconds between adaptive samples in auto/fixed mode (default 180).
        #[arg(long, default_value_t = 180, value_name = "SECONDS")]
        sample_seconds: u64,
    },

    /// List live sessions.
    List,

    /// Show one session.
    Show {
        /// Session id; defaults to the global --session-id.
        #[arg(long, value_name = "ID")]
        id: Option<String>,
    },

    /// Update session metadata such as its label.
    Update {
        /// Session id; defaults to the global --session-id.
        #[arg(long, value_name = "ID")]
        id: Option<String>,

        /// New session label.
        #[arg(long, value_name = "LABEL")]
        label: String,
    },

    /// Stop one session after a final save; project files stay in the folder.
    Stop {
        /// Session id; defaults to the global --session-id.
        #[arg(long, value_name = "ID")]
        id: Option<String>,
    },
}

impl SessionCommand {
    fn path(&self) -> &'static str {
        match self {
            Self::Start { .. } => "session.start",
            Self::List => "session.list",
            Self::Show { .. } => "session.show",
            Self::Update { .. } => "session.update",
            Self::Stop { .. } => "session.stop",
        }
    }
}

/// Render commands.
#[derive(Debug, Subcommand)]
pub enum RenderCommand {
    /// Start rendering a project.
    ///
    /// Output format follows the --output extension: .mp4 (H.264 by default, or HEVC/AV1 with --video-codec; AAC-LC by default, HE-AAC v1 with --audio-codec heaac, or no audio), .webm (VP9 with optional Opus audio by default, or AV1 with --video-codec av1), .mkv (Matroska; H.264 by default or HEVC/AV1/VP9 with --video-codec; optional AAC-LC/HE-AAC v1/Opus/FLAC audio), .mov (ProRes 422 HQ with optional PCM16 audio via --audio), .ogv (silent Ogg Theora), .ivf (silent VP8 by default or AV1 with --video-codec av1), .hevc (silent HEVC Annex-B), .gif (animated silent GIF, looping forever), .webp (lossless still, one frame), .jpg/.jpeg (JPEG still, one frame), or .png (still, one frame). GIF/WebP/JPEG image assets use their first frame/still when loaded into scenes.
    /// File size expectations: final-quality native H.264 baseline is high-bitrate (1080p60 for 10 seconds can exceed 100 MB). Reduce size with --quality preview/draft, --video-quality 50..70, --encoding-preset web, and --audio-bitrate.
    /// Linear-light opacity: 0.20 linear alpha of white over black encodes to about #7c7c7c (~50% sRGB brightness), not 20%.
    Start {
        /// Project or scene file to render. Defaults to the open session.
        project: Option<PathBuf>,

        /// Output file (.mp4, .mkv, .png, .jpg, .jpeg, .gif, .webm, .webp, .mov, .ogv, .ivf, or .hevc). Format is chosen by extension.
        #[arg(long, value_name = "PATH")]
        output: Option<PathBuf>,

        /// Optional PCM16 WAV soundtrack to mux into MP4, MKV, WebM, or MOV output (OGV, IVF, and HEVC outputs are silent and reject audio).
        #[arg(long, value_name = "WAV")]
        audio: Option<PathBuf>,

        /// Render only one timeline clip by ID.
        #[arg(long, value_name = "CLIP")]
        clip: Option<String>,

        /// Apply a WASM effect plugin to every rendered frame.
        #[arg(long, value_name = "PLUGIN")]
        effect_plugin: Option<String>,

        /// Effect parameters as a JSON object of typed values (with optional keyframes), or legacy hex bytes.
        #[arg(long, default_value = "", value_name = "JSON_OR_HEX")]
        effect_params: String,

        /// Named effect parameter preset declared by the plugin; applied before --effect-params overrides.
        #[arg(long, default_value = "", value_name = "NAME")]
        effect_preset: String,

        /// Extra effect input as NAME=PATH (repeatable). Image roles decode the first frame; data roles pass raw bytes.
        #[arg(long = "effect-input", value_name = "NAME=PATH", action = clap::ArgAction::Append)]
        effect_inputs: Vec<String>,

        /// Render quality preset: final, preview, or draft.
        #[arg(long, value_name = "PRESET")]
        quality: Option<String>,

        /// Render a single frame index.
        #[arg(long, value_name = "FRAME", conflicts_with = "frames")]
        frame: Option<u64>,

        /// Frame range as START:END (end exclusive).
        #[arg(long, value_name = "START:END", conflicts_with = "frame")]
        frames: Option<String>,

        /// Output width override.
        #[arg(long, value_name = "PIXELS")]
        width: Option<u32>,

        /// Output height override.
        #[arg(long, value_name = "PIXELS")]
        height: Option<u32>,

        /// Frame rate as an integer or fraction, for example 30 or 30000/1001.
        #[arg(long, value_name = "RATE")]
        fps: Option<String>,

        /// Rendering backend: auto, cpu, or gpu.
        #[arg(long, default_value = "auto", value_name = "BACKEND")]
        backend: String,

        #[command(flatten)]
        motion_blur: MotionBlurArgs,

        /// Render the range in N parallel worker processes, merge frames in order, and encode the target format.
        #[arg(long, visible_alias = "split-jobs", value_name = "JOBS")]
        split: Option<u32>,

        /// Fail with a typed error when the render reports any warning.
        #[arg(long, visible_alias = "fail-on-warning")]
        strict_warnings: bool,

        /// Override H.264/HEVC/VP9/Theora/VP8/AV1 video quality or JPEG/WebP still quality 1..=100 (higher is better/larger); ProRes MOV uses the fixed 422hq profile.
        #[arg(long, value_name = "1..=100")]
        video_quality: Option<u8>,

        /// Video codec override: auto (default per format), vp8, av1, hevc, h264, or vp9; vp8 only for .ivf output, av1 for .ivf/.webm/.mp4/.mkv output, hevc and h264 for .mp4/.mkv output, vp9 for .webm/.mkv output.
        #[arg(
            long,
            default_value = "auto",
            value_name = "CODEC",
            value_parser = clap::builder::PossibleValuesParser::new(["auto", "vp8", "av1", "hevc", "h264", "vp9"])
        )]
        video_codec: String,

        /// Audio codec for .mp4 output (auto/aac/heaac), .mkv output (auto/aac/heaac/opus/flac), or .mov output (auto/pcm); .webm uses fixed Opus and other formats use their fixed audio codec or are silent.
        #[arg(
            long,
            default_value = "auto",
            value_name = "CODEC",
            value_parser = clap::builder::PossibleValuesParser::new(["auto", "aac", "heaac", "pcm", "opus", "flac"])
        )]
        audio_codec: String,

        /// Override AAC-LC bitrate (16..=192 kbps) or HE-AAC bitrate (8..=192 kbps), or map to the nearest Opus quality for WebM/MKV; rejected for MKV FLAC and MOV PCM.
        #[arg(long, value_name = "KBPS")]
        audio_bitrate: Option<u16>,

        /// Encoding size/fidelity preset: web, balanced, or high.
        #[arg(
            long,
            value_name = "PRESET",
            value_parser = clap::builder::PossibleValuesParser::new(["web", "balanced", "high"])
        )]
        encoding_preset: Option<String>,

        /// Deterministically normalize audio loudness before encoding (linear gain + peak ceiling; not supported for silent formats).
        #[arg(long)]
        normalize_audio: bool,

        /// Enable dynamic mastering for MP4/MKV/WebM/MOV with audio (multiband compressor + target LUFS + true-peak limiter).
        #[arg(long)]
        mastering: bool,

        /// Apply an installed audio effect plugin to rendered audio after mixing and before normalization/mastering (MP4/MKV/WebM/MOV with audio only).
        #[arg(long, value_name = "PLUGIN")]
        audio_effect_plugin: Option<String>,

        /// Audio effect parameters as a JSON object of typed values (frame 0); overrides preset values.
        #[arg(long, default_value = "", value_name = "JSON")]
        audio_effect_params: String,

        /// Named audio effect parameter preset declared by the plugin; applied before --audio-effect-params overrides.
        #[arg(long, default_value = "", value_name = "NAME")]
        audio_effect_preset: String,

        /// Explicit bounded per-call fuel ceiling override for effect plugins executed by this render (10000..=16000000000; precedence over manifest effect.fuel_limit and the 2000000000 default).
        #[arg(long, value_name = "FUEL")]
        effect_fuel_limit: Option<u64>,

        /// Target integrated loudness for --normalize-audio or --mastering (default -14 LUFS; range -70..=-5).
        #[arg(
            long,
            value_name = "LUFS",
            allow_hyphen_values = true
        )]
        target_lufs: Option<f32>,

        /// Validate and report the render plan as JSON/human output without writing media or creating output directories.
        #[arg(long)]
        dry_run: bool,
    },

    /// Stop the active render job.
    Stop,

    /// Report render job status.
    Status,
}

impl RenderCommand {
    fn path(&self) -> &'static str {
        match self {
            Self::Start { .. } => "render.start",
            Self::Stop => "render.stop",
            Self::Status => "render.status",
        }
    }
}

/// Agent workflow commands (`ninocut.workflow/v1`, see ADR 0043).
#[derive(Debug, Subcommand)]
pub enum WorkflowCommand {
    /// Validate a workflow definition strictly without executing or writing anything.
    Validate {
        /// Workflow definition JSON file.
        #[arg(value_name = "FILE")]
        file: PathBuf,
    },

    /// Run a validated workflow against the active session project, persisting atomic checkpoints.
    Run {
        /// Workflow definition JSON file inside the active session folder.
        #[arg(value_name = "FILE")]
        file: PathBuf,

        /// Explicit run id (1-64 chars: A-Z, a-z, 0-9, dot, underscore, hyphen; no `..`). Defaults to <workflow-id>-<12 hash hex>.
        #[arg(long, value_name = "ID")]
        run_id: Option<String>,

        /// Project file inside the active session folder. Defaults to the open session project.
        #[arg(long, value_name = "FILE")]
        project: Option<PathBuf>,
    },

    /// Read-only checkpoint status for one run, or a bounded sorted list of runs when RUN_ID is omitted.
    Status {
        /// Workflow run id. Omit to list runs for the project.
        #[arg(value_name = "RUN_ID")]
        run_id: Option<String>,

        /// Project file inside the active session folder. Defaults to the open session project.
        #[arg(long, value_name = "FILE")]
        project: Option<PathBuf>,
    },

    /// Resume a failed or interrupted run: skips succeeded steps, resets others, revalidates workflow hash and checkpoint.
    Resume {
        /// Workflow run id to resume.
        #[arg(value_name = "RUN_ID")]
        run_id: String,

        /// Project file inside the active session folder. Defaults to the open session project.
        #[arg(long, value_name = "FILE")]
        project: Option<PathBuf>,
    },
}

impl WorkflowCommand {
    pub fn path(&self) -> &'static str {
        match self {
            Self::Validate { .. } => "workflow.validate",
            Self::Run { .. } => "workflow.run",
            Self::Status { .. } => "workflow.status",
            Self::Resume { .. } => "workflow.resume",
        }
    }
}

/// Checkpoint commands.
#[derive(Debug, Subcommand)]
pub enum CheckpointCommand {
    /// Create a checkpoint from the current scene state.
    Create {
        /// Optional human-readable label.
        #[arg(long, value_name = "LABEL")]
        label: Option<String>,
    },

    /// List checkpoints for the active project.
    List,

    /// Restore a checkpoint.
    Restore {
        /// Checkpoint identifier.
        id: String,
    },

    /// Compare two checkpoints.
    Compare {
        /// First checkpoint identifier.
        a: String,

        /// Second checkpoint identifier.
        b: String,
    },
}

impl CheckpointCommand {
    fn path(&self) -> &'static str {
        match self {
            Self::Create { .. } => "checkpoint.create",
            Self::List => "checkpoint.list",
            Self::Restore { .. } => "checkpoint.restore",
            Self::Compare { .. } => "checkpoint.compare",
        }
    }
}

/// Plugin commands.
#[derive(Debug, Subcommand)]
pub enum PluginCommand {
    /// List installed effect plugins.
    List,

    /// Search the cached GitHub marketplace index, lazily checking freshness when due.
    Search {
        /// Case-insensitive substring matched against plugin names and repositories.
        query: String,

        /// Marketplace cache directory.
        #[arg(long, value_name = "DIR")]
        cache: Option<PathBuf>,
    },

    /// Install a local effect plugin directory containing marketplace.json and plugin.wasm, or a native .ncx package.
    Install {
        /// Local plugin directory or .ncx package file.
        path: PathBuf,

        /// Local installation version (semver); defaults to 0.0.0-local for directories. Not allowed for .ncx packages, whose manifest declares the version.
        #[arg(long, value_name = "VERSION")]
        version: Option<String>,
    },

    /// Validate and summarize a native .ncx plugin package without installing it.
    Inspect {
        /// Local .ncx package file.
        path: PathBuf,
    },

    /// Remove an installed plugin.
    Remove {
        /// Installed plugin identifier.
        plugin: String,
    },

    /// Enable an installed plugin.
    Enable {
        /// Installed plugin identifier.
        plugin: String,
    },

    /// Disable an installed plugin.
    Disable {
        /// Installed plugin identifier.
        plugin: String,
    },

    /// Explicitly refresh the GitHub-hosted main marketplace index into the local cache.
    MarketplaceRefresh {
        /// Marketplace cache directory.
        #[arg(long, value_name = "DIR")]
        cache: Option<PathBuf>,

        /// Main index repository as OWNER/REPO; defaults to theMikudev/NinoCut.
        #[arg(long, value_name = "OWNER/REPO")]
        repository: Option<String>,
    },

    /// Fetch and validate one plugin repository's marketplace.json metadata.
    MarketplaceInfo {
        /// Plugin name, OWNER/REPO, or GitHub repository URL from the cached index.
        target: String,

        /// Marketplace cache directory.
        #[arg(long, value_name = "DIR")]
        cache: Option<PathBuf>,
    },

    /// List installable v<semver> GitHub Releases for a plugin repository.
    MarketplaceVersions {
        /// Plugin name, OWNER/REPO, or GitHub repository URL from the cached index.
        target: String,

        /// Marketplace cache directory.
        #[arg(long, value_name = "DIR")]
        cache: Option<PathBuf>,
    },

    /// Download and install a plugin release from the GitHub marketplace.
    MarketplaceInstall {
        /// Plugin name, OWNER/REPO, or GitHub repository URL from the cached index.
        target: String,

        /// Release tag (vX.Y.Z) or latest.
        #[arg(long, default_value = "latest", value_name = "TAG")]
        version: String,

        /// Suite plugin id to install; required for suites and rejected for single-effect plugins.
        #[arg(long, value_name = "ID")]
        plugin: Option<String>,

        /// Marketplace cache directory.
        #[arg(long, value_name = "DIR")]
        cache: Option<PathBuf>,
    },

    /// Install or update every plugin in the official NinoCut-MainFX suite.
    #[command(visible_alias = "official-install")]
    InstallOfficial {
        /// Release tag (vX.Y.Z) or latest.
        #[arg(long, default_value = "latest", value_name = "TAG")]
        version: String,

        /// Marketplace cache directory.
        #[arg(long, value_name = "DIR")]
        cache: Option<PathBuf>,

        /// Report planned counts and size without downloading or installing.
        #[arg(long)]
        dry_run: bool,
    },

    /// Update an installed marketplace plugin using its recorded repository.
    MarketplaceUpdate {
        /// Installed plugin identifier.
        plugin: String,

        /// Release tag (vX.Y.Z) or latest.
        #[arg(long, default_value = "latest", value_name = "TAG")]
        version: String,

        /// Marketplace cache directory.
        #[arg(long, value_name = "DIR")]
        cache: Option<PathBuf>,
    },

    /// Removed: GitHub-topic marketplace publishing is not implemented.
    MarketplacePublish {
        #[arg(hide = true, value_name = "FILE")]
        manifest: Option<PathBuf>,
        #[arg(hide = true, value_name = "FILE")]
        payload: Option<PathBuf>,
        #[arg(hide = true, value_name = "FILE")]
        index: Option<PathBuf>,
        #[arg(long = "key-id", hide = true, value_name = "ID")]
        key_id: Option<String>,
        #[arg(long = "signing-key", hide = true, value_name = "HEX")]
        signing_key: Option<String>,
        #[arg(long, hide = true, value_name = "TEXT")]
        generated: Option<String>,
    },
}

/// Waveform choices for `audio synth`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum AudioWaveformArg {
    Sine,
    Square,
    Saw,
    Triangle,
    Noise,
}

/// Sound-effect preset choices for `audio synth`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum AudioPresetArg {
    Kick,
    Snare,
    #[value(name = "hi_hat", alias = "hi-hat")]
    HiHat,
    Riser,
    Impact,
}

/// Response curve choices for `audio react`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum AudioReactCurveArg {
    Linear,
    EaseIn,
    EaseOut,
    Exponential,
}

/// Audio tool commands.
#[derive(Debug, Subcommand)]
pub enum AudioCommand {
    /// Synthesize deterministic stereo PCM16 WAV from a waveform or SFX preset.
    #[command(group(
        ArgGroup::new("audio_synth_source")
            .required(true)
            .args(["waveform", "preset"])
    ))]
    Synth {
        /// Destination WAV file inside the session folder.
        #[arg(long, value_name = "FILE")]
        output: PathBuf,

        /// Waveform source: sine, square, saw, triangle, or noise.
        #[arg(long, value_name = "WAVEFORM")]
        waveform: Option<AudioWaveformArg>,

        /// Sound-effect preset: kick, snare, hi_hat, riser, or impact.
        #[arg(long, value_name = "PRESET")]
        preset: Option<AudioPresetArg>,

        /// Duration in seconds (0.01..=30).
        #[arg(long, default_value_t = 1.0, value_name = "SEC")]
        duration: f32,

        /// Base frequency in Hz (waveforms).
        #[arg(long, default_value_t = 440.0, value_name = "HZ")]
        frequency: f32,

        /// Optional end frequency in Hz for a linear sweep (waveforms).
        #[arg(long, value_name = "HZ")]
        end_frequency: Option<f32>,

        /// Output amplitude 0..=1.
        #[arg(long, default_value_t = 0.8, value_name = "0..=1")]
        amplitude: f32,

        /// ADSR attack in seconds.
        #[arg(long, default_value_t = 0.01, value_name = "SEC")]
        attack: f32,

        /// ADSR decay in seconds.
        #[arg(long, default_value_t = 0.1, value_name = "SEC")]
        decay: f32,

        /// ADSR release in seconds.
        #[arg(long, default_value_t = 0.1, value_name = "SEC")]
        release: f32,

        /// ADSR sustain level 0..=1.
        #[arg(long, default_value_t = 0.7, value_name = "0..=1")]
        sustain: f32,

        /// Deterministic PRNG seed for noise and presets.
        #[arg(long, default_value_t = 0, value_name = "U64")]
        seed: u64,

        /// Stereo pan -1..=1 (linear balance, 0 is center).
        #[arg(long, default_value_t = 0.0, value_name = "-1..=1", allow_hyphen_values = true)]
        pan: f32,

        /// Output sample rate in Hz (8000..=192000).
        #[arg(long, default_value_t = 48000, value_name = "HZ")]
        sample_rate: u32,
    },

    /// Analyze a WAV/RF64, AIFF/AIFC, CAF, MP3, AC-3, E-AC-3, WavPack, FLAC, Ogg, HE-AAC ADTS/M4A/MP4, or media-container audio stream.
    Analyze {
        /// Input audio or media file inside the session folder.
        input: PathBuf,
    },

    /// Render a ninocut.music/v1 score JSON to deterministic stereo PCM16 WAV.
    Compose {
        /// Music score JSON file inside the session folder.
        #[arg(long, value_name = "FILE")]
        score: PathBuf,

        /// Destination WAV file inside the session folder.
        #[arg(long, value_name = "FILE")]
        output: PathBuf,
    },

    /// List the built-in deterministic music instruments (global, no session).
    Instruments,

    /// Apply dynamic mastering (multiband compressor + true-peak limiter) and write PCM16 WAV.
    Master {
        /// Input audio or media file inside the session folder.
        input: PathBuf,

        /// Destination WAV file inside the session folder.
        output: PathBuf,

        /// Optional session-contained MasteringConfig JSON file.
        #[arg(long, value_name = "FILE")]
        config: Option<PathBuf>,

        /// Target integrated loudness in LUFS (-70..=-5).
        #[arg(long, value_name = "LUFS", allow_hyphen_values = true)]
        target_lufs: Option<f32>,

        /// True-peak limiter ceiling in dBFS (-20..=0).
        #[arg(long, value_name = "DB", allow_hyphen_values = true)]
        ceiling_dbfs: Option<f32>,

        /// Disable the 3-band multiband compressor.
        #[arg(long)]
        no_multiband: bool,

        /// Output gain in dB (-60..=24).
        #[arg(long, value_name = "DB", allow_hyphen_values = true)]
        output_gain_db: Option<f32>,
    },

    /// Apply an installed audio effect plugin to an audio/media file and write PCM16 WAV.
    Effect {
        /// Input audio or media file inside the session folder.
        input: PathBuf,

        /// Destination WAV file inside the session folder.
        output: PathBuf,

        /// Installed audio effect plugin id (ninocut.plugin/v3, effect.media = "audio").
        #[arg(long, value_name = "PLUGIN")]
        plugin: String,

        /// Audio effect parameters as a JSON object of typed values (frame 0); overrides preset values.
        #[arg(long, default_value = "", value_name = "JSON")]
        effect_params: String,

        /// Named audio effect parameter preset declared by the plugin; applied before --effect-params overrides.
        #[arg(long, default_value = "", value_name = "NAME")]
        effect_preset: String,

        /// Explicit bounded per-call fuel ceiling override (10000..=16000000000; precedence over manifest effect.fuel_limit and the 2000000000 default).
        #[arg(long, value_name = "FUEL")]
        effect_fuel_limit: Option<u64>,
    },

    /// Bake deterministic audio-reactive keyframes into a node animation channel (no runtime audio modifier).
    React {
        /// Target scene node id.
        node: String,

        /// Audio source: project asset id or session-contained audio/media file path.
        #[arg(long, value_name = "ASSET_ID|FILE")]
        source: String,

        /// Feature: rms, peak, low (<250 Hz), mid (250..2000 Hz), high (>=2000 Hz), band:0..7, or onset.
        #[arg(long, value_name = "FEATURE")]
        feature: String,

        /// Target property: opacity, rotation[.x|.y|.z], scale|scale-uniform[.x|.y|.z], position[.x|.y|.z], style.font_size, style.letter_spacing, corner_radius, stroke.width, or effect.<index>.<field>.
        #[arg(long, value_name = "TARGET")]
        target: String,

        /// Response value when the processed feature is 0.
        #[arg(long, value_name = "F", allow_hyphen_values = true)]
        from: f32,

        /// Response value when the processed feature is 1.
        #[arg(long, value_name = "F", allow_hyphen_values = true)]
        to: f32,

        /// One-pole smoothing coefficient 0..=1 (0 = none, 1 = hold first value).
        #[arg(long, default_value_t = 0.0, value_name = "0..=1")]
        smoothing: f32,

        /// Gate threshold 0..=1 applied before the response curve.
        #[arg(long, default_value_t = 0.0, value_name = "0..=1")]
        threshold: f32,

        /// Response curve: linear, ease-in, ease-out, or exponential.
        #[arg(long, value_enum, default_value = "linear", value_name = "CURVE")]
        curve: AudioReactCurveArg,

        /// Analyzed frame range START:END (start inclusive, end exclusive); defaults to the audio duration in frames.
        #[arg(long, value_name = "START:END")]
        frame_range: Option<String>,

        /// Keyframe spacing in frames; a closing key is always added at frame range end.
        #[arg(long, default_value_t = 1, value_name = "N")]
        key_step: u64,

        /// Frame rate override; must match the project frame rate (defaults to project fps).
        #[arg(long, value_name = "RATE")]
        fps: Option<String>,

        /// Target animation clip id (default audio-react; created with the baked range if missing).
        #[arg(long, value_name = "ID")]
        clip: Option<String>,

        /// Overwrite an existing channel on the same property path in the target clip.
        #[arg(long)]
        replace: bool,

        /// Validate and report planned keyframes without writing the project.
        #[arg(long)]
        dry_run: bool,

        #[command(flatten)]
        project: ProjectArg,
    },
}

impl AudioCommand {
    pub fn path(&self) -> &'static str {
        match self {
            Self::Synth { .. } => "audio.synth",
            Self::Analyze { .. } => "audio.analyze",
            Self::Compose { .. } => "audio.compose",
            Self::Instruments => "audio.instruments",
            Self::Master { .. } => "audio.master",
            Self::Effect { .. } => "audio.effect",
            Self::React { .. } => "audio.react",
        }
    }
}

impl PluginCommand {
    fn path(&self) -> &'static str {
        match self {
            Self::List => "plugin.list",
            Self::Search { .. } => "plugin.search",
            Self::Install { .. } => "plugin.install",
            Self::Inspect { .. } => "plugin.inspect",
            Self::Remove { .. } => "plugin.remove",
            Self::Enable { .. } => "plugin.enable",
            Self::Disable { .. } => "plugin.disable",
            Self::MarketplaceRefresh { .. } => "plugin.marketplace-refresh",
            Self::MarketplaceInfo { .. } => "plugin.marketplace-info",
            Self::MarketplaceVersions { .. } => "plugin.marketplace-versions",
            Self::MarketplaceInstall { .. } => "plugin.marketplace-install",
            Self::InstallOfficial { .. } => "plugin.install-official",
            Self::MarketplaceUpdate { .. } => "plugin.marketplace-update",
            Self::MarketplacePublish { .. } => "plugin.marketplace-publish",
        }
    }
}