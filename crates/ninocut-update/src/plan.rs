//! Version comparison and update planning.

use ninocut_install::{InstallLayout, InstallManifest, Version};

use crate::error::UpdateError;
use ninocut_install::CurrentPointer;

/// What an update request would do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdateAction {
    /// No NinoCut installation exists yet.
    FreshInstall,
    /// The target version is newer.
    Upgrade,
    /// The target version is older.
    Downgrade,
    /// The installation already runs the target version.
    UpToDate,
}

impl UpdateAction {
    /// Stable machine-readable name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::FreshInstall => "fresh_install",
            Self::Upgrade => "upgrade",
            Self::Downgrade => "downgrade",
            Self::UpToDate => "up_to_date",
        }
    }

    /// Whether applying this plan changes the installation.
    #[must_use]
    pub const fn requires_changes(self) -> bool {
        !matches!(self, Self::UpToDate)
    }
}

/// A comparison of the installed version against a target version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdatePlan {
    /// Currently installed version, when any.
    pub current: Option<Version>,
    /// Version requested by the update.
    pub target: Version,
    /// Action the update would take.
    pub action: UpdateAction,
}

impl UpdatePlan {
    /// Whether applying this plan changes the installation.
    #[must_use]
    pub const fn requires_changes(&self) -> bool {
        self.action.requires_changes()
    }
}

/// Plan an update from `current` to `target`.
#[must_use]
pub fn plan_update(current: Option<&Version>, target: &Version) -> UpdatePlan {
    let action = match current {
        None => UpdateAction::FreshInstall,
        Some(current) if current == target => UpdateAction::UpToDate,
        Some(current) if current > target => UpdateAction::Downgrade,
        Some(_) => UpdateAction::Upgrade,
    };
    UpdatePlan {
        current: current.cloned(),
        target: target.clone(),
        action,
    }
}

/// Read the installed version from the pointer, falling back to the manifest.
pub fn installed_version(layout: &InstallLayout) -> Result<Option<Version>, UpdateError> {
    if let Some(pointer) = CurrentPointer::read(layout)? {
        return Ok(Some(pointer.version));
    }
    Ok(InstallManifest::read_optional(layout)?.map(|manifest| manifest.version))
}

/// Plan an update against the installation in `layout`.
pub fn plan_from_layout(
    layout: &InstallLayout,
    target: &Version,
) -> Result<UpdatePlan, UpdateError> {
    let current = installed_version(layout)?;
    Ok(plan_update(current.as_ref(), target))
}

#[cfg(test)]
mod tests {
    use super::{UpdateAction, plan_update};
    use ninocut_install::Version;

    fn version(input: &str) -> Version {
        input.parse().unwrap()
    }

    #[test]
    fn plans_every_update_shape() {
        let target = version("0.2.0");
        assert_eq!(
            plan_update(None, &target).action,
            UpdateAction::FreshInstall
        );
        assert_eq!(
            plan_update(Some(&version("0.1.0")), &target).action,
            UpdateAction::Upgrade
        );
        assert_eq!(
            plan_update(Some(&version("0.3.0")), &target).action,
            UpdateAction::Downgrade
        );
        assert_eq!(
            plan_update(Some(&version("0.2.0")), &target).action,
            UpdateAction::UpToDate
        );
    }

    #[test]
    fn prereleases_sort_before_their_release() {
        let plan = plan_update(Some(&version("0.2.0-beta.1")), &version("0.2.0"));
        assert_eq!(plan.action, UpdateAction::Upgrade);
        assert!(plan.requires_changes());
    }

    #[test]
    fn actions_have_stable_names() {
        assert_eq!(UpdateAction::FreshInstall.as_str(), "fresh_install");
        assert_eq!(UpdateAction::Upgrade.as_str(), "upgrade");
        assert_eq!(UpdateAction::Downgrade.as_str(), "downgrade");
        assert_eq!(UpdateAction::UpToDate.as_str(), "up_to_date");
        assert!(!UpdateAction::UpToDate.requires_changes());
    }
}