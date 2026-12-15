//! Staged updates, rollback, and the updater helper for NinoCut.
//!
//! Updates never replace a running executable. The engine starts a separate
//! `ninocut-updater.exe`, which waits for the engine to exit, stages and
//! verifies the new version, swaps it in, writes `current.json` atomically,
//! relaunches the engine, and restores the previous version if the new engine
//! cannot start.

pub mod apply;
pub mod error;
pub mod helper;
pub mod plan;
pub mod process;
pub mod staging;

pub use apply::{
    EngineLaunch, HEALTH_CHECK_ARGS, ROLLBACK_BACKUP_NAME, RecoveryReport, UpdateOutcome,
    UpdateReport, UpdateRequest, Updater, active_engine_hash, engine_relative, verify_active,
};
pub use error::UpdateError;
pub use helper::{
    DEFAULT_HEALTH_TIMEOUT, DEFAULT_KEEP_VERSIONS, DEFAULT_WAIT_TIMEOUT, HelperCommand,
    UPDATER_BINARY, UpdaterInvocation, build_helper_command, is_helper_path, parse_invocation,
    run_helper,
};
pub use plan::{
    UpdateAction, UpdatePlan, installed_version, plan_from_layout, plan_update,
};
pub use process::{ProcessBoundary, SystemProcessBoundary, WaitOutcome};
pub use staging::{
    STAGED_ENGINE_PREFIX, STAGED_ENGINE_SUFFIX, STAGING_PREFIX, StagedUpdate, cleanup_staging,
    stage, staged_engine_path, staging_dir, verify_staged,
};