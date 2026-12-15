//! Process discovery and termination.
//!
//! Uninstall only stops processes whose executable lives in the installation's
//! `bin` directory and whose file name is a registered engine or updater name.
//! Process access sits behind [`ProcessTable`], so tests never touch real
//! processes.

use std::path::PathBuf;

use crate::error::InstallError;

/// A process visible on the machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessInfo {
    /// Operating-system process identifier.
    pub pid: u32,
    /// Executable file name, for example `ninocut.exe`.
    pub name: String,
    /// Full executable path when it can be determined.
    pub executable: Option<PathBuf>,
}

/// Enumerate and terminate processes.
pub trait ProcessTable {
    /// Snapshot every visible process.
    fn snapshot(&self) -> Result<Vec<ProcessInfo>, InstallError>;
    /// Terminate a process by id. Returns `false` if it no longer exists.
    fn terminate(&self, pid: u32) -> Result<bool, InstallError>;
}

/// Empty process table for dry runs and tests.
#[derive(Debug, Default, Clone, Copy)]
pub struct NoProcessTable;

impl ProcessTable for NoProcessTable {
    fn snapshot(&self) -> Result<Vec<ProcessInfo>, InstallError> {
        Ok(Vec::new())
    }

    fn terminate(&self, _pid: u32) -> Result<bool, InstallError> {
        Ok(false)
    }
}

/// System process table backed by `sysinfo`.
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemProcessTable;

impl ProcessTable for SystemProcessTable {
    fn snapshot(&self) -> Result<Vec<ProcessInfo>, InstallError> {
        use sysinfo::{ProcessesToUpdate, System};

        let mut system = System::new();
        system.refresh_processes(ProcessesToUpdate::All, true);
        Ok(system
            .processes()
            .iter()
            .map(|(pid, process)| ProcessInfo {
                pid: pid.as_u32(),
                name: process.name().to_string_lossy().into_owned(),
                executable: process.exe().map(std::path::Path::to_path_buf),
            })
            .collect())
    }

    fn terminate(&self, pid: u32) -> Result<bool, InstallError> {
        use sysinfo::{Pid, ProcessesToUpdate, System};

        let mut system = System::new();
        system.refresh_processes(ProcessesToUpdate::All, true);
        let Some(process) = system.process(Pid::from_u32(pid)) else {
            return Ok(false);
        };
        Ok(process.kill())
    }
}

#[cfg(test)]
mod tests {
    use super::{ProcessTable, SystemProcessTable};

    #[test]
    fn snapshot_includes_the_current_process() {
        let snapshot = SystemProcessTable.snapshot().unwrap();
        assert!(
            snapshot
                .iter()
                .any(|process| process.pid == std::process::id()),
            "system process table did not include the test process"
        );
    }
}