//! Deterministic multi-GPU frame-range splitting and merge manifests.
//!
//! Splitting uses only the declared [`ResourceBudget`] and an injected
//! [`ResourceSnapshot`]. Devices are weighted by available memory multiplied
//! by their declared throughput weight. Chunks are contiguous, ordered by
//! device identifier, and cover every frame exactly once.

use serde::{Deserialize, Serialize};

use crate::budget::{GpuDevice, ResourceBudget, ResourceSnapshot};
use crate::error::SplitError;

/// Inclusive start and exclusive end frame pair.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct FrameRange {
    pub start: u64,
    pub end: u64,
}

impl FrameRange {
    /// Creates a frame range, rejecting reversed bounds.
    pub fn new(start: u64, end: u64) -> Result<Self, SplitError> {
        if end < start {
            return Err(SplitError::InvalidRange { start, end });
        }
        Ok(Self { start, end })
    }

    /// Number of frames covered by the range.
    #[must_use]
    pub fn len(&self) -> u64 {
        self.end.saturating_sub(self.start)
    }

    /// Returns true when the range covers no frames.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.start == self.end
    }
}

/// One contiguous chunk assigned to one device or to the CPU fallback.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SplitChunk {
    /// Zero-based position in merge order.
    pub index: u32,
    /// Assigned device, or `None` when the chunk runs on CPU.
    pub device_id: Option<u32>,
    /// Adapter name, or `cpu` for the fallback.
    pub device_name: String,
    /// Inclusive first frame.
    pub frame_start: u64,
    /// Exclusive last frame.
    pub frame_end: u64,
}

impl SplitChunk {
    /// Number of frames in this chunk.
    #[must_use]
    pub fn frame_count(&self) -> u64 {
        self.frame_end.saturating_sub(self.frame_start)
    }
}

/// Deterministic assignment of a frame range to devices.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SplitPlan {
    pub range: FrameRange,
    /// Chunks in merge order, contiguous and non-overlapping.
    pub chunks: Vec<SplitChunk>,
    /// True when no usable GPU participated and one CPU chunk was produced.
    pub cpu_fallback: bool,
}

impl SplitPlan {
    /// Splits `range` across usable devices.
    ///
    /// A device participates when its injected free bytes are at least
    /// `min_task_bytes`. If no device qualifies, or none are declared, the
    /// whole range runs as one CPU fallback chunk. Frames are proportional to
    /// available bytes times throughput weight, with largest-remainder ties
    /// broken by device id. Every participating device receives at least one
    /// frame when the range has enough frames to do so; otherwise only the
    /// strongest devices participate.
    pub fn plan(
        budget: &ResourceBudget,
        snapshot: &ResourceSnapshot,
        range: FrameRange,
        min_task_bytes: u64,
    ) -> Result<Self, SplitError> {
        budget
            .validate()
            .map_err(|error| SplitError::InvalidBudget(error.to_string()))?;
        snapshot
            .validate()
            .map_err(|error| SplitError::InvalidSnapshot(error.to_string()))?;

        let mut candidates = Vec::new();
        for device in &budget.devices {
            let available = budget
                .effective_device_bytes(device)
                .min(snapshot.device_free_bytes(device.id).unwrap_or(0));
            if available == 0 || available < min_task_bytes {
                continue;
            }
            let weight = u128::from(available) * u128::from(device.throughput_weight);
            if weight == 0 {
                continue;
            }
            candidates.push(Candidate { device, weight });
        }

        let frames = range.len();
        if frames == 0 {
            return Ok(Self {
                range,
                chunks: Vec::new(),
                cpu_fallback: candidates.is_empty(),
            });
        }
        if candidates.is_empty() {
            return Ok(Self {
                range,
                chunks: vec![SplitChunk {
                    index: 0,
                    device_id: None,
                    device_name: "cpu".to_owned(),
                    frame_start: range.start,
                    frame_end: range.end,
                }],
                cpu_fallback: true,
            });
        }

        candidates.sort_by(|left, right| {
            right
                .weight
                .cmp(&left.weight)
                .then(left.device.id.cmp(&right.device.id))
        });
        let active_count = usize::try_from(frames)
            .unwrap_or(usize::MAX)
            .min(candidates.len());
        let selected = &candidates[..active_count];

        // Allocate total frames proportionally to memory-times-throughput
        // weights, then guarantee one frame per selected device when the
        // largest-remainder pass left a device empty.
        let total_weight = selected.iter().fold(0u128, |total, candidate| {
            total.saturating_add(candidate.weight)
        });
        let mut counts: Vec<u64> = vec![0; active_count];
        let mut remainders: Vec<(u128, u32, usize)> = Vec::with_capacity(active_count);
        let mut assigned = 0u128;
        for (position, candidate) in selected.iter().enumerate() {
            let product = u128::from(frames).saturating_mul(candidate.weight);
            let base = product / total_weight;
            assigned = assigned.saturating_add(base);
            counts[position] = u64::try_from(base).unwrap_or(u64::MAX);
            remainders.push((product % total_weight, candidate.device.id, position));
        }
        remainders.sort_by(|left, right| right.0.cmp(&left.0).then(left.1.cmp(&right.1)));
        let leftover = usize::try_from(u128::from(frames).saturating_sub(assigned))
            .unwrap_or(0)
            .min(active_count);
        for remainder in remainders.iter().take(leftover) {
            counts[remainder.2] = counts[remainder.2].saturating_add(1);
        }

        let mut allocation: Vec<(&Candidate, u64)> = selected
            .iter()
            .zip(counts.iter().copied())
            .collect();
        allocation.sort_by_key(|(candidate, _)| candidate.device.id);
        loop {
            let Some(empty) = allocation.iter().position(|(_, count)| *count == 0) else {
                break;
            };
            let mut donor = None;
            let mut best = 1u64;
            for (index, (_, count)) in allocation.iter().enumerate() {
                if *count > best {
                    best = *count;
                    donor = Some(index);
                }
            }
            let Some(donor) = donor else {
                break;
            };
            allocation[donor].1 = allocation[donor].1.saturating_sub(1);
            allocation[empty].1 = allocation[empty].1.saturating_add(1);
        }
        let mut chunks = Vec::with_capacity(allocation.len());
        let mut cursor = range.start;
        for (position, (candidate, count)) in allocation.into_iter().enumerate() {
            let frame_end = cursor.saturating_add(count).min(range.end);
            chunks.push(SplitChunk {
                index: u32::try_from(position).unwrap_or(u32::MAX),
                device_id: Some(candidate.device.id),
                device_name: candidate.device.name.clone(),
                frame_start: cursor,
                frame_end,
            });
            cursor = frame_end;
        }

        Ok(Self {
            range,
            chunks,
            cpu_fallback: false,
        })
    }

    /// Number of frames in the planned range.
    #[must_use]
    pub fn total_frames(&self) -> u64 {
        self.range.len()
    }

    /// Builds the merge manifest for this plan.
    #[must_use]
    pub fn merge_manifest(&self) -> MergeManifest {
        MergeManifest::from_plan(self)
    }
}

#[derive(Debug, Clone, Copy)]
struct Candidate<'a> {
    device: &'a GpuDevice,
    weight: u128,
}

/// One expected chunk output in merge order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MergeChunk {
    pub index: u32,
    pub device_id: Option<u32>,
    pub device_name: String,
    pub frame_start: u64,
    pub frame_end: u64,
    /// Deterministic expected output name. Callers may relocate it.
    pub expected_output: String,
}

impl MergeChunk {
    /// Number of frames expected from this chunk.
    #[must_use]
    pub fn frame_count(&self) -> u64 {
        self.frame_end.saturating_sub(self.frame_start)
    }
}

/// Expected chunk outputs and their deterministic merge contract.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MergeManifest {
    pub range: FrameRange,
    /// Chunks in merge order.
    pub chunks: Vec<MergeChunk>,
}

impl MergeManifest {
    /// Builds a manifest from a plan using the default `chunk` output prefix.
    #[must_use]
    pub fn from_plan(plan: &SplitPlan) -> Self {
        Self::from_plan_with_prefix(plan, "chunk")
    }

    /// Builds a manifest from a plan using a caller-supplied output prefix.
    #[must_use]
    pub fn from_plan_with_prefix(plan: &SplitPlan, prefix: &str) -> Self {
        Self {
            range: plan.range,
            chunks: plan
                .chunks
                .iter()
                .map(|chunk| MergeChunk {
                    index: chunk.index,
                    device_id: chunk.device_id,
                    device_name: chunk.device_name.clone(),
                    frame_start: chunk.frame_start,
                    frame_end: chunk.frame_end,
                    expected_output: format!(
                        "{prefix}-{:04}-{:06}-{:06}.mp4",
                        chunk.index, chunk.frame_start, chunk.frame_end
                    ),
                })
                .collect(),
        }
    }

    /// Verifies that chunks cover `total_frames` exactly once, in order.
    ///
    /// The expected range starts at [`FrameRange::start`]. Gaps, overlaps,
    /// out-of-order indices, empty chunks, and bounds errors are rejected.
    pub fn verify_complete(&self, total_frames: u64) -> Result<(), SplitError> {
        let plan_frames = self.range.len();
        if plan_frames != total_frames {
            return Err(SplitError::MergeFrameCountMismatch {
                plan_frames,
                expected_frames: total_frames,
            });
        }
        let expected_end = self.range.end;
        if total_frames == 0 {
            if self.chunks.is_empty() {
                return Ok(());
            }
            return Err(SplitError::MergeUnexpectedChunks);
        }
        if self.chunks.is_empty() {
            return Err(SplitError::MergeEmpty {
                expected_frames: total_frames,
            });
        }

        let mut cursor = self.range.start;
        for (position, chunk) in self.chunks.iter().enumerate() {
            let expected_index = u32::try_from(position).unwrap_or(u32::MAX);
            if chunk.index != expected_index {
                return Err(SplitError::MergeIndex {
                    expected: expected_index,
                    found: chunk.index,
                });
            }
            if chunk.frame_end <= chunk.frame_start {
                return Err(SplitError::MergeChunkRange { index: chunk.index });
            }
            if chunk.frame_start > cursor {
                return Err(SplitError::MergeGap {
                    expected: cursor,
                    found: chunk.frame_start,
                });
            }
            if chunk.frame_start < cursor {
                return Err(SplitError::MergeOverlap {
                    previous_end: cursor,
                    next_start: chunk.frame_start,
                });
            }
            if chunk.frame_end > expected_end {
                return Err(SplitError::MergeOutOfBounds {
                    end: chunk.frame_end,
                    expected_end,
                });
            }
            cursor = chunk.frame_end;
        }
        if cursor != expected_end {
            return Err(SplitError::MergeIncomplete {
                covered_until: cursor,
                expected_end,
            });
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::budget::{GpuBackend, GpuDevice, Reserves};

    fn budget(devices: Vec<GpuDevice>) -> ResourceBudget {
        let gpu_bytes = devices
            .iter()
            .fold(0u64, |total, device| total.saturating_add(device.dedicated_bytes));
        ResourceBudget {
            cpu_threads: 4,
            ram_bytes: 1024,
            gpu_bytes,
            devices,
            reserves: Reserves::default(),
        }
    }

    fn device(id: u32, memory: u64) -> GpuDevice {
        GpuDevice::new(id, format!("gpu-{id}"), memory, GpuBackend::Vulkan)
    }

    fn plan(budget: &ResourceBudget, start: u64, end: u64) -> SplitPlan {
        let range = FrameRange::new(start, end).expect("valid range");
        let snapshot = ResourceSnapshot::from_budget(budget);
        SplitPlan::plan(budget, &snapshot, range, 1).expect("valid plan")
    }

    fn assert_contiguous(plan: &SplitPlan) {
        let mut cursor = plan.range.start;
        for (index, chunk) in plan.chunks.iter().enumerate() {
            assert_eq!(chunk.index as usize, index);
            assert_eq!(chunk.frame_start, cursor);
            assert!(chunk.frame_end > chunk.frame_start);
            cursor = chunk.frame_end;
        }
        assert_eq!(cursor, plan.range.end);
    }

    #[test]
    fn no_devices_falls_back_to_cpu() {
        let budget = budget(Vec::new());
        let plan = plan(&budget, 10, 30);
        assert!(plan.cpu_fallback);
        assert_eq!(plan.chunks.len(), 1);
        assert_eq!(plan.chunks[0].device_id, None);
        assert_eq!(plan.chunks[0].device_name, "cpu");
        assert_eq!(plan.chunks[0].frame_start, 10);
        assert_eq!(plan.chunks[0].frame_end, 30);
        assert_contiguous(&plan);
    }

    #[test]
    fn single_device_takes_the_whole_range() {
        let budget = budget(vec![device(1, 1000)]);
        let plan = plan(&budget, 0, 120);
        assert!(!plan.cpu_fallback);
        assert_eq!(plan.chunks.len(), 1);
        assert_eq!(plan.chunks[0].device_id, Some(1));
        assert_eq!(plan.chunks[0].frame_count(), 120);
        assert_contiguous(&plan);
    }

    #[test]
    fn two_equal_devices_split_evenly() {
        let budget = budget(vec![device(1, 1000), device(2, 1000)]);
        let plan = plan(&budget, 0, 100);
        assert_eq!(plan.chunks.len(), 2);
        assert_eq!(plan.chunks[0].frame_count(), 50);
        assert_eq!(plan.chunks[1].frame_count(), 50);
        assert_contiguous(&plan);
    }

    #[test]
    fn unequal_memory_weights_follow_capacity() {
        let budget = budget(vec![device(1, 1000), device(2, 3000)]);
        let plan = plan(&budget, 0, 400);
        assert_eq!(plan.chunks.len(), 2);
        assert_eq!(plan.chunks[0].frame_count(), 100);
        assert_eq!(plan.chunks[1].frame_count(), 300);
        assert_contiguous(&plan);
    }

    #[test]
    fn throughput_weights_change_the_split() {
        let left = device(1, 1000).with_throughput_weight(1);
        let right = device(2, 1000).with_throughput_weight(3);
        let budget = budget(vec![left, right]);
        let plan = plan(&budget, 0, 100);
        assert_eq!(plan.chunks.len(), 2);
        assert_eq!(plan.chunks[0].frame_count(), 25);
        assert_eq!(plan.chunks[1].frame_count(), 75);
        assert_contiguous(&plan);
    }

    #[test]
    fn device_below_minimum_task_memory_is_skipped() {
        let budget = budget(vec![device(1, 50), device(2, 1000)]);
        let range = FrameRange::new(0, 100).expect("valid range");
        let snapshot = ResourceSnapshot::from_budget(&budget);
        let plan = SplitPlan::plan(&budget, &snapshot, range, 100).expect("valid plan");
        assert_eq!(plan.chunks.len(), 1);
        assert_eq!(plan.chunks[0].device_id, Some(2));
        assert_eq!(plan.chunks[0].frame_count(), 100);
    }

    #[test]
    fn all_devices_below_minimum_fall_back_to_cpu() {
        let budget = budget(vec![device(1, 50), device(2, 50)]);
        let range = FrameRange::new(0, 100).expect("valid range");
        let snapshot = ResourceSnapshot::from_budget(&budget);
        let plan = SplitPlan::plan(&budget, &snapshot, range, 100).expect("valid plan");
        assert!(plan.cpu_fallback);
        assert_eq!(plan.chunks.len(), 1);
        assert_eq!(plan.chunks[0].device_id, None);
    }

    #[test]
    fn fewer_frames_than_devices_assigns_only_needed_devices() {
        let budget = budget(vec![device(1, 1000), device(2, 1000), device(3, 1000)]);
        let plan = plan(&budget, 0, 2);
        assert_eq!(plan.chunks.len(), 2);
        assert_eq!(plan.chunks[0].device_id, Some(1));
        assert_eq!(plan.chunks[1].device_id, Some(2));
        assert_eq!(plan.chunks[0].frame_count(), 1);
        assert_eq!(plan.chunks[1].frame_count(), 1);
        assert_contiguous(&plan);
    }

    #[test]
    fn plans_are_deterministic_for_repeated_calls() {
        let budget = budget(vec![device(2, 500), device(1, 1000), device(3, 250)]);
        let first = plan(&budget, 7, 407);
        let second = plan(&budget, 7, 407);
        assert_eq!(first, second);
        assert_contiguous(&first);
    }

    #[test]
    fn zero_frame_range_produces_no_chunks() {
        let budget = budget(vec![device(1, 1000)]);
        let plan = plan(&budget, 50, 50);
        assert!(plan.chunks.is_empty());
        assert!(!plan.cpu_fallback);
        assert_eq!(plan.total_frames(), 0);
        plan.merge_manifest()
            .verify_complete(0)
            .expect("empty plan verifies");
    }

    #[test]
    fn invalid_ranges_are_rejected() {
        assert_eq!(
            FrameRange::new(10, 5),
            Err(SplitError::InvalidRange { start: 10, end: 5 })
        );
    }

    #[test]
    fn merge_manifest_covers_plan_exactly() {
        let budget = budget(vec![device(1, 1000), device(2, 1000)]);
        let plan = plan(&budget, 5, 105);
        let manifest = plan.merge_manifest();
        assert_eq!(manifest.chunks.len(), 2);
        assert_eq!(manifest.chunks[0].expected_output, "chunk-0000-000005-000055.mp4");
        manifest
            .verify_complete(plan.total_frames())
            .expect("manifest is complete");
    }

    #[test]
    fn merge_manifest_rejects_gaps_and_overlaps() {
        let budget = budget(vec![device(1, 1000), device(2, 1000)]);
        let plan = plan(&budget, 0, 10);
        let manifest = plan.merge_manifest();

        let mut gap = manifest.clone();
        gap.chunks[1].frame_start += 1;
        assert!(matches!(
            gap.verify_complete(10),
            Err(SplitError::MergeGap { .. })
        ));

        let mut overlap = manifest.clone();
        overlap.chunks[1].frame_start -= 1;
        assert!(matches!(
            overlap.verify_complete(10),
            Err(SplitError::MergeOverlap { .. })
        ));
    }

    #[test]
    fn merge_manifest_rejects_bounds_and_count_errors() {
        let budget = budget(vec![device(1, 1000), device(2, 1000)]);
        let plan = plan(&budget, 0, 10);
        let manifest = plan.merge_manifest();

        let mut bounds = manifest.clone();
        bounds.chunks[1].frame_end += 1;
        assert!(matches!(
            bounds.verify_complete(10),
            Err(SplitError::MergeOutOfBounds { .. })
        ));

        let mut incomplete = manifest.clone();
        incomplete.chunks[1].frame_end -= 1;
        assert!(matches!(
            incomplete.verify_complete(10),
            Err(SplitError::MergeIncomplete { .. })
        ));

        assert!(matches!(
            manifest.verify_complete(11),
            Err(SplitError::MergeFrameCountMismatch { .. })
        ));

        let mut index = manifest.clone();
        index.chunks[1].index = 5;
        assert!(matches!(
            index.verify_complete(10),
            Err(SplitError::MergeIndex { .. })
        ));
    }

    #[test]
    fn merge_manifest_accepts_cpu_fallback() {
        let budget = budget(Vec::new());
        let plan = plan(&budget, 100, 200);
        let manifest = plan.merge_manifest();
        assert_eq!(manifest.chunks.len(), 1);
        assert_eq!(manifest.chunks[0].device_id, None);
        manifest.verify_complete(100).expect("cpu fallback verifies");
    }

    #[test]
    fn merge_manifest_rejects_chunks_for_empty_range() {
        let manifest = MergeManifest {
            range: FrameRange::new(0, 0).expect("valid range"),
            chunks: vec![MergeChunk {
                index: 0,
                device_id: None,
                device_name: "cpu".to_owned(),
                frame_start: 0,
                frame_end: 0,
                expected_output: "chunk.mp4".to_owned(),
            }],
        };
        assert_eq!(
            manifest.verify_complete(0),
            Err(SplitError::MergeUnexpectedChunks)
        );
    }
}