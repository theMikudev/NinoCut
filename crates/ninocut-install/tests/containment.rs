//! Containment tests for symlinked, junctioned, and reparse-point paths.

use std::fs;
use std::path::{Path, PathBuf};

use ninocut_install::{
    ENGINE_FILE, InstallLayout, InstallManifest, InstallRequest, Installer, MemoryPathRegistry,
    NoProcessTable, UninstallOptions, Version,
};

fn version() -> Version {
    "0.1.0".parse().unwrap()
}

fn payload(base: &Path) -> PathBuf {
    let payload = base.join("payload");
    let app = payload.join("app").join("0.1.0");
    fs::create_dir_all(payload.join("bin")).unwrap();
    fs::create_dir_all(app.join("fonts")).unwrap();
    fs::write(payload.join("bin").join(ENGINE_FILE), b"engine").unwrap();
    fs::write(app.join("fonts").join("Inter.ttf"), b"font").unwrap();
    payload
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

fn install(layout: &InstallLayout, base: &Path) -> Result<(), ninocut_install::InstallError> {
    let registry = MemoryPathRegistry::new();
    let request = InstallRequest::from_payload(version(), payload(base));
    Installer::new(layout.clone(), &registry, &NoProcessTable)
        .install(&request)
        .map(|_| ())
}

#[test]
fn install_refuses_nested_destination_link_and_keeps_outside_untouched() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("NinoCut");
    let layout = InstallLayout::for_root(&root);
    install(&layout, temp.path()).unwrap();

    let outside = temp.path().join("outside-fonts");
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("keep.txt"), b"outside-marker").unwrap();
    let fonts = layout.version_dir(&version()).join("fonts");
    fs::remove_dir_all(&fonts).unwrap();
    assert!(link_dir(&outside, &fonts), "failed to create directory link");

    assert!(install(&layout, temp.path()).is_err());
    assert_eq!(fs::read(outside.join("keep.txt")).unwrap(), b"outside-marker".to_vec());
    assert!(!outside.join("Inter.ttf").exists());

    // Removing the link makes the regular destination path usable again.
    remove_link(&fonts);
    install(&layout, temp.path()).unwrap();
    assert_eq!(
        fs::read(fonts.join("Inter.ttf")).unwrap(),
        b"font".to_vec()
    );

    let registry = MemoryPathRegistry::new();
    let report = Installer::new(layout.clone(), &registry, &NoProcessTable)
        .uninstall(&UninstallOptions::default())
        .unwrap();
    assert!(report.root_removed);
    assert_eq!(fs::read(outside.join("keep.txt")).unwrap(), b"outside-marker".to_vec());
}

#[test]
fn manifest_scan_skips_linked_entries_without_recording_targets() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("NinoCut");
    let layout = InstallLayout::for_root(&root);
    fs::create_dir_all(layout.bin_dir()).unwrap();
    fs::create_dir_all(layout.app_dir()).unwrap();
    fs::write(layout.engine_path(), b"engine").unwrap();

    let outside = temp.path().join("outside");
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("secret.txt"), b"secret").unwrap();
    assert!(link_dir(&outside, &layout.app_dir().join("linked-outside")));
    assert!(link_dir(&outside, &layout.bin_dir().join("linked-bin")));
    let linked_file = layout.app_dir().join("linked-file.txt");
    let file_link_created = link_file(&outside.join("secret.txt"), &linked_file);

    let manifest = InstallManifest::scan(&layout, &version()).unwrap();
    assert!(
        manifest
            .files
            .iter()
            .all(|file| !file.path.contains("linked-")),
        "linked targets must not be recorded"
    );
    assert!(
        manifest
            .directories
            .iter()
            .all(|dir| !dir.contains("linked-")),
        "linked directories must not be recorded"
    );
    assert!(manifest
        .files
        .iter()
        .any(|file| file.path == ninocut_install::ENGINE_RELATIVE));

    if file_link_created {
        assert!(
            manifest
                .files
                .iter()
                .all(|file| file.path != "app/linked-file.txt")
        );
        remove_link(&linked_file);
    }
    remove_link(&layout.app_dir().join("linked-outside"));
    remove_link(&layout.bin_dir().join("linked-bin"));
}

#[test]
fn manifest_scan_refuses_linked_root_child_without_recording_targets() {
    let temp = tempfile::tempdir().unwrap();
    let layout = InstallLayout::for_root(temp.path().join("NinoCut"));
    fs::create_dir_all(layout.bin_dir()).unwrap();
    fs::create_dir_all(layout.app_dir()).unwrap();
    fs::write(layout.engine_path(), b"engine").unwrap();

    let outside = temp.path().join("outside-config");
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("secret.txt"), b"secret").unwrap();
    assert!(
        link_dir(&outside, &layout.config_dir()),
        "failed to create directory link"
    );

    let error = InstallManifest::scan(&layout, &version()).unwrap_err();
    assert!(error.to_string().contains("symlink"), "{error}");
    assert_eq!(fs::read(outside.join("secret.txt")).unwrap(), b"secret".to_vec());
    assert!(!outside.join("engine").exists());

    remove_link(&layout.config_dir());
    let manifest = InstallManifest::scan(&layout, &version()).unwrap();
    assert!(!manifest.directories.iter().any(|dir| dir == "config"));
    assert!(manifest
        .files
        .iter()
        .any(|file| file.path == ninocut_install::ENGINE_RELATIVE));
}

#[test]
fn install_refuses_linked_root_children_and_recovers_after_link_removal() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("NinoCut");
    let layout = InstallLayout::for_root(&root);
    install(&layout, temp.path()).unwrap();

    let outside = temp.path().join("outside-root-child");
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("keep.txt"), b"outside-marker").unwrap();

    let children = [
        layout.bin_dir(),
        layout.app_dir(),
        layout.config_dir(),
        layout.cache_dir(),
        layout.logs_dir(),
    ];
    for (index, child) in children.iter().enumerate() {
        if child.exists() {
            fs::remove_dir_all(child).unwrap();
        }
        assert!(
            link_dir(&outside, child),
            "failed to create directory link for root child {index}"
        );
        assert!(
            install(&layout, temp.path()).is_err(),
            "root child {index} link must be refused"
        );
        assert_eq!(fs::read(outside.join("keep.txt")).unwrap(), b"outside-marker".to_vec());
        assert!(!outside.join(ENGINE_FILE).exists());
        assert!(!outside.join("fonts").exists());
        remove_link(child);
        install(&layout, temp.path()).unwrap();
        assert_eq!(fs::read(outside.join("keep.txt")).unwrap(), b"outside-marker".to_vec());
    }
}

#[test]
fn install_refuses_linked_root_and_keeps_outside_untouched() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("NinoCut");
    let layout = InstallLayout::for_root(&root);
    let outside = temp.path().join("outside-root");
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("keep.txt"), b"outside-marker").unwrap();
    assert!(
        link_dir(&outside, &root),
        "failed to create directory link for installation root"
    );

    assert!(install(&layout, temp.path()).is_err());
    assert_eq!(fs::read(outside.join("keep.txt")).unwrap(), b"outside-marker".to_vec());
    assert!(!outside.join("bin").exists());

    remove_link(&root);
    install(&layout, temp.path()).unwrap();
    assert!(layout.engine_path().is_file());
    assert_eq!(fs::read(outside.join("keep.txt")).unwrap(), b"outside-marker".to_vec());
}

#[test]
fn uninstall_refuses_linked_managed_directory_without_deleting_outside() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("NinoCut");
    let layout = InstallLayout::for_root(&root);
    install(&layout, temp.path()).unwrap();

    let outside = temp.path().join("outside-fonts");
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("Inter.ttf"), b"outside-victim").unwrap();
    fs::write(outside.join("keep.txt"), b"keep").unwrap();
    let fonts = layout.version_dir(&version()).join("fonts");
    fs::remove_dir_all(&fonts).unwrap();
    assert!(link_dir(&outside, &fonts), "failed to create directory link");

    let registry = MemoryPathRegistry::new();
    let installer = Installer::new(layout.clone(), &registry, &NoProcessTable);
    assert!(
        installer
            .uninstall(&UninstallOptions::default())
            .is_err()
    );
    assert_eq!(
        fs::read(outside.join("Inter.ttf")).unwrap(),
        b"outside-victim".to_vec()
    );
    assert_eq!(fs::read(outside.join("keep.txt")).unwrap(), b"keep".to_vec());
    assert!(layout.manifest_path().exists());
    assert!(layout.engine_path().exists());

    remove_link(&fonts);
    let report = installer
        .uninstall(&UninstallOptions::default())
        .unwrap();
    assert!(report.root_removed);
    assert_eq!(
        fs::read(outside.join("Inter.ttf")).unwrap(),
        b"outside-victim".to_vec()
    );
}

#[test]
fn uninstall_refuses_linked_root_child() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("NinoCut");
    let layout = InstallLayout::for_root(&root);
    install(&layout, temp.path()).unwrap();

    let outside = temp.path().join("outside-bin");
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join(ENGINE_FILE), b"outside-engine").unwrap();
    fs::write(outside.join("victim.txt"), b"victim").unwrap();
    fs::remove_dir_all(layout.bin_dir()).unwrap();
    assert!(
        link_dir(&outside, &layout.bin_dir()),
        "failed to create directory link"
    );

    let registry = MemoryPathRegistry::new();
    let installer = Installer::new(layout.clone(), &registry, &NoProcessTable);
    assert!(
        installer
            .uninstall(&UninstallOptions::default())
            .is_err()
    );
    assert_eq!(fs::read(outside.join(ENGINE_FILE)).unwrap(), b"outside-engine".to_vec());
    assert_eq!(fs::read(outside.join("victim.txt")).unwrap(), b"victim".to_vec());
    assert!(layout.manifest_path().exists());

    remove_link(&layout.bin_dir());
}