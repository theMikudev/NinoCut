//! Render job queue with progress, cancellation, and completion state.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{DaemonError, DaemonResult};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobState {
    Queued,
    Running,
    Completed,
    Failed,
    Stopped,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JobSnapshot {
    pub id: String,
    pub project: String,
    pub output: String,
    pub state: JobState,
    pub progress: f32,
    pub message: Option<String>,
    pub error: Option<String>,
    pub started_at: u64,
    pub finished_at: Option<u64>,
}

#[derive(Debug, Clone)]
pub struct RenderJob {
    pub project: String,
    pub output: String,
    pub settings: Value,
}

pub trait JobExecutor: Send + Sync + 'static {
    fn execute(&self, job: RenderJob, reporter: JobReporter) -> Result<(), String>;
}

#[derive(Debug, Clone)]
pub struct JobReporter {
    snapshot: Arc<Mutex<JobSnapshot>>,
    cancel: Arc<AtomicBool>,
}

impl JobReporter {
    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        self.cancel.load(Ordering::SeqCst)
    }

    pub fn set_progress(&self, progress: f32) {
        let mut snapshot = lock(&self.snapshot);
        snapshot.progress = progress.clamp(0.0, 1.0);
    }

    pub fn set_message(&self, message: impl Into<String>) {
        lock(&self.snapshot).message = Some(message.into());
    }
}

struct ActiveJob {
    snapshot: Arc<Mutex<JobSnapshot>>,
    cancel: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
}

#[derive(Default)]
struct Inner {
    active: Option<ActiveJob>,
    last: Option<JobSnapshot>,
    completed: u64,
    failed: u64,
    project: Option<String>,
}

pub struct JobManager {
    executor: Arc<dyn JobExecutor>,
    inner: Arc<Mutex<Inner>>,
    next_id: AtomicU64,
}

impl JobManager {
    #[must_use]
    pub fn new(executor: Arc<dyn JobExecutor>) -> Self {
        Self {
            executor,
            inner: Arc::new(Mutex::new(Inner::default())),
            next_id: AtomicU64::new(1),
        }
    }

    pub fn start(&self, job: RenderJob) -> DaemonResult<JobSnapshot> {
        let mut inner = lock(&self.inner);
        if inner
            .active
            .as_ref()
            .is_some_and(|active| {
                let snapshot = lock(&active.snapshot);
                matches!(snapshot.state, JobState::Queued | JobState::Running)
            })
        {
            return Err(DaemonError::Job(
                "a render job is already running".to_string(),
            ));
        }

        let id = format!("job-{}", self.next_id.fetch_add(1, Ordering::SeqCst));
        let snapshot = Arc::new(Mutex::new(JobSnapshot {
            id: id.clone(),
            project: job.project.clone(),
            output: job.output.clone(),
            state: JobState::Queued,
            progress: 0.0,
            message: None,
            error: None,
            started_at: 0,
            finished_at: None,
        }));
        let cancel = Arc::new(AtomicBool::new(false));
        let reporter = JobReporter {
            snapshot: Arc::clone(&snapshot),
            cancel: Arc::clone(&cancel),
        };
        let inner_for_thread = Arc::clone(&self.inner);
        let snapshot_for_thread = Arc::clone(&snapshot);
        let cancel_for_thread = Arc::clone(&cancel);
        let executor = Arc::clone(&self.executor);
        let project = job.project.clone();
        let output = job.output.clone();
        let settings = job.settings.clone();

        let join = thread::spawn(move || {
            {
                let mut state = lock(&snapshot_for_thread);
                state.state = JobState::Running;
                state.started_at = now_secs();
            }
            let result = executor.execute(
                RenderJob {
                    project,
                    output,
                    settings,
                },
                reporter,
            );
            let cancelled = cancel_for_thread.load(Ordering::SeqCst);
            let finished = {
                let mut state = lock(&snapshot_for_thread);
                state.finished_at = Some(now_secs());
                if cancelled {
                    state.state = JobState::Stopped;
                    state.message = Some("stopped".to_string());
                } else if let Err(error) = result {
                    state.state = JobState::Failed;
                    state.error = Some(error);
                } else {
                    state.state = JobState::Completed;
                    state.progress = 1.0;
                }
                state.clone()
            };

            let mut inner = lock(&inner_for_thread);
            inner.active = None;
            match finished.state {
                JobState::Completed => inner.completed += 1,
                JobState::Failed => inner.failed += 1,
                _ => {}
            }
            inner.last = Some(finished);
        });

        inner.active = Some(ActiveJob {
            snapshot: Arc::clone(&snapshot),
            cancel,
            join: Some(join),
        });
        let initial = lock(&snapshot).clone();
        Ok(initial)
    }

    pub fn stop(&self) -> Option<JobSnapshot> {
        let inner = lock(&self.inner);
        let active = inner.active.as_ref()?;
        active.cancel.store(true, Ordering::SeqCst);
        let mut snapshot = lock(&active.snapshot);
        snapshot.state = JobState::Stopped;
        snapshot.message = Some("stopping".to_string());
        Some(snapshot.clone())
    }

    pub fn status(&self) -> Option<JobSnapshot> {
        let inner = lock(&self.inner);
        if let Some(active) = &inner.active {
            return Some(lock(&active.snapshot).clone());
        }
        inner.last.clone()
    }

    pub fn set_project(&self, project: Option<String>) {
        lock(&self.inner).project = project;
    }

    #[must_use]
    pub fn project(&self) -> Option<String> {
        lock(&self.inner).project.clone()
    }

    #[must_use]
    pub fn completed(&self) -> u64 {
        lock(&self.inner).completed
    }

    #[must_use]
    pub fn failed(&self) -> u64 {
        lock(&self.inner).failed
    }

    pub fn shutdown(&self) {
        let inner = lock(&self.inner);
        if let Some(active) = &inner.active {
            active.cancel.store(true, Ordering::SeqCst);
        }
    }
}

impl Drop for JobManager {
    fn drop(&mut self) {
        let active = {
            let mut inner = lock(&self.inner);
            if let Some(active) = &inner.active {
                active.cancel.store(true, Ordering::SeqCst);
            }
            inner.active.take()
        };
        if let Some(mut active) = active {
            if let Some(join) = active.join.take() {
                let _ = join.join();
            }
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    match mutex.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use super::{JobExecutor, JobManager, JobReporter, JobState, RenderJob};

    struct CompletingExecutor;

    impl JobExecutor for CompletingExecutor {
        fn execute(&self, _job: RenderJob, reporter: JobReporter) -> Result<(), String> {
            reporter.set_progress(0.5);
            reporter.set_message("halfway");
            Ok(())
        }
    }

    struct BlockingExecutor {
        started: Arc<AtomicBool>,
    }

    impl JobExecutor for BlockingExecutor {
        fn execute(&self, _job: RenderJob, reporter: JobReporter) -> Result<(), String> {
            self.started.store(true, Ordering::SeqCst);
            while !reporter.is_cancelled() {
                std::thread::sleep(Duration::from_millis(5));
            }
            Ok(())
        }
    }

    fn job() -> RenderJob {
        RenderJob {
            project: "project.json".to_string(),
            output: "out.mp4".to_string(),
            settings: serde_json::json!({}),
        }
    }

    fn wait_for<F: Fn() -> bool>(condition: F) -> bool {
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            if condition() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        false
    }

    #[test]
    fn completes_a_job_and_records_progress() {
        let manager = JobManager::new(Arc::new(CompletingExecutor));
        let snapshot = manager.start(job()).unwrap();
        assert_eq!(snapshot.state, JobState::Queued);
        assert!(wait_for(|| {
            manager
                .status()
                .is_some_and(|snapshot| snapshot.state == JobState::Completed)
        }));
        let finished = manager.status().unwrap();
        assert_eq!(finished.progress, 1.0);
        assert_eq!(manager.completed(), 1);
    }

    #[test]
    fn cancels_a_blocking_job() {
        let started = Arc::new(AtomicBool::new(false));
        let manager = JobManager::new(Arc::new(BlockingExecutor {
            started: Arc::clone(&started),
        }));
        manager.start(job()).unwrap();
        assert!(wait_for(|| started.load(Ordering::SeqCst)));
        let stopped = manager.stop().unwrap();
        assert_eq!(stopped.state, JobState::Stopped);
        assert!(wait_for(|| {
            manager
                .status()
                .is_some_and(|snapshot| snapshot.state == JobState::Stopped)
        }));
    }

    #[test]
    fn rejects_a_second_active_job() {
        let manager = JobManager::new(Arc::new(BlockingExecutor {
            started: Arc::new(AtomicBool::new(false)),
        }));
        manager.start(job()).unwrap();
        assert!(manager.start(job()).is_err());
    }
}