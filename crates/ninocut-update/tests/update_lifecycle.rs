//! Update planning, staging, swap, rollback, recovery, and helper tests.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use ninocut_install::{
    CurrentPointer, ENGINE_FILE, ENGINE_RELATIVE, InstallLayout, InstallManifest, InstallRequest,
    Installer, MemoryPathRegistry, NoProcessTable, UPDATER_FILE, Version, hash_file,
};
use ninocut_update::{
    EngineLaunch, ProcessBoundary, ROLLBACK_BACKUP_NAME, UpdateOutcome, UpdateRequest, Updater,
    WaitOutcome, build_helper_command, run_helper,
};

fn version(input: &str) -> Version {
    input.parse().unwrap()
}

fn make_payload(base: &Path, version: &Version, engine: &[u8], marker: &str) -> PathBuf {
    let payload = base.join(format!("payload-{version}"));
    let app = payload.join("app").join(version.directory_name());
    fs::create_dir_all(payload.join("bin")).unwrap();
    fs::create_dir_all(app.join("fonts")).unwrap();
    fs::write(payload.join("bin").join(ENGINE_FILE), engine).unwrap();
    fs::write(app.join("fonts").join(marker), marker.as_bytes()).unwrap();
    payload
}

fn install_old(temp: &Path) -> InstallLayout {
    let layout = InstallLayout::for_root(temp.join("NinoCut"));
    let payload = make_payload(temp, &version("0.1.0"), b"old-engine", "old.txt");
    let registry = MemoryPathRegistry::new();
    Installer::new(layout.clone(), &registry, &NoProcessTable)
        .install(&InstallRequest::from_payload(version("0.1.0"), payload))
        .unwrap();
    layout
}

fn update_request(temp: &Path, target: &Version) -> UpdateRequest {
    let payload = make_payload(temp, target, b"new-engine", "new.txt");
    let mut request = UpdateRequest::new(target.clone(), payload);
    request.parent_pid = Some(999);
    request.launch = EngineLaunch::with_args(["start", "--project", "Film"]);
    request.keep_versions = 1;
    request.wait_timeout = Duration::from_secs(5);
    request.health_timeout = Duration::from_secs(5);
    request
}

struct FakeBoundary {
    wait_outcome: WaitOutcome,
    health_error: Option<String>,
    launch_error: Option<String>,
    launch_pid: u32,
    waits: Mutex<Vec<u32>>,
    healths: Mutex<Vec<(PathBuf, Vec<String>)>>,
    launches: Mutex<Vec<(PathBuf, Vec<String>)>>,
}

impl Default for FakeBoundary {
    fn default() -> Self {
        Self {
            wait_outcome: WaitOutcome::Exited,
            health_error: None,
            launch_error: None,
            launch_pid: 4242,
            waits: Mutex::new(Vec::new()),
            healths: Mutex::new(Vec::new()),
            launches: Mutex::new(Vec::new()),
        }
    }
}

impl ProcessBoundary for FakeBoundary {
    fn wait_for_exit(
        &self,
        pid: u32,
        _timeout: Duration,
    ) -> Result<WaitOutcome, ninocut_update::UpdateError> {
        self.waits.lock().unwrap().push(pid);
        Ok(self.wait_outcome)
    }

    fn health_check(
        &self,
        engine: &Path,
        args: &[String],
        _timeout: Duration,
    ) -> Result<(), ninocut_update::UpdateError> {
        self.healths
            .lock()
            .unwrap()
            .push((engine.to_path_buf(), args.to_vec()));
        match &self.health_error {
            Some(message) => Err(ninocut_update::UpdateError::HealthCheck {
                message: message.clone(),
            }),
            None => Ok(()),
        }
    }

    fn launch(
        &self,
        engine: &Path,
        args: &[String],
    ) -> Result<u32, ninocut_update::UpdateError> {
        self.launches
            .lock()
            .unwrap()
            .push((engine.to_path_buf(), args.to_vec()));
        match &self.launch_error {
            Some(message) => Err(ninocut_update::UpdateError::EngineStart {
                message: message.clone(),
            }),
            None => Ok(self.launch_pid),
        }
    }
}

#[test]
fn successful_update_swaps_pointer_engine_and_manifest() {
    let temp = tempfile::tempdir().unwrap();
    let layout = install_old(temp.path());
    let boundary = FakeBoundary::default();
    let request = update_request(temp.path(), &version("0.2.0"));

    let report = Updater::new(layout.clone(), &boundary)
        .apply(&request)
        .unwrap();

    assert_eq!(report.outcome, UpdateOutcome::Updated);
    assert!(report.outcome.is_success());
    assert_eq!(report.from, Some(version("0.1.0")));
    assert_eq!(report.to, version("0.2.0"));
    assert_eq!(report.engine_pid, Some(4242));
    assert!(report.manifest_updated);
    assert_eq!(report.removed_versions, vec!["0.1.0".to_owned()]);

    assert_eq!(*boundary.waits.lock().unwrap(), vec![999]);
    let healths = boundary.healths.lock().unwrap();
    assert_eq!(healths.len(), 1);
    assert_eq!(healths[0].1, vec!["version".to_owned(), "--json".to_owned()]);
    assert!(healths[0].0.starts_with(layout.cache_dir()));
    let launches = boundary.launches.lock().unwrap();
    assert_eq!(launches.len(), 1);
    assert_eq!(launches[0].0, layout.engine_path());
    assert_eq!(
        launches[0].1,
        vec!["start".to_owned(), "--project".to_owned(), "Film".to_owned()]
    );

    assert_eq!(fs::read(layout.engine_path()).unwrap(), b"new-engine".to_vec());
    let pointer = CurrentPointer::read(&layout).unwrap().unwrap();
    assert_eq!(pointer.version, version("0.2.0"));
    assert_eq!(pointer.previous, Some(version("0.1.0")));
    assert!(layout.version_dir(&version("0.2.0")).exists());
    assert!(!layout.version_dir(&version("0.1.0")).exists());

    let manifest = InstallManifest::read_layout(&layout).unwrap();
    assert_eq!(manifest.version, version("0.2.0"));
    assert!(
        manifest
            .files
            .iter()
            .any(|file| file.path == "app/0.2.0/fonts/new.txt")
    );
    assert!(manifest.verify(&layout).unwrap().is_ok());
    assert_eq!(
        manifest
            .files
            .iter()
            .find(|file| file.path == ENGINE_RELATIVE)
            .unwrap()
            .hash,
        hash_file(&layout.engine_path()).unwrap()
    );
    assert!(!layout.bin_dir().join(ROLLBACK_BACKUP_NAME).exists());
    assert!(!layout.app_dir().join(".staging-0.2.0").exists());
}

#[test]
fn launch_failure_rolls_back_to_the_previous_version() {
    let temp = tempfile::tempdir().unwrap();
    let layout = install_old(temp.path());
    let boundary = FakeBoundary {
        launch_error: Some("engine refused to start".to_owned()),
        ..FakeBoundary::default()
    };
    let request = update_request(temp.path(), &version("0.2.0"));

    let report = Updater::new(layout.clone(), &boundary)
        .apply(&request)
        .unwrap();

    match &report.outcome {
        UpdateOutcome::RolledBack { reason } => {
            assert!(reason.contains("refused to start"), "{reason}");
        }
        other => panic!("expected rollback, got {other:?}"),
    }
    assert!(!report.outcome.is_success());
    assert_eq!(report.engine_pid, None);
    assert_eq!(fs::read(layout.engine_path()).unwrap(), b"old-engine".to_vec());
    let pointer = CurrentPointer::read(&layout).unwrap().unwrap();
    assert_eq!(pointer.version, version("0.1.0"));
    assert_eq!(pointer.previous, None);
    assert!(!layout.version_dir(&version("0.2.0")).exists());
    assert!(!layout.bin_dir().join(ROLLBACK_BACKUP_NAME).exists());
    assert!(!layout.app_dir().join(".staging-0.2.0").exists());
    let manifest = InstallManifest::read_layout(&layout).unwrap();
    assert_eq!(manifest.version, version("0.1.0"));
    assert!(manifest.verify(&layout).unwrap().is_ok());
}

#[test]
fn health_check_failure_changes_nothing() {
    let temp = tempfile::tempdir().unwrap();
    let layout = install_old(temp.path());
    let boundary = FakeBoundary {
        health_error: Some("staged engine crashed".to_owned()),
        ..FakeBoundary::default()
    };
    let request = update_request(temp.path(), &version("0.2.0"));

    let error = Updater::new(layout.clone(), &boundary)
        .apply(&request)
        .unwrap_err();
    assert!(error.to_string().contains("health check"));

    assert!(boundary.launches.lock().unwrap().is_empty());
    assert_eq!(fs::read(layout.engine_path()).unwrap(), b"old-engine".to_vec());
    assert_eq!(
        CurrentPointer::read(&layout).unwrap().unwrap().version,
        version("0.1.0")
    );
    assert!(!layout.version_dir(&version("0.2.0")).exists());
    assert!(!layout.app_dir().join(".staging-0.2.0").exists());
    assert!(InstallManifest::read_layout(&layout)
        .unwrap()
        .verify(&layout)
        .unwrap()
        .is_ok());
}

#[test]
fn parent_wait_timeout_aborts_before_the_health_check() {
    let temp = tempfile::tempdir().unwrap();
    let layout = install_old(temp.path());
    let boundary = FakeBoundary {
        wait_outcome: WaitOutcome::TimedOut,
        ..FakeBoundary::default()
    };
    let mut request = update_request(temp.path(), &version("0.2.0"));
    request.parent_pid = Some(77);

    let error = Updater::new(layout.clone(), &boundary)
        .apply(&request)
        .unwrap_err();
    assert!(matches!(
        error,
        ninocut_update::UpdateError::ParentStillRunning { pid: 77 }
    ));
    assert_eq!(*boundary.waits.lock().unwrap(), vec![77]);
    assert!(boundary.healths.lock().unwrap().is_empty());
    assert_eq!(fs::read(layout.engine_path()).unwrap(), b"old-engine".to_vec());
    assert!(!layout.app_dir().join(".staging-0.2.0").exists());
    assert!(InstallManifest::read_layout(&layout)
        .unwrap()
        .verify(&layout)
        .unwrap()
        .is_ok());
}

#[test]
fn up_to_date_request_is_a_noop() {
    let temp = tempfile::tempdir().unwrap();
    let layout = install_old(temp.path());
    let before = fs::read(layout.manifest_path()).unwrap();
    let boundary = FakeBoundary::default();
    let request = UpdateRequest::new(version("0.1.0"), temp.path());

    let report = Updater::new(layout.clone(), &boundary)
        .apply(&request)
        .unwrap();
    assert_eq!(report.outcome, UpdateOutcome::UpToDate);
    assert!(boundary.waits.lock().unwrap().is_empty());
    assert!(boundary.healths.lock().unwrap().is_empty());
    assert!(boundary.launches.lock().unwrap().is_empty());
    assert_eq!(fs::read(layout.manifest_path()).unwrap(), before);
}

#[test]
fn cleanup_keeps_the_requested_number_of_versions() {
    let temp = tempfile::tempdir().unwrap();
    let layout = install_old(temp.path());

    let boundary = FakeBoundary::default();
    let mut first = update_request(temp.path(), &version("0.2.0"));
    first.keep_versions = 2;
    Updater::new(layout.clone(), &boundary)
        .apply(&first)
        .unwrap();
    assert!(layout.version_dir(&version("0.1.0")).exists());

    let payload = make_payload(temp.path(), &version("0.3.0"), b"newest-engine", "newest.txt");
    let mut request = UpdateRequest::new(version("0.3.0"), payload);
    request.keep_versions = 2;
    let report = Updater::new(layout.clone(), &boundary)
        .apply(&request)
        .unwrap();

    assert_eq!(report.outcome, UpdateOutcome::Updated);
    assert_eq!(report.removed_versions, vec!["0.1.0".to_owned()]);
    assert!(layout.version_dir(&version("0.2.0")).exists());
    assert!(layout.version_dir(&version("0.3.0")).exists());
    assert!(!layout.version_dir(&version("0.1.0")).exists());
    assert!(InstallManifest::read_layout(&layout)
        .unwrap()
        .verify(&layout)
        .unwrap()
        .is_ok());
}

#[test]
fn recovery_restores_a_half_swapped_engine() {
    let temp = tempfile::tempdir().unwrap();
    let layout = install_old(temp.path());
    let backup = layout.bin_dir().join(ROLLBACK_BACKUP_NAME);
    fs::copy(layout.engine_path(), &backup).unwrap();
    fs::write(layout.engine_path(), b"half-swapped").unwrap();
    fs::create_dir_all(layout.app_dir().join(".staging-0.2.0")).unwrap();
    fs::create_dir_all(layout.cache_dir()).unwrap();
    fs::write(layout.cache_dir().join(".engine-0.2.0.staged"), b"x").unwrap();

    let boundary = FakeBoundary::default();
    let report = Updater::new(layout.clone(), &boundary).recover().unwrap();

    assert!(report.restored_backup);
    assert_eq!(fs::read(layout.engine_path()).unwrap(), b"old-engine".to_vec());
    assert!(!backup.exists());
    assert!(!layout.app_dir().join(".staging-0.2.0").exists());
    assert!(!layout.cache_dir().join(".engine-0.2.0.staged").exists());
    assert_eq!(
        CurrentPointer::read(&layout).unwrap().unwrap().version,
        version("0.1.0")
    );
    assert!(InstallManifest::read_layout(&layout)
        .unwrap()
        .verify(&layout)
        .unwrap()
        .is_ok());
}

#[test]
fn recovery_removes_a_stale_backup_after_a_completed_update() {
    let temp = tempfile::tempdir().unwrap();
    let layout = install_old(temp.path());
    let boundary = FakeBoundary::default();
    Updater::new(layout.clone(), &boundary)
        .apply(&update_request(temp.path(), &version("0.2.0")))
        .unwrap();

    let stale = layout.bin_dir().join(ROLLBACK_BACKUP_NAME);
    fs::write(&stale, b"old-engine").unwrap();
    let report = Updater::new(layout.clone(), &boundary).recover().unwrap();

    assert!(!report.restored_backup);
    assert!(!stale.exists());
    assert_eq!(fs::read(layout.engine_path()).unwrap(), b"new-engine".to_vec());
    assert_eq!(
        CurrentPointer::read(&layout).unwrap().unwrap().version,
        version("0.2.0")
    );
}

#[test]
fn helper_command_applies_a_staged_update() {
    let temp = tempfile::tempdir().unwrap();
    let layout = install_old(temp.path());
    let boundary = FakeBoundary::default();
    let request = update_request(temp.path(), &version("0.2.0"));
    let command = build_helper_command(&layout, &request, 1234);
    assert_eq!(
        command.program.file_name().unwrap().to_string_lossy(),
        UPDATER_FILE
    );

    let report = run_helper(&command.args, &boundary).unwrap();
    assert_eq!(report.outcome, UpdateOutcome::Updated);
    assert_eq!(report.engine_pid, Some(4242));
    assert_eq!(*boundary.waits.lock().unwrap(), vec![1234]);
    assert_eq!(
        CurrentPointer::read(&layout).unwrap().unwrap().version,
        version("0.2.0")
    );
}

#[test]
fn update_refuses_a_missing_installation() {
    let temp = tempfile::tempdir().unwrap();
    let layout = InstallLayout::for_root(temp.path().join("NinoCut"));
    let boundary = FakeBoundary::default();
    let request = UpdateRequest::new(
        version("0.2.0"),
        make_payload(temp.path(), &version("0.2.0"), b"engine", "new.txt"),
    );
    let error = Updater::new(layout, &boundary).apply(&request).unwrap_err();
    assert!(matches!(
        error,
        ninocut_update::UpdateError::NotFound { .. }
    ));
}