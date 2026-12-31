//! Threads for work that keeps a processor busy, such as decoding images.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::thread::{self, Thread};
use std::time::{Duration, Instant};

/// More would mostly cost memory, as each can hold a whole image.
const MAX_THREADS: usize = 8;

/// How long a thread waits for more work. Animations need one again and again.
const PATIENCE: Duration = Duration::from_secs(1);

type Job = Box<dyn FnOnce() + Send>;

/// Threads only exist while there is something to do, and shortly after.
#[derive(Default)]
pub struct Pool {
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    jobs: VecDeque<Job>,
    threads: usize,
    /// Those that wait for work. The last one gets it, so that the others can
    /// end if they are not needed.
    idle: Vec<Thread>,
}

impl Pool {
    pub fn run(self: &Arc<Self>, job: impl FnOnce() + Send + 'static) {
        let mut state = self.state.lock().unwrap();
        state.jobs.push_back(Box::new(job));
        if let Some(thread) = state.idle.pop() {
            thread.unpark();
            return;
        }
        let limit = thread::available_parallelism().map_or(1, usize::from).min(MAX_THREADS);
        if state.threads < limit {
            state.threads += 1;
            let pool = self.clone();
            thread::spawn(move || {
                while let Some(job) = pool.next() {
                    job();
                }
            });
        }
    }

    /// The next job. Without one, the calling thread has to end.
    fn next(&self) -> Option<Job> {
        let deadline = Instant::now() + PATIENCE;
        let current = thread::current();
        loop {
            let mut state = self.state.lock().unwrap();
            let place = state.idle.iter().position(|t| t.id() == current.id());
            let job = state.jobs.pop_front();
            let left = deadline.saturating_duration_since(Instant::now());
            if job.is_some() || left.is_zero() {
                if let Some(place) = place {
                    state.idle.remove(place);
                }
                if job.is_none() {
                    state.threads -= 1;
                    drop(state);
                    crate::memory::give_back();
                }
                return job;
            }
            if place.is_none() {
                state.idle.push(current.clone());
            }
            drop(state);
            thread::park_timeout(left);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn does_everything_once() {
        let pool = Arc::new(Pool::default());
        let (sender, receiver) = mpsc::channel();
        for i in 0..1000 {
            let sender = sender.clone();
            pool.run(move || sender.send(i).unwrap());
        }
        drop(sender);
        let mut results: Vec<i32> = receiver.iter().collect();
        results.sort_unstable();
        assert_eq!(results, (0..1000).collect::<Vec<_>>());
    }

    #[test]
    fn reuses_threads() {
        let pool = Arc::new(Pool::default());
        let (sender, receiver) = mpsc::channel();
        for _ in 0..50 {
            let sender = sender.clone();
            pool.run(move || sender.send(()).unwrap());
            receiver.recv().unwrap();
            thread::sleep(Duration::from_millis(1));
        }
        assert!(pool.state.lock().unwrap().threads <= 2);
        thread::sleep(PATIENCE + Duration::from_millis(500));
        assert_eq!(pool.state.lock().unwrap().threads, 0);
    }
}
