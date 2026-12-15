//! Lifecycle tests in temporary directories. Registry and process access are
//! fakes, so nothing touches the real machine.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use ninocut_install::{
    ENGINE_FILE, InstallLayout, InstallManifest, InstallRequest, Installer, MemoryPathRegistry,
    PATH_SEPARATOR, PathRegistry, ProcessInfo, ProcessTable, UPDATER_FILE, UninstallOptions,
    Version, paths_equal,
};

fn version() -> Version {
    "0.1.0".parse().unwrap()
}

fn payload(base: &Path) -> PathBuf {
    let payload = base.join("payload");
    let app = payload.join("app").join("0.1.0");
    fs::create_dir_all(payload.join("bin")).unwrap();
    fs::create_dir_all(app.join("fonts")).unwrap();
    fs::create_dir_all(app.join("skills")).unwrap();
    fs::write(payload.join("bin").join(ENGINE_FILE), b"engine").unwrap();
    fs::write(payload.join("bin").join(UPDATER_FILE), b"updater").unwrap();
    fs::write(app.join("fonts").join("Inter.ttf"), b"font").unwrap();
    fs::write(app.join("skills").join("render.md"), b"skill").unwrap();
    payload
}

fn install<'a>(
    root: &Path,
    registry: &'a MemoryPathRegistry,
) -> (InstallLayout, Installer<'a>) {
    let layout = InstallLayout::for_root(root);
    let installer = Installer::new(layout.clone(), registry, &NoProcesses);
    let base = root.parent().expect("temporary root has a parent");
    installer
        .install(&InstallRequest::from_payload(version(), payload(base)))
        .unwrap();
    (layout, installer)
}

#[derive(Default)]
struct FakeProcesses {
    snapshot: Vec<ProcessInfo>,
    terminated: Mutex<Vec<u32>>,
}

impl ProcessTable for FakeProcesses {
    fn snapshot(&self) -> Result<Vec<ProcessInfo>, ninocut_install::InstallError> {
        Ok(self.snapshot.clone())
    }

    fn terminate(&self, pid: u32) -> Result<bool, ninocut_install::InstallError> {
        self.terminated.lock().unwrap().push(pid);
        Ok(true)
    }
}

struct NoProcesses;

impl ProcessTable for NoProcesses {
    fn snapshot(&self) -> Result<Vec<ProcessInfo>, ninocut_install::InstallError> {
        Ok(Vec::new())
    }

    fn terminate(&self, _pid: u32) -> Result<bool, ninocut_install::InstallError> {
        Ok(false)
    }
}

#[test]
fn uninstall_removes_managed_files_and_registry_entry_but_nothing_else() {
    let temp = tempfile::tempdir().unwrap();
    let initial_path = format!("Windows{PATH_SEPARATOR}Tools");
    let registry = MemoryPathRegistry::with_path(initial_path.clone());
    let root = temp.path().join("NinoCut");
    let (layout, _installer) = install(&root, &registry);

    assert_eq!(
        registry.value().unwrap().unwrap(),
        format!("{initial_path}{PATH_SEPARATOR}{}", layout.path_entry())
    );

    // A file the installer did not create must survive and show up as residue.
    fs::write(root.join("notes.txt"), b"user").unwrap();

    let engine = layout.engine_path();
    let processes = FakeProcesses {
        snapshot: vec![
            ProcessInfo {
                pid: 41,
                name: ENGINE_FILE.to_owned(),
                executable: Some(engine.clone()),
            },
            ProcessInfo {
                pid: 42,
                name: ENGINE_FILE.to_owned(),
                executable: Some(PathBuf::from("Elsewhere").join(ENGINE_FILE)),
            },
            ProcessInfo {
                pid: 43,
                name: UPDATER_FILE.to_owned(),
                executable: Some(layout.updater_path()),
            },
            ProcessInfo {
                pid: 44,
                name: "unrelated".to_owned(),
                executable: Some(engine.clone()),
            },
        ],
        terminated: Mutex::new(Vec::new()),
    };
    let uninstaller = Installer::new(layout.clone(), &registry, &processes);
    let report = uninstaller
        .uninstall(&UninstallOptions { keep_user_data: false })
        .unwrap();

    assert_eq!(report.version, version());
    assert_eq!(
        report
            .stopped_processes
            .iter()
            .map(|process| process.pid)
            .collect::<Vec<_>>(),
        vec![41, 43]
    );
    assert_eq!(*processes.terminated.lock().unwrap(), vec![41, 43]);
    assert!(report.path_entry_present);
    assert!(report.path_entry_removed);
    assert_eq!(registry.value().unwrap().unwrap(), initial_path);
    assert!(!layout.engine_path().exists());
    assert!(!layout.current_pointer_path().exists());
    assert!(!layout.manifest_path().exists());
    assert!(!layout.app_dir().exists());
    assert!(layout.root().exists(), "unknown user file keeps the root");
    assert_eq!(report.residue.remaining_files, vec!["notes.txt".to_owned()]);
    assert!(!report.residue.is_clean());
}

#[test]
fn clean_uninstall_removes_the_root_and_reports_no_residue() {
    let temp = tempfile::tempdir().unwrap();
    let registry = MemoryPathRegistry::new();
    let root = temp.path().join("NinoCut");
    let (_layout, installer) = install(&root, &registry);

    let report = installer
        .uninstall(&UninstallOptions { keep_user_data: false })
        .unwrap();

    assert!(report.root_removed);
    assert!(report.residue.is_clean(), "{:?}", report.residue);
    assert!(report.failures.is_empty());
    assert!(!root.exists());
}

#[test]
fn keep_user_data_preserves_config_and_reports_it() {
    let temp = tempfile::tempdir().unwrap();
    let registry = MemoryPathRegistry::new();
    let root = temp.path().join("NinoCut");
    let (layout, installer) = install(&root, &registry);
    fs::write(layout.config_dir().join("settings.json"), b"{}").unwrap();
    fs::create_dir_all(layout.config_dir().join("presets")).unwrap();
    fs::write(layout.config_dir().join("presets").join("a.json"), b"{}").unwrap();

    let report = installer
        .uninstall(&UninstallOptions { keep_user_data: true })
        .unwrap();

    assert!(report.kept_user_data);
    assert!(layout.config_dir().join("settings.json").exists());
    assert!(
        layout
            .config_dir()
            .join("presets")
            .join("a.json")
            .exists()
    );
    assert!(!layout.engine_path().exists());
    assert!(!layout.current_pointer_path().exists());
    assert!(!layout.manifest_path().exists());
    assert!(!layout.cache_dir().exists());
    assert!(report.residue.remaining_files.is_empty());
    assert!(report.residue.preserved_files.contains(&"config/settings.json".to_owned()));
    assert!(report.residue.is_clean());
}

#[test]
fn uninstall_refuses_a_manifest_with_path_traversal() {
    let temp = tempfile::tempdir().unwrap();
    let registry = MemoryPathRegistry::new();
    let root = temp.path().join("NinoCut");
    let (layout, installer) = install(&root, &registry);
    let outside = temp.path().join("outside.txt");
    fs::write(&outside, b"do not delete").unwrap();

    let mut manifest = InstallManifest::read_layout(&layout).unwrap();
    manifest.files[0].path = "../outside.txt".to_owned();
    let text = serde_json::to_string_pretty(&manifest).unwrap();
    fs::write(layout.manifest_path(), text).unwrap();

    let error = installer
        .uninstall(&UninstallOptions { keep_user_data: false })
        .unwrap_err();
    assert!(error.to_string().contains("escapes") || error.to_string().contains("invalid"));
    assert_eq!(fs::read(&outside).unwrap(), b"do not delete".to_vec());
    assert!(layout.engine_path().exists());
    assert!(layout.manifest_path().exists());
    assert_eq!(
        registry.value().unwrap().unwrap(),
        layout.path_entry(),
        "PATH must not be touched when the manifest is rejected"
    );
}

#[test]
fn uninstall_refuses_a_manifest_for_another_root() {
    let temp = tempfile::tempdir().unwrap();
    let registry = MemoryPathRegistry::new();
    let root = temp.path().join("NinoCut");
    let (layout, installer) = install(&root, &registry);

    let mut manifest = InstallManifest::read_layout(&layout).unwrap();
    manifest.install_root = temp.path().join("SomewhereElse").to_string_lossy().into_owned();
    let text = serde_json::to_string_pretty(&manifest).unwrap();
    fs::write(layout.manifest_path(), text).unwrap();

    assert!(
        installer
            .uninstall(&UninstallOptions::default())
            .is_err()
    );
    assert!(layout.engine_path().exists());
}

#[test]
fn path_registration_is_exact_and_idempotent() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("NinoCut");
    let registry = MemoryPathRegistry::new();
    let (layout, installer) = install(&root, &registry);

    let entry = layout.path_entry();
    let similar = format!("{entry}2");
    let other = "C:\\Windows";
    registry
        .write_path(&format!("{entry}{PATH_SEPARATOR}{similar}{PATH_SEPARATOR}{other}"))
        .unwrap();

    let report = installer
        .uninstall(&UninstallOptions::default())
        .unwrap();
    assert!(report.path_entry_removed);
    assert_eq!(
        registry.value().unwrap().unwrap(),
        format!("{similar}{PATH_SEPARATOR}{other}")
    );
}

struct FailingProcesses;

impl ProcessTable for FailingProcesses {
    fn snapshot(&self) -> Result<Vec<ProcessInfo>, ninocut_install::InstallError> {
        Err(ninocut_install::InstallError::Process {
            message: "process enumeration unavailable".to_owned(),
        })
    }

    fn terminate(&self, _pid: u32) -> Result<bool, ninocut_install::InstallError> {
        Ok(false)
    }
}

#[test]
fn process_enumeration_failure_does_not_block_uninstall() {
    let temp = tempfile::tempdir().unwrap();
    let registry = MemoryPathRegistry::new();
    let root = temp.path().join("NinoCut");
    let layout = InstallLayout::for_root(&root);
    let base = root.parent().unwrap();
    Installer::new(layout.clone(), &registry, &NoProcesses)
        .install(&InstallRequest::from_payload(version(), payload(base)))
        .unwrap();

    let report = Installer::new(layout.clone(), &registry, &FailingProcesses)
        .uninstall(&UninstallOptions::default())
        .unwrap();
    assert_eq!(report.stop_errors.len(), 1);
    assert!(report.stop_errors[0].contains("enumerate"));
    assert!(report.root_removed);
    assert!(!root.exists());
}

#[test]
fn detects_an_existing_installation() {
    let temp = tempfile::tempdir().unwrap();
    let registry = MemoryPathRegistry::new();
    let root = temp.path().join("NinoCut");
    let (layout, installer) = install(&root, &registry);

    let detected = installer.detect().unwrap().unwrap();
    assert_eq!(detected.version, version());
    assert!(paths_equal(detected.install_root.as_ref(), layout.root()));
    assert!(detected.verify(&layout).unwrap().is_ok());
}