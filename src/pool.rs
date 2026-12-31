//! Threads for work that keeps a processor busy, such as decoding images.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

/// More would mostly cost memory, as each can hold a whole image.
const MAX_THREADS: usize = 8;

type Job = Box<dyn FnOnce() + Send>;

/// Threads only exist while there is something to do.
#[derive(Default)]
pub struct Pool {
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    jobs: VecDeque<Job>,
    threads: usize,
}

impl Pool {
    pub fn run(self: &Arc<Self>, job: impl FnOnce() + Send + 'static) {
        let mut state = self.state.lock().unwrap();
        state.jobs.push_back(Box::new(job));
        let limit = std::thread::available_parallelism().map_or(1, usize::from).min(MAX_THREADS);
        if state.threads < limit {
            state.threads += 1;
            let pool = self.clone();
            std::thread::spawn(move || {
                while let Some(job) = pool.next() {
                    job();
                }
            });
        }
    }

    /// The next job. Without one, the calling thread has to end.
    fn next(&self) -> Option<Job> {
        let mut state = self.state.lock().unwrap();
        let job = state.jobs.pop_front();
        if job.is_none() {
            state.threads -= 1;
            if state.threads == 0 {
                drop(state);
                crate::memory::give_back();
            }
        }
        job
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
}
