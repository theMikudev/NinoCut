//! Containment tests for update staging, swap, recovery, and cleanup paths.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use ninocut_install::{
    CurrentPointer, ENGINE_FILE, InstallLayout, InstallManifest, InstallRequest, Installer,
    MemoryPathRegistry, NoProcessTable, Version,
};
use ninocut_update::{
    EngineLaunch, ProcessBoundary, ROLLBACK_BACKUP_NAME, UpdateError, UpdateOutcome,
    UpdateRequest, Updater, WaitOutcome, stage, staged_engine_path, staging_dir,
    verify_staged,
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
    launch_pid: u32,
    healths: Mutex<Vec<PathBuf>>,
    launches: Mutex<Vec<PathBuf>>,
}

impl Default for FakeBoundary {
    fn default() -> Self {
        Self {
            wait_outcome: WaitOutcome::Exited,
            launch_pid: 4242,
            healths: Mutex::new(Vec::new()),
            launches: Mutex::new(Vec::new()),
        }
    }
}

impl ProcessBoundary for FakeBoundary {
    fn wait_for_exit(
        &self,
        _pid: u32,
        _timeout: Duration,
    ) -> Result<WaitOutcome, UpdateError> {
        Ok(self.wait_outcome)
    }

    fn health_check(
        &self,
        engine: &Path,
        _args: &[String],
        _timeout: Duration,
    ) -> Result<(), UpdateError> {
        self.healths.lock().unwrap().push(engine.to_path_buf());
        Ok(())
    }

    fn launch(
        &self,
        engine: &Path,
        _args: &[String],
    ) -> Result<u32, UpdateError> {
        self.launches.lock().unwrap().push(engine.to_path_buf());
        Ok(self.launch_pid)
    }
}

#[cfg(unix)]
fn link_dir(target: &Path, link: &Path) -> bool {
    std::os::unix::fs::symlink(target, link).is_ok()
}

#[cfg(windows)]
fn link_dir(target: &Path, link: &Path) -> bool {
    use std::process::Command;
    if let Ok(status) = Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(link)
        .arg(target)
        .status()
    {
        if status.success() && fs::symlink_metadata(link).is_ok() {
            return true;
        }
    }
    std::os::windows::fs::symlink_dir(target, link).is_ok()
}

#[cfg(unix)]
fn link_file(target: &Path, link: &Path) -> bool {
    std::os::unix::fs::symlink(target, link).is_ok()
}

#[cfg(windows)]
fn link_file(target: &Path, link: &Path) -> bool {
    if std::os::windows::fs::symlink_file(target, link).is_ok() {
        return true;
    }
    std::process::Command::new("cmd")
        .args(["/C", "mklink"])
        .arg(link)
        .arg(target)
        .status()
        .map(|status| status.success() && fs::symlink_metadata(link).is_ok())
        .unwrap_or(false)
}

fn remove_link(link: &Path) {
    #[cfg(unix)]
    {
        let _ = fs::remove_file(link);
    }
    #[cfg(windows)]
    {
        let _ = fs::remove_dir(link);
        let _ = fs::remove_file(link);
    }
}

#[test]
fn stage_refuses_linked_destination_paths_and_keeps_outside_untouched() {
    let temp = tempfile::tempdir().unwrap();
    let layout = InstallLayout::for_root(temp.path().join("NinoCut"));
    fs::create_dir_all(layout.app_dir()).unwrap();
    fs::create_dir_all(layout.cache_dir()).unwrap();
    let outside = temp.path().join("outside-staging");
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("keep.txt"), b"outside-marker").unwrap();

    let payload = make_payload(temp.path(), &version("0.2.0"), b"new-engine", "new.txt");
    let staging = staging_dir(&layout, &version("0.2.0"));
    assert!(link_dir(&outside, &staging), "failed to create directory link");
    assert!(stage(&layout, &payload, &version("0.2.0")).is_err());
    assert_eq!(fs::read(outside.join("keep.txt")).unwrap(), b"outside-marker".to_vec());
    assert!(!outside.join("fonts").exists());
    assert!(!outside.join("new.txt").exists());
    remove_link(&staging);

    let staged_engine = staged_engine_path(&layout, &version("0.2.0"));
    assert!(link_dir(&outside, &staged_engine), "failed to create directory link");
    assert!(stage(&layout, &payload, &version("0.2.0")).is_err());
    assert_eq!(fs::read(outside.join("keep.txt")).unwrap(), b"outside-marker".to_vec());
    assert!(!outside.join("fonts").exists());
    remove_link(&staged_engine);

    let staged = stage(&layout, &payload, &version("0.2.0")).unwrap();
    assert!(verify_staged(&staged).unwrap().is_empty());
    assert_eq!(fs::read(outside.join("keep.txt")).unwrap(), b"outside-marker".to_vec());
    assert!(!outside.join("fonts").exists());
}

#[test]
fn update_refuses_linked_version_destination_and_valid_update_still_succeeds() {
    let temp = tempfile::tempdir().unwrap();
    let layout = install_old(temp.path());
    let outside = temp.path().join("outside-version");
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("keep.txt"), b"outside-marker").unwrap();
    let destination = layout.version_dir(&version("0.2.0"));
    assert!(link_dir(&outside, &destination), "failed to create directory link");

    let boundary = FakeBoundary::default();
    let request = update_request(temp.path(), &version("0.2.0"));
    assert!(Updater::new(layout.clone(), &boundary)
        .apply(&request)
        .is_err());
    assert_eq!(fs::read(outside.join("keep.txt")).unwrap(), b"outside-marker".to_vec());
    assert!(!outside.join("fonts").exists());
    assert_eq!(fs::read(layout.engine_path()).unwrap(), b"old-engine".to_vec());
    assert_eq!(
        CurrentPointer::read(&layout).unwrap().unwrap().version,
        version("0.1.0")
    );
    assert!(InstallManifest::read_layout(&layout)
        .unwrap()
        .verify(&layout)
        .unwrap()
        .is_ok());
    assert!(!staging_dir(&layout, &version("0.2.0")).exists());
    assert!(!staged_engine_path(&layout, &version("0.2.0")).exists());
    assert!(boundary.launches.lock().unwrap().is_empty());
    assert_eq!(boundary.healths.lock().unwrap().len(), 1);

    remove_link(&destination);
    let report = Updater::new(layout.clone(), &boundary)
        .apply(&request)
        .unwrap();
    assert_eq!(report.outcome, UpdateOutcome::Updated);
    assert_eq!(fs::read(layout.engine_path()).unwrap(), b"new-engine".to_vec());
    assert!(layout.version_dir(&version("0.2.0")).join("fonts").join("new.txt").is_file());
    assert_eq!(fs::read(outside.join("keep.txt")).unwrap(), b"outside-marker".to_vec());
}

#[test]
fn apply_refuses_linked_engine_file_without_touching_outside() {
    let temp = tempfile::tempdir().unwrap();
    let layout = install_old(temp.path());
    let outside = temp.path().join("outside-engine");
    fs::write(&outside, b"outside-engine").unwrap();
    let engine = layout.engine_path();
    fs::remove_file(&engine).unwrap();
    if !link_file(&outside, &engine) {
        return;
    }

    let boundary = FakeBoundary::default();
    let request = update_request(temp.path(), &version("0.2.0"));
    assert!(Updater::new(layout.clone(), &boundary)
        .apply(&request)
        .is_err());
    assert_eq!(fs::read(&outside).unwrap(), b"outside-engine".to_vec());
    assert_eq!(
        CurrentPointer::read(&layout).unwrap().unwrap().version,
        version("0.1.0")
    );
    assert!(!staging_dir(&layout, &version("0.2.0")).exists());
    assert!(!staged_engine_path(&layout, &version("0.2.0")).exists());
    assert!(!layout.bin_dir().join(ROLLBACK_BACKUP_NAME).exists());
    assert!(boundary.launches.lock().unwrap().is_empty());
    remove_link(&engine);
}

#[test]
fn recover_refuses_linked_staging_and_backup_without_touching_outside() {
    let temp = tempfile::tempdir().unwrap();
    let layout = install_old(temp.path());
    let outside = temp.path().join("outside-recover");
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("keep.txt"), b"outside-marker").unwrap();
    let boundary = FakeBoundary::default();

    let staging = staging_dir(&layout, &version("0.2.0"));
    assert!(link_dir(&outside, &staging), "failed to create directory link");
    assert!(Updater::new(layout.clone(), &boundary).recover().is_err());
    assert_eq!(fs::read(outside.join("keep.txt")).unwrap(), b"outside-marker".to_vec());
    assert_eq!(fs::read(layout.engine_path()).unwrap(), b"old-engine".to_vec());
    assert!(fs::symlink_metadata(&staging).is_ok());
    remove_link(&staging);

    let backup = layout.bin_dir().join(ROLLBACK_BACKUP_NAME);
    assert!(link_dir(&outside, &backup), "failed to create directory link");
    assert!(Updater::new(layout.clone(), &boundary).recover().is_err());
    assert_eq!(fs::read(outside.join("keep.txt")).unwrap(), b"outside-marker".to_vec());
    assert_eq!(fs::read(layout.engine_path()).unwrap(), b"old-engine".to_vec());
    remove_link(&backup);

    let report = Updater::new(layout.clone(), &boundary).recover().unwrap();
    assert!(!report.restored_backup);
    assert_eq!(fs::read(layout.engine_path()).unwrap(), b"old-engine".to_vec());
    assert_eq!(fs::read(outside.join("keep.txt")).unwrap(), b"outside-marker".to_vec());
}

#[test]
fn update_refuses_linked_root_children_and_recovers_after_link_removal() {
    for index in 0..3 {
        let temp = tempfile::tempdir().unwrap();
        let layout = install_old(temp.path());
        let outside = temp.path().join(format!("outside-root-child-{index}"));
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("keep.txt"), b"outside-marker").unwrap();
        let child = match index {
            0 => layout.bin_dir(),
            1 => layout.app_dir(),
            _ => layout.cache_dir(),
        };
        fs::remove_dir_all(&child).unwrap();
        assert!(
            link_dir(&outside, &child),
            "failed to create directory link for root child {index}"
        );

        let boundary = FakeBoundary::default();
        let request = update_request(temp.path(), &version("0.2.0"));
        assert!(
            Updater::new(layout.clone(), &boundary)
                .apply(&request)
                .is_err(),
            "root child {index} link must be refused"
        );
        assert_eq!(fs::read(outside.join("keep.txt")).unwrap(), b"outside-marker".to_vec());
        assert!(!outside.join("fonts").exists());
        assert!(!outside.join(ENGINE_FILE).exists());
        assert!(!outside.join(".staging-0.2.0").exists());
        assert_eq!(
            CurrentPointer::read(&layout).unwrap().unwrap().version,
            version("0.1.0")
        );
        assert!(boundary.launches.lock().unwrap().is_empty());

        remove_link(&child);
        let report = Updater::new(layout.clone(), &boundary)
            .apply(&request)
            .unwrap();
        assert_eq!(report.outcome, UpdateOutcome::Updated);
        assert_eq!(fs::read(layout.engine_path()).unwrap(), b"new-engine".to_vec());
        assert!(layout
            .version_dir(&version("0.2.0"))
            .join("fonts")
            .join("new.txt")
            .is_file());
        assert_eq!(fs::read(outside.join("keep.txt")).unwrap(), b"outside-marker".to_vec());
        assert!(InstallManifest::read_layout(&layout)
            .unwrap()
            .verify(&layout)
            .unwrap()
            .is_ok());
    }
}

#[test]
fn update_reports_linked_old_version_and_keeps_outside_untouched() {
    let temp = tempfile::tempdir().unwrap();
    let layout = install_old(temp.path());
    let outside = temp.path().join("outside-old-version");
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("keep.txt"), b"outside-marker").unwrap();
    let old_link = layout.app_dir().join("0.0.5");
    assert!(link_dir(&outside, &old_link), "failed to create directory link");

    let boundary = FakeBoundary::default();
    let request = update_request(temp.path(), &version("0.2.0"));
    let report = Updater::new(layout.clone(), &boundary)
        .apply(&request)
        .unwrap();
    assert_eq!(report.outcome, UpdateOutcome::Updated);
    assert_eq!(report.removed_versions, vec!["0.1.0".to_owned()]);
    assert!(
        report.cleanup_errors.iter().any(|error| error.contains("linked")),
        "{:?}",
        report.cleanup_errors
    );
    assert_eq!(fs::read(outside.join("keep.txt")).unwrap(), b"outside-marker".to_vec());
    assert!(!outside.join("fonts").exists());
    assert_eq!(fs::read(layout.engine_path()).unwrap(), b"new-engine".to_vec());
    assert!(InstallManifest::read_layout(&layout)
        .unwrap()
        .verify(&layout)
        .unwrap()
        .is_ok());
    assert!(!layout.version_dir(&version("0.1.0")).exists());
    remove_link(&old_link);
}