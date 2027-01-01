//! AI-agent-first editor CLI handlers.

pub mod animation;
pub mod asset;
pub mod audio;
pub mod audio_react;
pub mod collect;
pub mod common;
pub mod context;
pub mod doctor;
pub mod image;
pub mod memory;
pub mod node;
pub mod patch;
pub mod precomp;
pub mod project;
pub mod qa;
pub mod template;
pub mod timeline;

use ninocut_core::ErrorInfo;

use crate::cli::AudioCommand;
use crate::editor_cli::{
    AnimationCommand, AssetCommand, NodeCommand, PrecompCommand, TimelineCommand,
};
use crate::output::Output;

pub fn dispatch_node(
    command: NodeCommand,
    session_id: Option<&str>,
    output: Output,
) -> Result<(), ErrorInfo> {
    node::dispatch(command, session_id, output)
}

pub fn dispatch_precomp(
    command: PrecompCommand,
    session_id: Option<&str>,
    output: Output,
) -> Result<(), ErrorInfo> {
    precomp::dispatch(command, session_id, output)
}

pub fn dispatch_asset(
    command: AssetCommand,
    session_id: Option<&str>,
    output: Output,
) -> Result<(), ErrorInfo> {
    asset::dispatch(command, session_id, output)
}

pub fn dispatch_animation(
    command: AnimationCommand,
    session_id: Option<&str>,
    output: Output,
) -> Result<(), ErrorInfo> {
    animation::dispatch(command, session_id, output)
}

pub fn dispatch_timeline(
    command: TimelineCommand,
    session_id: Option<&str>,
    output: Output,
) -> Result<(), ErrorInfo> {
    timeline::dispatch(command, session_id, output)
}

pub fn dispatch_audio(
    command: AudioCommand,
    session_id: Option<&str>,
    output: Output,
) -> Result<(), ErrorInfo> {
    audio::dispatch(command, session_id, output)
}
