#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! Local idea inbox for NinoCut.
//!
//! The binary serves an embedded web UI on loopback, opens it in an Edge app
//! window, and reads/writes one Markdown file per idea in the folder that
//! contains the executable. No data leaves the machine.

mod server;
mod store;

use std::path::PathBuf;
use std::process::ExitCode;

use clap::Parser;

#[derive(Debug, Parser)]
#[command(
    name = "ideas-app",
    version,
    about = "Local idea inbox for NinoCut"
)]
struct Args {
    /// Directory containing idea Markdown files. Defaults to the EXE directory.
    #[arg(long, value_name = "DIR")]
    data_dir: Option<PathBuf>,

    /// Fixed loopback port. Defaults to an ephemeral port.
    #[arg(long, value_name = "PORT")]
    port: Option<u16>,

    /// Do not open a window; print the URL and token instead.
    #[arg(long)]
    no_open: bool,
}

fn main() -> ExitCode {
    let args = Args::parse();

    let data_dir = args.data_dir.unwrap_or_else(|| {
        std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(std::path::Path::to_path_buf))
            .unwrap_or_else(|| PathBuf::from("."))
    });

    let config = server::ServerConfig {
        data_dir,
        port: args.port,
        open_window: !args.no_open,
    };

    match server::run(config) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("ideas-app: {error}");
            ExitCode::FAILURE
        }
    }
}
