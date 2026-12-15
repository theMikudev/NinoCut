//! Bounded promise-job queue for deterministic microtask execution.
//!
//! Boa's default queue runs promise jobs until the queue is empty. A script can
//! enqueue a new promise job from every job callback, which would never return.
//! This queue runs at most a configured number of jobs per turn and records an
//! overflow that the runtime turns into a typed budget error.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::fmt;

use boa_engine::job::{FutureJob, JobQueue, NativeJob};
use boa_engine::Context;

/// FIFO job queue with a per-turn job budget.
pub(crate) struct BoundedJobQueue {
    queue: RefCell<VecDeque<NativeJob>>,
    max_jobs: Cell<usize>,
    overflowed: Cell<bool>,
}

impl BoundedJobQueue {
    /// Build a queue with the given per-turn limit.
    pub(crate) fn new(max_jobs: usize) -> Self {
        Self {
            queue: RefCell::new(VecDeque::new()),
            max_jobs: Cell::new(max_jobs),
            overflowed: Cell::new(false),
        }
    }

    /// Read and clear the overflow marker.
    pub(crate) fn take_overflow(&self) -> bool {
        self.overflowed.replace(false)
    }
}

impl fmt::Debug for BoundedJobQueue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BoundedJobQueue")
            .field("queued", &self.queue.borrow().len())
            .field("max_jobs", &self.max_jobs.get())
            .field("overflowed", &self.overflowed.get())
            .finish()
    }
}

impl JobQueue for BoundedJobQueue {
    fn enqueue_promise_job(&self, job: NativeJob, _context: &mut Context) {
        self.queue.borrow_mut().push_back(job);
    }

    fn run_jobs(&self, context: &mut Context) {
        let max_jobs = self.max_jobs.get();
        let mut ran = 0_usize;
        loop {
            let next = self.queue.borrow_mut().pop_front();
            let Some(job) = next else {
                break;
            };
            if ran >= max_jobs {
                self.queue.borrow_mut().clear();
                self.overflowed.set(true);
                break;
            }
            ran = ran.saturating_add(1);
            if job.call(context).is_err() {
                self.queue.borrow_mut().clear();
                break;
            }
        }
    }

    fn enqueue_future_job(&self, future: FutureJob, context: &mut Context) {
        let job = pollster::block_on(future);
        self.enqueue_promise_job(job, context);
    }
}