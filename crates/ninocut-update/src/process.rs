//! Process boundary for waiting on the engine and relaunching it.
//!
//! Everything that touches a real process is behind [`ProcessBoundary`], so
//! update tests exercise waiting, health checks, swaps, and rollback without
//! killing or starting anything.

use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use ninocut_install::{ProcessTable, SystemProcessTable};

use crate::error::UpdateError;

/// Outcome of waiting for a process to exit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WaitOutcome {
    /// The process is gone.
    Exited,
    /// The timeout elapsed while the process was still running.
    TimedOut,
}

/// Waiting, health checking, and relaunching.
pub trait ProcessBoundary {
    /// Wait until `pid` exits or `timeout` elapses.
    fn wait_for_exit(&self, pid: u32, timeout: Duration) -> Result<WaitOutcome, UpdateError>;
    /// Run a staged engine and require a successful exit before swapping.
    fn health_check(
        &self,
        engine: &Path,
        args: &[String],
        timeout: Duration,
    ) -> Result<(), UpdateError>;
    /// Start the engine and return its process id.
    fn launch(&self, engine: &Path, args: &[String]) -> Result<u32, UpdateError>;
}

/// Real process boundary used by the updater helper.
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemProcessBoundary {
    processes: SystemProcessTable,
}

impl SystemProcessBoundary {
    /// Create the system boundary.
    #[must_use]
    pub fn new() -> Self {
        Self {
            processes: SystemProcessTable,
        }
    }

    fn is_running(&self, pid: u32) -> Result<bool, UpdateError> {
        Ok(self
            .processes
            .snapshot()?
            .iter()
            .any(|process| process.pid == pid))
    }
}

impl ProcessBoundary for SystemProcessBoundary {
    fn wait_for_exit(&self, pid: u32, timeout: Duration) -> Result<WaitOutcome, UpdateError> {
        if !self.is_running(pid)? {
            return Ok(WaitOutcome::Exited);
        }
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(150));
            if !self.is_running(pid)? {
                return Ok(WaitOutcome::Exited);
            }
        }
        Ok(WaitOutcome::TimedOut)
    }

    fn health_check(
        &self,
        engine: &Path,
        args: &[String],
        timeout: Duration,
    ) -> Result<(), UpdateError> {
        let mut child = Command::new(engine)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|error| UpdateError::HealthCheck {
                message: format!("failed to start {}: {error}", engine.display()),
            })?;
        let deadline = Instant::now() + timeout;
        loop {
            match child.try_wait() {
                Ok(Some(status)) => {
                    if status.success() {
                        return Ok(());
                    }
                    return Err(UpdateError::HealthCheck {
                        message: format!(
                            "{} exited with {}",
                            engine.display(),
                            status
                                .code()
                                .map_or_else(|| "a signal".to_owned(), |code| code.to_string())
                        ),
                    });
                }
                Ok(None) => {
                    if Instant::now() >= deadline {
                        let _ = child.kill();
                        let _ = child.wait();
                        return Err(UpdateError::HealthCheck {
                            message: format!(
                                "{} did not finish within {} ms",
                                engine.display(),
                                timeout.as_millis()
                            ),
                        });
                    }
                    std::thread::sleep(Duration::from_millis(25));
                }
                Err(error) => {
                    let _ = child.kill();
                    return Err(UpdateError::HealthCheck {
                        message: format!("failed to poll {}: {error}", engine.display()),
                    });
                }
            }
        }
    }

    fn launch(&self, engine: &Path, args: &[String]) -> Result<u32, UpdateError> {
        let child = Command::new(engine)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|error| UpdateError::EngineStart {
                message: format!("failed to start {}: {error}", engine.display()),
            })?;
        Ok(child.id())
    }
}