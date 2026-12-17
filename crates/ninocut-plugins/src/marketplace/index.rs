//! Main marketplace index (`ninocut.marketplace-index/v1`) and selector
//! resolution.

use serde::{Deserialize, Serialize};

use super::MarketplaceError;

/// Schema identifier for the GitHub-hosted main marketplace index.
pub const MARKETPLACE_INDEX_SCHEMA: &str = "ninocut.marketplace-index/v1";
/// Default repository that hosts the main marketplace index.
pub const DEFAULT_MARKETPLACE_REPOSITORY: &str = "theMikudev/NinoCut";
/// Default ref of the main marketplace index.
pub const DEFAULT_MARKETPLACE_REF: &str = "main";
/// Maximum number of entries accepted from the main index.
pub const MAX_INDEX_ENTRIES: usize = 10_000;
/// Canonical repository allowlisted as the official multi-effect plugin suite.
pub const OFFICIAL_SUITE_REPOSITORY: &str = "https://github.com/theMikudev/NinoCut-MainFX";

/// Validated main marketplace index document.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct MarketplaceIndex {
    pub schema: String,
    #[serde(default)]
    pub plugins: Vec<MarketplaceEntry>,
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// One plugin repository link in the main index.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct MarketplaceEntry {
    pub name: String,
    pub repository: String,
    /// True only for the allowlisted official suite repository; omitted when false.
    #[serde(default, skip_serializing_if = "is_false")]
    pub official: bool,
    /// True when the repository carries the `NinoCut-suite` GitHub topic; omitted when false.
    #[serde(default, skip_serializing_if = "is_false")]
    pub suite: bool,
}

/// Parsed GitHub owner/repository pair.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct RepositoryRef {
    pub owner: String,
    pub repo: String,
}

impl RepositoryRef {
    /// Parses `OWNER/REPO`.
    pub fn parse_slug(value: &str) -> Result<Self, MarketplaceError> {
        let value = value.trim();
        if value.is_empty() || value.contains("://") {
            return Err(MarketplaceError::Invalid(format!(
                "repository `{value}` must use OWNER/REPO"
            )));
        }
        let (owner, repo) = value.split_once('/').ok_or_else(|| {
            MarketplaceError::Invalid(format!("repository `{value}` must use OWNER/REPO"))
        })?;
        if repo.contains('/') {
            return Err(MarketplaceError::Invalid(format!(
                "repository `{value}` must use OWNER/REPO"
            )));
        }
        validate_repository_segment("owner", owner)?;
        validate_repository_segment("repository", repo)?;
        Ok(Self {
            owner: owner.to_string(),
            repo: repo.to_string(),
        })
    }

    /// Parses a canonical `https://github.com/OWNER/REPO` URL.
    pub fn parse_url(value: &str) -> Result<Self, MarketplaceError> {
        let value = value.trim();
        const PREFIX: &str = "https://github.com/";
        let matches_prefix = value
            .as_bytes()
            .get(..PREFIX.len())
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case(PREFIX.as_bytes()));
        if !matches_prefix {
            return Err(MarketplaceError::Invalid(format!(
                "repository URL `{value}` must use https://github.com/OWNER/REPO"
            )));
        }
        let rest = value[PREFIX.len()..].trim_end_matches('/');
        if rest.chars().any(|character| matches!(character, '?' | '#' | '\\' | ' '))
            || rest.split('/').count() != 2
        {
            return Err(MarketplaceError::Invalid(format!(
                "repository URL `{value}` must use https://github.com/OWNER/REPO"
            )));
        }
        let (owner, repo_part) = rest.split_once('/').ok_or_else(|| {
            MarketplaceError::Invalid(format!(
                "repository URL `{value}` must use https://github.com/OWNER/REPO"
            ))
        })?;
        let repo = repo_part.strip_suffix(".git").unwrap_or(repo_part);
        validate_repository_segment("owner", owner)?;
        validate_repository_segment("repository", repo)?;
        Ok(Self {
            owner: owner.to_string(),
            repo: repo.to_string(),
        })
    }

    #[must_use]
    pub fn full_name(&self) -> String {
        format!("{}/{}", self.owner, self.repo)
    }

    #[must_use]
    pub fn canonical_url(&self) -> String {
        format!("https://github.com/{}/{}", self.owner, self.repo)
    }

    #[must_use]
    pub fn matches(&self, other: &Self) -> bool {
        self.owner.eq_ignore_ascii_case(&other.owner) && self.repo.eq_ignore_ascii_case(&other.repo)
    }
}

/// One resolved plugin repository from the main index.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ResolvedEntry {
    pub name: String,
    pub repository: String,
    pub owner: String,
    pub repo: String,
    pub official: bool,
    pub suite: bool,
}

impl ResolvedEntry {
    #[must_use]
    pub fn repository_ref(&self) -> RepositoryRef {
        RepositoryRef {
            owner: self.owner.clone(),
            repo: self.repo.clone(),
        }
    }
}

fn validate_repository_segment(kind: &str, value: &str) -> Result<(), MarketplaceError> {
    if value.is_empty()
        || value.len() > 100
        || value == "."
        || value == ".."
        || value.contains("..")
        || !value
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || "-_.".contains(character))
    {
        return Err(MarketplaceError::Invalid(format!(
            "invalid GitHub {kind} name `{value}`"
        )));
    }
    Ok(())
}

impl MarketplaceIndex {
    /// Parses, validates, canonicalizes repository links, rejects duplicate
    /// repositories, and sorts entries deterministically by name then
    /// repository.
    pub fn from_json(raw: &str) -> Result<Self, MarketplaceError> {
        let parsed: Self = serde_json::from_str(raw).map_err(|error| {
            MarketplaceError::Invalid(format!("invalid marketplace index JSON: {error}"))
        })?;
        if parsed.schema != MARKETPLACE_INDEX_SCHEMA {
            return Err(MarketplaceError::Invalid(format!(
                "unsupported marketplace index schema `{}`, expected `{MARKETPLACE_INDEX_SCHEMA}`",
                parsed.schema
            )));
        }
        if parsed.plugins.len() > MAX_INDEX_ENTRIES {
            return Err(MarketplaceError::Invalid(format!(
                "marketplace index lists {} plugins; the maximum is {MAX_INDEX_ENTRIES}",
                parsed.plugins.len()
            )));
        }
        let mut entries = Vec::with_capacity(parsed.plugins.len());
        let mut repositories = std::collections::BTreeSet::new();
        for entry in parsed.plugins {
            let name = entry.name.trim().to_string();
            if name.is_empty()
                || name.len() > 200
                || name.chars().any(|character| character.is_control())
            {
                return Err(MarketplaceError::Invalid(format!(
                    "invalid marketplace entry name `{}`",
                    entry.name
                )));
            }
            let repository = RepositoryRef::parse_url(&entry.repository)?;
            let key = repository.full_name().to_ascii_lowercase();
            if !repositories.insert(key) {
                return Err(MarketplaceError::Invalid(format!(
                    "duplicate marketplace repository `{}`",
                    repository.canonical_url()
                )));
            }
            entries.push(MarketplaceEntry {
                name,
                repository: repository.canonical_url(),
                official: entry.official,
                suite: entry.suite,
            });
        }
        entries.sort_by(|left, right| {
            left.name
                .cmp(&right.name)
                .then_with(|| left.repository.cmp(&right.repository))
        });
        Ok(Self {
            schema: MARKETPLACE_INDEX_SCHEMA.to_string(),
            plugins: entries,
        })
    }

    #[must_use]
    pub fn to_json_pretty(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_else(|_| String::from("{}"))
    }

    /// Case-insensitive substring search over entry names and repositories.
    #[must_use]
    pub fn search(&self, query: &str) -> Vec<MarketplaceEntry> {
        let needle = query.trim().to_lowercase();
        self.plugins
            .iter()
            .filter(|entry| {
                needle.is_empty()
                    || entry.name.to_lowercase().contains(&needle)
                    || entry.repository.to_lowercase().contains(&needle)
            })
            .cloned()
            .collect()
    }

    /// Resolves a name, `owner/repo`, or repository URL from this index.
    pub fn resolve(&self, selector: &str) -> Result<ResolvedEntry, MarketplaceError> {
        let selector = selector.trim();
        if selector.is_empty() {
            return Err(MarketplaceError::Invalid(
                "plugin selector must not be empty".to_string(),
            ));
        }
        if selector.contains("://") {
            let repository = RepositoryRef::parse_url(selector)?;
            return self
                .find_repository(&repository)
                .ok_or_else(|| missing_selector(selector));
        }
        if selector.contains('/') {
            let repository = RepositoryRef::parse_slug(selector)?;
            return self
                .find_repository(&repository)
                .ok_or_else(|| missing_selector(selector));
        }
        let matches: Vec<&MarketplaceEntry> = self
            .plugins
            .iter()
            .filter(|entry| entry.name.eq_ignore_ascii_case(selector))
            .collect();
        match matches.len() {
            0 => Err(missing_selector(selector)),
            1 => resolved_from_entry(matches[0]),
            _ => {
                let mut candidates: Vec<String> = matches
                    .iter()
                    .map(|entry| entry.repository.clone())
                    .collect();
                candidates.sort();
                Err(MarketplaceError::Ambiguous {
                    selector: selector.to_string(),
                    candidates,
                })
            }
        }
    }

    fn find_repository(&self, repository: &RepositoryRef) -> Option<ResolvedEntry> {
        self.plugins.iter().find_map(|entry| {
            let parsed = RepositoryRef::parse_url(&entry.repository).ok()?;
            if parsed.matches(repository) {
                resolved_from_entry(entry).ok()
            } else {
                None
            }
        })
    }
}

fn resolved_from_entry(entry: &MarketplaceEntry) -> Result<ResolvedEntry, MarketplaceError> {
    let parsed = RepositoryRef::parse_url(&entry.repository)?;
    Ok(ResolvedEntry {
        name: entry.name.clone(),
        repository: parsed.canonical_url(),
        owner: parsed.owner,
        repo: parsed.repo,
        official: entry.official,
        suite: entry.suite,
    })
}

fn missing_selector(selector: &str) -> MarketplaceError {
    MarketplaceError::NotFound(format!(
        "plugin `{selector}` is not in the cached marketplace index; run `ninocut plugin marketplace-refresh`"
    ))
}

#[cfg(test)]
mod tests {
    use super::{MarketplaceIndex, RepositoryRef, MARKETPLACE_INDEX_SCHEMA};

    #[test]
    fn validates_canonicalizes_and_sorts_index() {
        let raw = serde_json::json!({
            "schema": MARKETPLACE_INDEX_SCHEMA,
            "plugins": [
                { "name": "zebra", "repository": "https://github.com/Acme/Zebra/" },
                { "name": "alpha", "repository": "https://github.com/acme/alpha.git" }
            ]
        })
        .to_string();
        let index = MarketplaceIndex::from_json(&raw).expect("valid index");
        assert_eq!(index.plugins[0].name, "alpha");
        assert_eq!(index.plugins[0].repository, "https://github.com/acme/alpha");
        assert_eq!(index.plugins[1].name, "zebra");
    }

    #[test]
    fn rejects_bad_schema_duplicates_and_traversal() {
        assert!(MarketplaceIndex::from_json(
            r#"{"schema":"ninocut.marketplace-index/v9","plugins":[]}"#
        )
        .is_err());
        let duplicate = serde_json::json!({
            "schema": MARKETPLACE_INDEX_SCHEMA,
            "plugins": [
                { "name": "a", "repository": "https://github.com/o/r" },
                { "name": "b", "repository": "https://github.com/O/R" }
            ]
        });
        assert!(MarketplaceIndex::from_json(&duplicate.to_string()).is_err());
        assert!(RepositoryRef::parse_url("https://github.com/../escape").is_err());
        assert!(RepositoryRef::parse_slug("owner/../../escape").is_err());
    }

    #[test]
    fn parses_and_exposes_optional_official_and_suite_flags() {
        let raw = serde_json::json!({
            "schema": MARKETPLACE_INDEX_SCHEMA,
            "plugins": [
                { "name": "plain", "repository": "https://github.com/acme/plain" },
                {
                    "name": "NinoCut-MainFX",
                    "repository": "https://github.com/theMikudev/NinoCut-MainFX",
                    "official": true,
                    "suite": true
                }
            ]
        })
        .to_string();
        let index = MarketplaceIndex::from_json(&raw).expect("valid flagged index");
        let plain = index.resolve("plain").expect("plain entry");
        assert!(!plain.official);
        assert!(!plain.suite);
        let suite = index.resolve("NinoCut-MainFX").expect("suite entry");
        assert!(suite.official);
        assert!(suite.suite);
        assert_eq!(suite.owner, "theMikudev");
        assert_eq!(suite.repo, "NinoCut-MainFX");
        let canonical = index.to_json_pretty();
        let value: serde_json::Value = serde_json::from_str(&canonical).expect("json");
        let plugins = value["plugins"].as_array().expect("plugins");
        let suite_json = plugins
            .iter()
            .find(|entry| entry["name"] == "NinoCut-MainFX")
            .expect("suite entry");
        assert_eq!(suite_json["official"], true);
        assert_eq!(suite_json["suite"], true);
        let plain_json = plugins
            .iter()
            .find(|entry| entry["name"] == "plain")
            .expect("plain entry");
        assert!(plain_json.get("official").is_none());
        assert!(plain_json.get("suite").is_none());
    }

    #[test]
    fn resolves_names_slugs_urls_and_ambiguity() {
        let raw = serde_json::json!({
            "schema": MARKETPLACE_INDEX_SCHEMA,
            "plugins": [
                { "name": "shared", "repository": "https://github.com/a/shared" },
                { "name": "shared", "repository": "https://github.com/b/shared" }
            ]
        })
        .to_string();
        let index = MarketplaceIndex::from_json(&raw).expect("valid index");
        assert!(matches!(
            index.resolve("shared").expect_err("ambiguous"),
            super::MarketplaceError::Ambiguous { .. }
        ));
        assert_eq!(
            index.resolve("a/shared").expect("slug").repository,
            "https://github.com/a/shared"
        );
        assert_eq!(
            index
                .resolve("https://github.com/b/shared")
                .expect("url")
                .owner,
            "b"
        );
        assert!(index.resolve("missing").is_err());
        let found = index.search("SHARED");
        assert_eq!(found.len(), 2);
    }
}
