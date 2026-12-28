// Copyright (C) 2026 Koimsurai
// SPDX-License-Identifier: AGPL-3.0-only
// Additional terms under section 7 of the license: see NOTICE.

//! Threads that folder listings share, instead of one per folder.
//!
//! Flat view expands every folder below the folder shown: on a home folder that is tens of
//! thousands of listings at once, and a thread each costs a stack, handles, and the scheduler's
//! time to start and end them. A pool grows while work keeps all its threads busy (up to a
//! bound), and its threads end after [`KEEP`] with nothing to do.
//!
//! Jobs may block (a listing on a slow network share does): the pool only bounds how many run at
//! once, it never runs a job on the thread that queued it.

use parking_lot::{Condvar, Mutex};
use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Duration;

/// How long an idle thread waits for more work before it ends.
const KEEP: Duration = Duration::from_secs(10);

/// What runs on the pool.
pub(crate) type Job = Box<dyn FnOnce() + Send + 'static>;

/// A bounded pool of threads running short jobs (see the module docs).
pub(crate) struct Pool(Arc<Inner>);

struct Inner {
    state: Mutex<State>,
    work: Condvar,
    /// Prefix of the threads' names.
    name: &'static str,
}

struct State {
    queue: VecDeque<Job>,
    /// Threads started, busy or idle.
    threads: usize,
    /// Threads waiting for a job.
    idle: usize,
    /// Threads at most.
    max: usize,
}

impl Pool {
    pub(crate) fn new(name: &'static str, max: usize) -> Self {
        Self(Arc::new(Inner {
            state: Mutex::new(State {
                queue: VecDeque::new(),
                threads: 0,
                idle: 0,
                max,
            }),
            work: Condvar::new(),
            name,
        }))
    }

    /// Queues `job`: an idle thread takes it, or a new thread starts (up to the bound).
    pub(crate) fn execute(&self, job: Job) {
        let mut state = self.0.state.lock();
        state.queue.push_back(job);
        // A worker for every job no waiting one will take: more jobs than idle workers means
        // some would wait for a worker that is running a long job (a hung listing blocked the
        // next navigation this way).
        if state.threads < state.max && state.queue.len() > state.idle {
            state.threads += 1;
            let inner = Arc::clone(&self.0);
            drop(state);
            let spawned = std::thread::Builder::new()
                .name(format!("{}-pool", inner.name))
                .spawn(move || run(&inner));
            if let Err(err) = spawned {
                log::error!("failed to start a pooled thread: {err}");
                self.0.state.lock().threads -= 1;
            }
            return;
        }
        if state.idle > 0 {
            self.0.work.notify_one();
        }
    }
}

/// One pool thread: runs queued jobs until the queue has been empty for [`KEEP`].
fn run(inner: &Arc<Inner>) {
    loop {
        // Takes a job, waiting for one while idle: the queue's lock is only held in here, never
        // while a job runs.
        let job = {
            let mut state = inner.state.lock();
            loop {
                if let Some(job) = state.queue.pop_front() {
                    drop(state);
                    break job;
                }
                state.idle += 1;
                let waited = inner.work.wait_for(&mut state, KEEP);
                state.idle -= 1;
                // Woken for a job (or one arrived just as the wait timed out): go take it.
                if !state.queue.is_empty() {
                    continue;
                }
                if waited.timed_out() {
                    state.threads -= 1;
                    drop(state);
                    return;
                }
            }
        };
        // A failing job must not take its thread down; the pool keeps running the rest.
        let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(job));
        if ran.is_err() {
            log::error!("a pooled job panicked");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// Every job runs, and no more run at once than the bound.
    #[test]
    fn jobs_run_within_the_bound() {
        let pool = Pool::new("test", 4);
        let ran = Arc::new(AtomicUsize::new(0));
        let busy = Arc::new(AtomicUsize::new(0));
        let most = Arc::new(AtomicUsize::new(0));
        for _ in 0..32 {
            let ran = Arc::clone(&ran);
            let busy = Arc::clone(&busy);
            let most = Arc::clone(&most);
            pool.execute(Box::new(move || {
                let now = busy.fetch_add(1, Ordering::SeqCst) + 1;
                most.fetch_max(now, Ordering::SeqCst);
                std::thread::sleep(Duration::from_millis(5));
                busy.fetch_sub(1, Ordering::SeqCst);
                ran.fetch_add(1, Ordering::SeqCst);
            }));
        }
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        while ran.load(Ordering::SeqCst) < 32 {
            assert!(std::time::Instant::now() < deadline, "jobs did not all run");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(
            most.load(Ordering::SeqCst) <= 4,
            "more jobs at once than the bound"
        );
    }

    /// A panicking job leaves the pool usable.
    #[test]
    fn a_panicking_job_does_not_stop_the_pool() {
        let pool = Pool::new("test", 2);
        let ran = Arc::new(AtomicUsize::new(0));
        pool.execute(Box::new(|| panic!("boom")));
        let done = Arc::clone(&ran);
        pool.execute(Box::new(move || {
            done.fetch_add(1, Ordering::SeqCst);
        }));
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        while ran.load(Ordering::SeqCst) < 1 {
            assert!(
                std::time::Instant::now() < deadline,
                "the next job did not run"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}
