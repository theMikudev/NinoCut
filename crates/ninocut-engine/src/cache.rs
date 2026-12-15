//! Bounded LRU frame cache for deterministic previews and repeated renders.

use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;

use crate::render::RenderedFrame;

pub(crate) const DEFAULT_MAX_BYTES: usize = 256 * 1024 * 1024;

pub(crate) struct FrameCache {
    entries: BTreeMap<String, Arc<RenderedFrame>>,
    order: VecDeque<String>,
    bytes: usize,
    max_bytes: usize,
}

impl Default for FrameCache {
    fn default() -> Self {
        Self {
            entries: BTreeMap::new(),
            order: VecDeque::new(),
            bytes: 0,
            max_bytes: DEFAULT_MAX_BYTES,
        }
    }
}

impl FrameCache {
    pub fn with_max_bytes(max_bytes: usize) -> Self {
        Self {
            max_bytes,
            ..Self::default()
        }
    }

    pub fn max_bytes(&self) -> usize {
        self.max_bytes
    }

    /// Change the byte budget and evict least-recently-used entries until the
    /// cache fits. A budget of zero disables storage.
    pub fn set_max_bytes(&mut self, max_bytes: usize) {
        self.max_bytes = max_bytes;
        self.evict_to_fit();
    }

    fn evict_to_fit(&mut self) {
        while self.bytes > self.max_bytes {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            if let Some(removed) = self.entries.remove(&oldest) {
                self.bytes = self.bytes.saturating_sub(
                    removed.frame.width() as usize * removed.frame.height() as usize * 4,
                );
            }
        }
    }

    pub fn get(&mut self, key: &str) -> Option<Arc<RenderedFrame>> {
        let value = self.entries.get(key).cloned()?;
        self.order.retain(|existing| existing != key);
        self.order.push_back(key.to_string());
        Some(value)
    }

    pub fn insert(&mut self, key: String, frame: RenderedFrame) {
        let frame_bytes = frame.frame.width() as usize * frame.frame.height() as usize * 4;
        if frame_bytes > self.max_bytes {
            return;
        }
        if let Some(previous) = self.entries.remove(&key) {
            self.bytes = self.bytes.saturating_sub(
                previous.frame.width() as usize * previous.frame.height() as usize * 4,
            );
            self.order.retain(|existing| existing != &key);
        }
        while self.bytes.saturating_add(frame_bytes) > self.max_bytes {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            if let Some(removed) = self.entries.remove(&oldest) {
                self.bytes = self.bytes.saturating_sub(
                    removed.frame.width() as usize * removed.frame.height() as usize * 4,
                );
            }
        }
        self.bytes = self.bytes.saturating_add(frame_bytes);
        self.order.push_back(key.clone());
        self.entries.insert(key, Arc::new(frame));
    }

    pub fn bytes(&self) -> usize {
        self.bytes
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.order.clear();
        self.bytes = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::FrameCache;
    use crate::render::{RenderWarning, RenderedFrame};
    use ninocut_render::{Backend, Frame};

    fn frame(width: u32, height: u32) -> RenderedFrame {
        RenderedFrame {
            frame: Frame::filled(width, height, ninocut_core::Color::WHITE).unwrap(),
            warnings: Vec::<RenderWarning>::new(),
            backend: Backend::Cpu,
        }
    }

    #[test]
    fn default_budget_is_256_mib() {
        let cache = FrameCache::default();
        assert_eq!(cache.max_bytes(), 256 * 1024 * 1024);
    }

    #[test]
    fn caches_and_touches_entries() {
        let mut cache = FrameCache::default();
        cache.insert("a".to_string(), frame(10, 10));
        assert!(cache.get("a").is_some());
        assert_eq!(cache.len(), 1);
        assert_eq!(cache.bytes(), 400);
    }

    #[test]
    fn evicts_old_entries_at_the_budget() {
        let mut cache = FrameCache::default();
        cache.max_bytes = 800;
        cache.insert("a".to_string(), frame(10, 10));
        cache.insert("b".to_string(), frame(10, 10));
        assert_eq!(cache.len(), 2);
        cache.insert("c".to_string(), frame(10, 10));
        assert_eq!(cache.len(), 2);
        assert!(cache.get("a").is_none());
        assert!(cache.get("b").is_some());
        assert!(cache.get("c").is_some());
    }

    #[test]
    fn soak_stays_within_the_byte_budget() {
        let mut cache = FrameCache::default();
        cache.max_bytes = 64 * 1024;
        for index in 0..5_000 {
            cache.insert(format!("frame-{index}"), frame(16, 16));
            assert!(cache.bytes() <= cache.max_bytes);
        }
        assert_eq!(cache.len(), 64);
        assert_eq!(cache.bytes(), 64 * 1024);
    }

    #[test]
    fn ten_thousand_insertions_stay_bounded() {
        let mut cache = FrameCache::with_max_bytes(64 * 1024);
        for index in 0..10_000 {
            cache.insert(format!("soak-{index}"), frame(16, 16));
            assert!(cache.bytes() <= cache.max_bytes());
        }
        assert_eq!(cache.max_bytes(), 64 * 1024);
        assert_eq!(cache.len(), 64);
        assert_eq!(cache.bytes(), 64 * 1024);
    }

    #[test]
    fn shrinking_the_budget_evicts_immediately() {
        let mut cache = FrameCache::with_max_bytes(800);
        cache.insert("a".to_string(), frame(10, 10));
        cache.insert("b".to_string(), frame(10, 10));
        assert_eq!(cache.len(), 2);

        cache.set_max_bytes(400);
        assert_eq!(cache.len(), 1);
        assert_eq!(cache.bytes(), 400);
        assert!(cache.get("b").is_some());
        assert!(cache.get("a").is_none());

        cache.set_max_bytes(0);
        assert_eq!(cache.len(), 0);
        assert_eq!(cache.bytes(), 0);
    }

    #[test]
    fn clear_releases_the_budget() {
        let mut cache = FrameCache::default();
        cache.insert("a".to_string(), frame(10, 10));
        cache.clear();
        assert_eq!(cache.len(), 0);
        assert_eq!(cache.bytes(), 0);
    }
}