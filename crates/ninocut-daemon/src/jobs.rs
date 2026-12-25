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
        if self.cancel.load(Ordering::SeqCst)
            || matches!(
                snapshot.state,
                JobState::Stopped | JobState::Completed | JobState::Failed
            )
        {
            return;
        }
        snapshot.progress = progress.clamp(0.0, 1.0);
    }

    pub fn set_message(&self, message: impl Into<String>) {
        let mut snapshot = lock(&self.snapshot);
        if self.cancel.load(Ordering::SeqCst)
            || matches!(
                snapshot.state,
                JobState::Stopped | JobState::Completed | JobState::Failed
            )
        {
            return;
        }
        snapshot.message = Some(message.into());
    }
}

struct ActiveJob {
    /// Unique job id (monotonic generation); worker completion only updates
    /// `Inner` when this id still matches the active job.
    id: String,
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
        if inner.active.is_some() {
            return Err(DaemonError::Job(
                "a render job is already running or stopping".to_string(),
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
        let id_for_thread = id.clone();

        // Hold the snapshot lock across spawn and the initial clone so the
        // caller deterministically observes the initial `Queued` state.
        let initial_guard = lock(&snapshot);
        let join = thread::spawn(move || {
            let cancelled_before_start = {
                let mut state = lock(&snapshot_for_thread);
                if cancel_for_thread.load(Ordering::SeqCst) || state.state == JobState::Stopped {
                    true
                } else {
                    state.state = JobState::Running;
                    state.started_at = now_secs();
                    false
                }
            };
            if cancelled_before_start {
                finish_job(
                    &inner_for_thread,
                    &id_for_thread,
                    &snapshot_for_thread,
                    true,
                    Ok(()),
                );
                return;
            }
            let result = if reporter.is_cancelled() {
                Ok(())
            } else {
                executor.execute(
                    RenderJob {
                        project,
                        output,
                        settings,
                    },
                    reporter,
                )
            };
            let cancelled = cancel_for_thread.load(Ordering::SeqCst);
            finish_job(
                &inner_for_thread,
                &id_for_thread,
                &snapshot_for_thread,
                cancelled,
                result,
            );
        });

        let initial = initial_guard.clone();
        drop(initial_guard);
        inner.active = Some(ActiveJob {
            id,
            snapshot,
            cancel,
            join: Some(join),
        });
        Ok(initial)
    }

    pub fn stop(&self) -> Option<JobSnapshot> {
        let inner = lock(&self.inner);
        let active = inner.active.as_ref()?;
        let mut snapshot = lock(&active.snapshot);
        match snapshot.state {
            JobState::Queued | JobState::Running => {
                active.cancel.store(true, Ordering::SeqCst);
                snapshot.state = JobState::Stopped;
                snapshot.message = Some("stopping".to_string());
                Some(snapshot.clone())
            }
            JobState::Stopped => {
                active.cancel.store(true, Ordering::SeqCst);
                Some(snapshot.clone())
            }
            JobState::Completed | JobState::Failed => None,
        }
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

    /// Cancel the active job and wait for its worker to exit.
    pub fn shutdown(&self) {
        let join = {
            let mut inner = lock(&self.inner);
            if let Some(active) = inner.active.as_mut() {
                active.cancel.store(true, Ordering::SeqCst);
                active.join.take()
            } else {
                None
            }
        };
        if let Some(join) = join {
            let _ = join.join();
        }
    }
}

impl Drop for JobManager {
    fn drop(&mut self) {
        let active = {
            let mut inner = lock(&self.inner);
            if let Some(active) = inner.active.as_mut() {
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

fn finish_job(
    inner: &Mutex<Inner>,
    job_id: &str,
    snapshot: &Mutex<JobSnapshot>,
    cancelled: bool,
    result: Result<(), String>,
) {
    // Keep the inner -> snapshot lock order used by status/stop: terminal
    // state and clearing `active` become visible atomically, so a new job can
    // never be rejected after status already reported a terminal job.
    let mut inner = lock(inner);
    if inner
        .active
        .as_ref()
        .is_none_or(|active| active.id != job_id)
    {
        return;
    }
    let finished = {
        let mut state = lock(snapshot);
        state.finished_at = Some(now_secs());
        if cancelled || state.state == JobState::Stopped {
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
    match finished.state {
        JobState::Completed => inner.completed += 1,
        JobState::Failed => inner.failed += 1,
        _ => {}
    }
    inner.last = Some(finished);
    inner.active = None;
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
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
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

    struct LatchExecutor {
        started: Arc<AtomicBool>,
        release: Arc<Mutex<bool>>,
        active: Arc<AtomicUsize>,
        max_active: Arc<AtomicUsize>,
        executions: Arc<AtomicUsize>,
    }

    impl LatchExecutor {
        fn new() -> Self {
            Self {
                started: Arc::new(AtomicBool::new(false)),
                release: Arc::new(Mutex::new(false)),
                active: Arc::new(AtomicUsize::new(0)),
                max_active: Arc::new(AtomicUsize::new(0)),
                executions: Arc::new(AtomicUsize::new(0)),
            }
        }

        fn release(&self) {
            *self.release.lock().expect("release lock") = true;
        }
    }

    impl JobExecutor for LatchExecutor {
        fn execute(&self, _job: RenderJob, _reporter: JobReporter) -> Result<(), String> {
            let current = self.active.fetch_add(1, Ordering::SeqCst) + 1;
            self.max_active.fetch_max(current, Ordering::SeqCst);
            self.executions.fetch_add(1, Ordering::SeqCst);
            self.started.store(true, Ordering::SeqCst);
            loop {
                if *self.release.lock().expect("release lock") {
                    break;
                }
                std::thread::sleep(Duration::from_millis(2));
            }
            self.active.fetch_sub(1, Ordering::SeqCst);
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
        let deadline = Instant::now() + Duration::from_secs(5);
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
            manager.completed() == 1
                && manager.status().is_some_and(|snapshot| {
                    snapshot.state == JobState::Completed && snapshot.progress == 1.0
                })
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

    #[test]
    fn stop_then_start_rejects_until_old_worker_exits_without_overlap() {
        let executor = Arc::new(LatchExecutor::new());
        let executor_trait: Arc<dyn JobExecutor> = Arc::clone(&executor);
        let manager = JobManager::new(&executor_trait);
        let first = manager.start(job()).unwrap();
        assert_eq!(first.state, JobState::Queued);
        assert!(wait_for(|| executor.started.load(Ordering::SeqCst)));
        let stopped = manager.stop().unwrap();
        assert_eq!(stopped.id, first.id);
        assert_eq!(stopped.state, JobState::Stopped);
        assert_eq!(manager.status().unwrap().state, JobState::Stopped);
        assert!(manager.start(job()).is_err());
        assert_eq!(executor.executions.load(Ordering::SeqCst), 1);
        assert_eq!(executor.max_active.load(Ordering::SeqCst), 1);

        executor.release();
        let deadline = Instant::now() + Duration::from_secs(2);
        let second = loop {
            match manager.start(job()) {
                Ok(snapshot) => break snapshot,
                Err(error) => {
                    assert!(Instant::now() < deadline, "old worker did not exit: {error}");
                    std::thread::sleep(Duration::from_millis(5));
                }
            }
        };
        assert_ne!(second.id, first.id);
        assert_eq!(second.state, JobState::Queued);
        assert!(wait_for(|| {
            manager.completed() == 1
                && manager.status().is_some_and(|snapshot| {
                    snapshot.id == second.id && snapshot.state == JobState::Completed
                })
        }));
        assert_eq!(executor.executions.load(Ordering::SeqCst), 2);
        assert_eq!(executor.max_active.load(Ordering::SeqCst), 1);
        assert_eq!(manager.completed(), 1);
        assert_eq!(manager.failed(), 0);
    }

    #[test]
    fn stale_worker_success_after_stop_does_not_complete_or_clobber_new_job() {
        let executor = Arc::new(LatchExecutor::new());
        let executor_trait: Arc<dyn JobExecutor> = Arc::clone(&executor);
        let manager = JobManager::new(&executor_trait);
        let first = manager.start(job()).unwrap();
        assert!(wait_for(|| executor.started.load(Ordering::SeqCst)));
        let stopped = manager.stop().unwrap();
        assert_eq!(stopped.state, JobState::Stopped);
        assert!(manager.start(job()).is_err());

        // The latch executor ignores cancellation and returns Ok late.
        executor.release();
        let deadline = Instant::now() + Duration::from_secs(2);
        let second = loop {
            match manager.start(job()) {
                Ok(snapshot) => break snapshot,
                Err(error) => {
                    assert!(Instant::now() < deadline, "old worker did not exit: {error}");
                    std::thread::sleep(Duration::from_millis(5));
                }
            }
        };
        assert_ne!(second.id, first.id);
        assert!(wait_for(|| {
            manager.completed() == 1
                && manager.status().is_some_and(|snapshot| {
                    snapshot.id == second.id && snapshot.state == JobState::Completed
                })
        }));
        let last = manager.status().unwrap();
        assert_eq!(last.id, second.id);
        assert_eq!(last.state, JobState::Completed);
        assert_eq!(manager.completed(), 1);
        assert_eq!(manager.failed(), 0);
    }

    #[test]
    fn stop_immediately_after_start_never_leaves_a_running_state() {
        for _ in 0..64 {
            let started = Arc::new(AtomicBool::new(false));
            let manager = JobManager::new(Arc::new(BlockingExecutor {
                started: Arc::clone(&started),
            }));
            manager.start(job()).unwrap();
            let stopped = manager.stop().unwrap();
            assert_eq!(stopped.state, JobState::Stopped);
            assert!(wait_for(|| {
                manager.status().is_some_and(|snapshot| {
                    snapshot.state == JobState::Stopped
                        && snapshot.finished_at.is_some()
                        && snapshot.message.as_deref() == Some("stopped")
                })
            }));
            let final_snapshot = manager.status().unwrap();
            assert_eq!(final_snapshot.state, JobState::Stopped);
            assert_eq!(manager.completed(), 0);
            assert_eq!(manager.failed(), 0);
        }
    }

    #[test]
    fn stop_after_completion_does_not_flip_the_terminal_state() {
        let manager = JobManager::new(Arc::new(CompletingExecutor));
        manager.start(job()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while manager.completed() == 0 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        let _ = manager.stop();
        assert!(wait_for(|| {
            manager.completed() == 1
                && manager.status().is_some_and(|snapshot| {
                    snapshot.state == JobState::Completed
                })
        }));
        assert_eq!(manager.completed(), 1);
        assert_eq!(manager.failed(), 0);
    }
}
