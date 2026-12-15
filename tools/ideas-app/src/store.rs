//! Markdown-backed idea store.
//!
//! Every idea is one Markdown file in the data directory. The format is
//! deliberately plain so a human, an editor, and an AI agent can all read and
//! edit it without a parser dependency.

use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use chrono::{Local, SecondsFormat};
use serde::Serialize;

/// One idea as returned to the UI.
#[derive(Debug, Clone, Serialize)]
pub struct Idea {
    pub id: String,
    pub title: String,
    pub status: String,
    pub created: String,
    pub updated: String,
    pub details: String,
    pub why: String,
    pub triage: String,
    pub conversation: String,
}

#[derive(Debug)]
pub enum StoreError {
    Invalid(String),
    NotFound,
    Io(io::Error),
}

impl fmt::Display for StoreError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(message) => formatter.write_str(message),
            Self::NotFound => formatter.write_str("Idea not found."),
            Self::Io(error) => write!(formatter, "I/O error: {error}"),
        }
    }
}

impl std::error::Error for StoreError {}

impl From<io::Error> for StoreError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

/// File-backed store. One lock serializes mutations so names cannot collide.
#[derive(Debug)]
pub struct Store {
    root: PathBuf,
    write_lock: Mutex<()>,
}

impl Store {
    pub fn new(root: PathBuf) -> Result<Self, StoreError> {
        fs::create_dir_all(&root)?;
        Ok(Self {
            root,
            write_lock: Mutex::new(()),
        })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn list(&self) -> Result<Vec<Idea>, StoreError> {
        let mut ideas = Vec::new();
        for entry in fs::read_dir(&self.root)? {
            let entry = match entry {
                Ok(entry) => entry,
                Err(_) => continue,
            };
            let path = entry.path();
            if !is_markdown(&path) {
                continue;
            }
            let Some(id) = path.file_stem().and_then(|stem| stem.to_str()) else {
                continue;
            };
            if id.starts_with('.') {
                continue;
            }
            let raw = match fs::read_to_string(&path) {
                Ok(raw) => raw,
                Err(_) => continue,
            };
            ideas.push(idea_from(id, &Document::parse(&raw)));
        }
        ideas.sort_by(|left, right| {
            right
                .updated
                .cmp(&left.updated)
                .then_with(|| left.title.to_lowercase().cmp(&right.title.to_lowercase()))
        });
        Ok(ideas)
    }

    pub fn create(&self, title: &str, details: &str, why: &str) -> Result<Idea, StoreError> {
        let title = title.trim();
        if title.is_empty() {
            return Err(StoreError::Invalid("Title must not be empty.".into()));
        }

        let _guard = self.lock();
        let now = Local::now();
        let created = now.to_rfc3339_opts(SecondsFormat::Secs, false);
        let date = now.format("%Y-%m-%d");
        let slug = slugify(title);
        let document = Document::new(title, details.trim(), why.trim(), &created);

        for suffix in 1..=999 {
            let file_name = if suffix == 1 {
                format!("{date}-{slug}.md")
            } else {
                format!("{date}-{slug}-{suffix}.md")
            };
            let path = self.root.join(&file_name);
            let mut file = match OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)
            {
                Ok(file) => file,
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(StoreError::Io(error)),
            };
            if let Err(error) = file.write_all(document.render().as_bytes()) {
                drop(file);
                let _ = fs::remove_file(&path);
                return Err(StoreError::Io(error));
            }
            let id = path
                .file_stem()
                .and_then(|stem| stem.to_str())
                .unwrap_or("idea")
                .to_string();
            return Ok(idea_from(&id, &document));
        }

        Err(StoreError::Invalid(
            "Could not allocate a unique file name.".into(),
        ))
    }

    pub fn update(
        &self,
        id: &str,
        title: &str,
        details: &str,
        why: &str,
    ) -> Result<Idea, StoreError> {
        let title = title.trim();
        if title.is_empty() {
            return Err(StoreError::Invalid("Title must not be empty.".into()));
        }

        let _guard = self.lock();
        let path = self.path_for_id(id)?;
        let raw = fs::read_to_string(&path)?;
        let mut document = Document::parse(&raw);
        document.title = title.to_string();
        document.updated = Local::now().to_rfc3339_opts(SecondsFormat::Secs, false);
        document.set_section("Details", details.trim());
        document.set_section("Why it matters", why.trim());
        fs::write(&path, document.render())?;
        Ok(idea_from(id, &document))
    }

    pub fn reply(&self, id: &str, text: &str) -> Result<Idea, StoreError> {
        let text = text.trim();
        if text.is_empty() {
            return Err(StoreError::Invalid("Reply must not be empty.".into()));
        }

        let _guard = self.lock();
        let path = self.path_for_id(id)?;
        let raw = fs::read_to_string(&path)?;
        let mut document = Document::parse(&raw);
        let now = Local::now();
        let entry = format!(
            "### {} - user\n\n{}",
            now.format("%Y-%m-%d %H:%M"),
            text
        );
        let existing = document.section("Conversation").trim();
        let conversation = if existing.is_empty() || existing == "_No replies yet._" {
            entry
        } else {
            format!("{existing}\n\n{entry}")
        };
        document.updated = now.to_rfc3339_opts(SecondsFormat::Secs, false);
        document.set_section("Conversation", &conversation);
        fs::write(&path, document.render())?;
        Ok(idea_from(id, &document))
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, ()> {
        match self.write_lock.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        }
    }

    fn path_for_id(&self, id: &str) -> Result<PathBuf, StoreError> {
        if id.is_empty() || id.contains('/') || id.contains('\\') || id.contains("..") {
            return Err(StoreError::NotFound);
        }
        for entry in fs::read_dir(&self.root)? {
            let entry = match entry {
                Ok(entry) => entry,
                Err(_) => continue,
            };
            let path = entry.path();
            if path.file_stem().and_then(|stem| stem.to_str()) == Some(id) && is_markdown(&path) {
                return Ok(path);
            }
        }
        Err(StoreError::NotFound)
    }
}

fn is_markdown(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("md"))
}

fn idea_from(id: &str, document: &Document) -> Idea {
    Idea {
        id: id.to_string(),
        title: if document.title.trim().is_empty() {
            id.to_string()
        } else {
            document.title.trim().to_string()
        },
        status: if document.status.trim().is_empty() {
            "new".to_string()
        } else {
            document.status.trim().to_string()
        },
        created: document.created.trim().to_string(),
        updated: document.updated.trim().to_string(),
        details: document.section("Details").trim().to_string(),
        why: document.section("Why it matters").trim().to_string(),
        triage: document.section("Triage").trim().to_string(),
        conversation: document.section("Conversation").trim().to_string(),
    }
}

fn slugify(title: &str) -> String {
    let mut output = String::new();
    for character in title.chars() {
        let replacement = match character {
            'ä' | 'Ä' => Some("ae"),
            'ö' | 'Ö' => Some("oe"),
            'ü' | 'Ü' => Some("ue"),
            'ß' => Some("ss"),
            _ => None,
        };
        if let Some(text) = replacement {
            output.push_str(text);
        } else if character.is_ascii_alphanumeric() {
            output.push(character.to_ascii_lowercase());
        } else if (character.is_whitespace() || character == '-' || character == '_')
            && !output.is_empty()
            && !output.ends_with('-')
        {
            output.push('-');
        }
        if output.len() >= 48 {
            break;
        }
    }
    let trimmed = output.trim_matches('-');
    if trimmed.is_empty() {
        "idea".to_string()
    } else {
        trimmed.to_string()
    }
}

#[derive(Debug, Clone)]
struct Section {
    heading: String,
    body: String,
}

#[derive(Debug, Clone)]
struct Document {
    title: String,
    status: String,
    created: String,
    updated: String,
    sections: Vec<Section>,
}

impl Document {
    fn new(title: &str, details: &str, why: &str, timestamp: &str) -> Self {
        Self {
            title: title.to_string(),
            status: "new".to_string(),
            created: timestamp.to_string(),
            updated: timestamp.to_string(),
            sections: vec![
                Section::new("Details", details),
                Section::new("Why it matters", why),
                Section::new("Triage", ""),
                Section::new("Conversation", ""),
            ],
        }
    }

    fn parse(raw: &str) -> Self {
        let normalized = raw.replace("\r\n", "\n").replace('\r', "\n");
        let mut document = Self {
            title: String::new(),
            status: "new".to_string(),
            created: String::new(),
            updated: String::new(),
            sections: Vec::new(),
        };
        let mut current: Option<Section> = None;

        for line in normalized.lines() {
            if let Some(heading) = line.strip_prefix("## ") {
                if let Some(section) = current.take() {
                    document.sections.push(section);
                }
                current = Some(Section {
                    heading: heading.trim().to_string(),
                    body: String::new(),
                });
                continue;
            }

            if let Some(section) = current.as_mut() {
                section.body.push_str(line);
                section.body.push('\n');
                continue;
            }

            if document.title.is_empty() {
                if let Some(heading) = line.strip_prefix("# ") {
                    let heading = heading.trim();
                    document.title = heading
                        .strip_prefix("Idea:")
                        .map(str::trim)
                        .unwrap_or(heading)
                        .to_string();
                    continue;
                }
            }

            if let Some(field) = line.strip_prefix("- ") {
                if let Some((key, value)) = field.split_once(':') {
                    let key = key.trim().to_ascii_lowercase();
                    let value = value.trim().to_string();
                    match key.as_str() {
                        "status" => document.status = value,
                        "created" => document.created = value,
                        "updated" => document.updated = value,
                        _ => {}
                    }
                }
            }
        }

        if let Some(section) = current.take() {
            document.sections.push(section);
        }
        for section in &mut document.sections {
            section.body = section.body.trim().to_string();
        }
        document
    }

    fn section(&self, name: &str) -> &str {
        self.sections
            .iter()
            .find(|section| section.heading.eq_ignore_ascii_case(name))
            .map_or("", |section| section.body.as_str())
    }

    fn set_section(&mut self, name: &str, body: &str) {
        if let Some(section) = self
            .sections
            .iter_mut()
            .find(|section| section.heading.eq_ignore_ascii_case(name))
        {
            section.body = body.trim().to_string();
        } else {
            self.sections.push(Section::new(name, body));
        }
    }

    fn render(&self) -> String {
        let mut output = String::new();
        output.push_str(&format!("# Idea: {}\n\n", self.title.trim()));
        output.push_str(&format!("- Status: {}\n", self.status.trim()));
        if !self.created.trim().is_empty() {
            output.push_str(&format!("- Created: {}\n", self.created.trim()));
        }
        if !self.updated.trim().is_empty() {
            output.push_str(&format!("- Updated: {}\n", self.updated.trim()));
        }
        output.push('\n');
        for section in &self.sections {
            output.push_str(&format!("## {}\n\n", section.heading));
            if !section.body.trim().is_empty() {
                output.push_str(section.body.trim());
                output.push('\n');
            }
            output.push('\n');
        }
        output
    }
}

impl Section {
    fn new(heading: &str, body: &str) -> Self {
        Self {
            heading: heading.to_string(),
            body: body.trim().to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    static TEST_STORE_COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_store() -> Store {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock after epoch")
            .as_nanos();
        let counter = TEST_STORE_COUNTER.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "nino-ideas-test-{}-{unique}-{counter}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        Store::new(root).expect("create test store")
    }

    fn cleanup(store: &Store) {
        let _ = fs::remove_dir_all(store.root());
    }

    #[test]
    fn document_round_trips() {
        let document = Document::new("A title", "Some details", "A reason", "2026-12-14T12:00:00+01:00");
        let parsed = Document::parse(&document.render());
        assert_eq!(parsed.title, "A title");
        assert_eq!(parsed.status, "new");
        assert_eq!(parsed.section("Details"), "Some details");
        assert_eq!(parsed.section("Why it matters"), "A reason");
    }

    #[test]
    fn create_list_and_reply() {
        let store = temp_store();
        let idea = store
            .create("First idea", "Do the thing", "Because it helps")
            .expect("create idea");
        assert_eq!(idea.status, "new");
        assert!(idea.id.ends_with("first-idea"));

        let ideas = store.list().expect("list ideas");
        assert_eq!(ideas.len(), 1);
        assert_eq!(ideas[0].details, "Do the thing");

        let replied = store.reply(&idea.id, "This is my answer.").expect("reply");
        assert!(replied.conversation.contains("This is my answer."));
        assert!(replied.conversation.contains("- user"));
        assert_eq!(replied.status, "new");
        cleanup(&store);
    }

    #[test]
    fn update_preserves_agent_triage() {
        let store = temp_store();
        let idea = store
            .create("Original", "Details", "Why")
            .expect("create idea");
        let path = store.path_for_id(&idea.id).expect("find idea");
        let mut document = Document::parse(&fs::read_to_string(&path).expect("read idea"));
        document.set_section("Triage", "Which platform?");
        fs::write(&path, document.render()).expect("write triage");

        let updated = store
            .update(&idea.id, "Renamed", "New details", "New why")
            .expect("update idea");
        assert_eq!(updated.title, "Renamed");
        assert_eq!(updated.details, "New details");
        assert!(updated.triage.contains("Which platform?"));
        cleanup(&store);
    }

    #[test]
    fn slugify_handles_umlauts_and_punctuation() {
        assert_eq!(slugify("Größe & Space!"), "groesse-space");
        assert_eq!(slugify("  Hello, world  "), "hello-world");
        assert_eq!(slugify("!!!"), "idea");
    }
}