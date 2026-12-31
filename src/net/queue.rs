//! Loading many things in the background, with as few connections as possible.
//!
//! Every origin has a queue. On HTTP/2, one thread and connection handle the
//! whole queue at once. HTTP/1.1 can only do one thing at a time, so there a
//! few connections share the work, as in other browsers.

use super::{Client, Connection, Error, MAX_REDIRECTS, Next, Request, Response, check_scheme, next_step, origin};
use crate::url::Url;
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

const HTTP1_CONNECTIONS: usize = 6;
/// How often a request is sent if connections keep breaking.
const MAX_ATTEMPTS: usize = 3;

/// Tells background work that its result is no longer needed.
#[derive(Clone, Default)]
pub struct Cancel(Arc<AtomicBool>);

impl Cancel {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

type Callback = Box<dyn FnOnce(Result<(Url, Response), Error>) + Send>;

struct Job {
    request: Request,
    cancel: Cancel,
    done: Callback,
    redirects: usize,
    attempts: usize,
}

impl AsRef<Request> for Job {
    fn as_ref(&self) -> &Request {
        &self.request
    }
}

#[derive(Default)]
pub(super) struct Queue {
    jobs: VecDeque<Job>,
    /// Threads working on this queue.
    workers: usize,
    /// Whether the server is known to speak only HTTP/1.1.
    is_http1: bool,
}

pub(super) type Queues = Mutex<HashMap<String, Queue>>;

impl Client {
    /// Loads something in the background. `done` is called on a network
    /// thread and must not take long. It is dropped after a cancellation.
    pub fn submit(
        self: &Arc<Self>,
        request: Request,
        cancel: Cancel,
        done: impl FnOnce(Result<(Url, Response), Error>) + Send + 'static,
    ) {
        self.enqueue(Job { request, cancel, done: Box::new(done), redirects: 0, attempts: 0 });
    }

    fn enqueue(self: &Arc<Self>, job: Job) {
        if let Err(error) = check_scheme(&job.request) {
            (job.done)(Err(error));
            return;
        }
        let origin = origin(&job.request.url);
        let mut queues = self.queues.lock().unwrap();
        let queue = queues.entry(origin.clone()).or_default();
        queue.is_http1 |= job.request.url.scheme == "http";
        let url = job.request.url.clone();
        queue.jobs.push_back(job);
        self.add_workers(queue, &origin, &url);
    }

    fn add_workers(self: &Arc<Self>, queue: &mut Queue, origin: &str, url: &Url) {
        let limit = if queue.is_http1 { HTTP1_CONNECTIONS.min(queue.jobs.len()) } else { 1 };
        while queue.workers < limit {
            queue.workers += 1;
            let (client, origin, url) = (self.clone(), origin.to_string(), url.clone());
            std::thread::spawn(move || client.work(&origin, &url));
        }
    }

    /// Works on a queue until it is empty.
    fn work(self: &Arc<Self>, origin: &str, url: &Url) {
        let mut connection = self.take_idle(origin);
        loop {
            let current = match connection.take() {
                Some(connection) => Ok(connection),
                None => self.connect(url),
            };
            match current {
                Ok(mut current) => {
                    self.use_connection(&mut current, origin, url);
                    connection = Some(current).filter(Connection::reusable);
                }
                Err(error) => {
                    // The server cannot be reached, so do not try for each.
                    let jobs = std::mem::take(&mut self.queues.lock().unwrap().entry(origin.into()).or_default().jobs);
                    let message = error.to_string();
                    jobs.into_iter().for_each(|job| (job.done)(Err(Error::Protocol(message.clone()))));
                }
            }
            // Deciding to stop and saying so must not be separated, or a new
            // job could be left without a worker.
            let mut queues = self.queues.lock().unwrap();
            let queue = queues.entry(origin.into()).or_default();
            if queue.jobs.is_empty() {
                queue.workers -= 1;
                if queue.workers == 0 {
                    queues.remove(origin);
                }
                break;
            }
        }
        if let Some(connection) = connection {
            self.keep(origin.into(), connection);
        }
    }

    fn use_connection(self: &Arc<Self>, connection: &mut Connection, origin: &str, url: &Url) {
        let mut next = || self.next_job(origin);
        match connection {
            Connection::Http2(connection) => {
                let (unanswered, _) = connection.run(&mut next, &mut |job, response| self.answer(job, response));
                for job in unanswered {
                    self.answer(job, Err(Error::Unprocessed));
                }
            }
            Connection::Http1(connection) => {
                {
                    let mut queues = self.queues.lock().unwrap();
                    let queue = queues.entry(origin.into()).or_default();
                    queue.is_http1 = true;
                    self.add_workers(queue, origin, url);
                }
                while connection.reusable
                    && let Some(job) = next()
                {
                    let response = match connection.send(&job.request) {
                        Err(Error::Io(_)) => Err(Error::Unprocessed),
                        response => response,
                    };
                    self.answer(job, response);
                }
            }
        }
    }

    fn next_job(&self, origin: &str) -> Option<Job> {
        let mut queues = self.queues.lock().unwrap();
        let jobs = &mut queues.get_mut(origin)?.jobs;
        while let Some(job) = jobs.pop_front() {
            if !job.cancel.is_cancelled() {
                return Some(job);
            }
        }
        None
    }

    /// Finishes a job, or puts it back for another attempt or a redirect.
    fn answer(self: &Arc<Self>, mut job: Job, response: Result<Response, Error>) {
        if job.cancel.is_cancelled() {
            return;
        }
        let result = match response {
            Err(Error::Unprocessed) if job.attempts + 1 < MAX_ATTEMPTS => {
                job.attempts += 1;
                return self.enqueue(job);
            }
            Err(error) => Err(error),
            Ok(response) => next_step(job.request.clone(), response),
        };
        match result {
            Ok(Next::Redirect(request)) if job.redirects < MAX_REDIRECTS => {
                self.enqueue(Job { request, redirects: job.redirects + 1, attempts: 0, ..job });
            }
            Ok(Next::Redirect(_)) => (job.done)(Err(super::protocol_error("too many redirects"))),
            Ok(Next::Done(url, response)) => (job.done)(Ok((url, response))),
            Err(error) => (job.done)(Err(error)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    use std::sync::mpsc;
    use std::time::Duration;

    #[test]
    fn http1_uses_several_connections() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
        let connections = Arc::new(Mutex::new(0));
        let counter = connections.clone();
        let refused = Arc::new(Mutex::new(std::collections::HashSet::new()));
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                *counter.lock().unwrap() += 1;
                let refused = refused.clone();
                std::thread::spawn(move || {
                    let mut stream = BufReader::new(stream.unwrap());
                    let mut served = 0;
                    loop {
                        let mut line = String::new();
                        if stream.read_line(&mut line).unwrap_or(0) == 0 {
                            return;
                        }
                        let path = line.split(' ').nth(1).unwrap().to_string();
                        while line != "\r\n" {
                            line.clear();
                            stream.read_line(&mut line).unwrap();
                        }
                        std::thread::sleep(Duration::from_millis(5));
                        served += 1;
                        // Hang up without an answer, but only once for each path.
                        if served % 4 == 0 && refused.lock().unwrap().insert(path.clone()) {
                            return;
                        }
                        let head = match path.strip_prefix("/old") {
                            Some(rest) => format!("302 Found\r\nLocation: /new{rest}"),
                            None => "200 OK".to_string(),
                        };
                        let answer = format!("HTTP/1.1 {head}\r\nContent-Length: {}\r\n\r\n{path}", path.len());
                        stream.get_mut().write_all(answer.as_bytes()).unwrap();
                    }
                });
            }
        });
        let client = Arc::new(Client::default());
        let (sender, receiver) = mpsc::channel();
        let cancelled = Cancel::default();
        cancelled.cancel();
        for i in 0..40 {
            let sender = sender.clone();
            let cancel = if i % 10 == 9 { cancelled.clone() } else { Cancel::default() };
            client.submit(Request::get(base.join(&format!("/old{i}")).unwrap()), cancel, move |result| {
                sender.send(String::from_utf8(result.unwrap().1.body).unwrap()).unwrap();
            });
        }
        drop(sender);
        let mut bodies: Vec<_> = receiver.iter().collect();
        bodies.sort();
        let mut expected: Vec<_> = (0..40).filter(|i| i % 10 != 9).map(|i| format!("/new{i}")).collect();
        expected.sort();
        assert_eq!(bodies, expected);
        assert!(*connections.lock().unwrap() > 6, "the server closed some");
        std::thread::sleep(Duration::from_millis(50));
        assert!(client.queues.lock().unwrap().is_empty(), "no worker is left");
    }

    #[test]
    fn unreachable_servers_fail_every_job() {
        let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let client = Arc::new(Client::default());
        let (sender, receiver) = mpsc::channel();
        for _ in 0..20 {
            let sender = sender.clone();
            let url = Url::parse(&format!("http://127.0.0.1:{port}/")).unwrap();
            client.submit(Request::get(url), Cancel::default(), move |r| sender.send(r.is_err()).unwrap());
        }
        drop(sender);
        assert_eq!(receiver.iter().filter(|failed| *failed).count(), 20);
    }
}
