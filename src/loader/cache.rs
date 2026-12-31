//! Remembers what was loaded, for as long as servers allow (RFC 9111).

use crate::net::Response;
use crate::url::Url;
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Files by address. When it is full, what was not used for the longest time
/// goes first.
pub struct Cache<T> {
    entries: Mutex<HashMap<String, Entry<T>>>,
    capacity: usize,
}

struct Entry<T> {
    value: T,
    size: usize,
    expires: Instant,
    used: Instant,
}

impl<T: Clone> Cache<T> {
    /// The capacity is in whatever unit the sizes are.
    pub fn new(capacity: usize) -> Cache<T> {
        Cache { entries: Mutex::default(), capacity }
    }

    pub fn get(&self, url: &Url) -> Option<T> {
        let mut entries = self.entries.lock().unwrap();
        let now = Instant::now();
        let entry = entries.get_mut(&key(url)).filter(|e| e.expires > now)?;
        entry.used = now;
        Some(entry.value.clone())
    }

    pub fn insert(&self, url: &Url, value: T, size: usize, lifetime: Duration) {
        if size > self.capacity / 2 {
            return;
        }
        let mut entries = self.entries.lock().unwrap();
        let now = Instant::now();
        entries.retain(|_, e| e.expires > now);
        entries.insert(key(url), Entry { value, size, expires: now + lifetime, used: now });
        let mut total: usize = entries.values().map(|e| e.size).sum();
        while total > self.capacity
            && let Some(oldest) = entries.iter().min_by_key(|(_, e)| e.used).map(|(key, _)| key.clone())
        {
            total -= entries.remove(&oldest).map_or(0, |e| e.size);
        }
    }
}

pub fn key(url: &Url) -> String {
    Url { fragment: None, ..url.clone() }.to_string()
}

/// How long a response stays fresh (section 4.2). `None` if it must not be
/// stored. `guess` is for servers that do not say.
pub fn lifetime(response: &Response, guess: Duration) -> Option<Duration> {
    let control = response.header("cache-control").unwrap_or_default().to_ascii_lowercase();
    let mut seconds = guess.as_secs();
    for directive in control.split(',').map(str::trim) {
        match directive.split_once('=') {
            Some(("max-age", value)) => seconds = value.trim_matches('"').parse().unwrap_or(0),
            None if matches!(directive, "no-store" | "no-cache") => return None,
            _ => {}
        }
    }
    let age = response.header("age").and_then(|a| a.trim().parse().ok()).unwrap_or(0);
    let left = seconds.saturating_sub(age).min(365 * 24 * 60 * 60);
    (left > 0).then(|| Duration::from_secs(left))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lifetimes() {
        let of = |headers: &[(&str, &str)]| {
            let headers = headers.iter().map(|(n, v)| (n.to_string(), v.to_string())).collect();
            let response = Response { status: 200, headers, body: Vec::new() };
            lifetime(&response, Duration::from_secs(7)).map(|d| d.as_secs())
        };
        assert_eq!(of(&[("cache-control", "public, max-age=300"), ("age", "100")]), Some(200));
        assert_eq!(of(&[("cache-control", "max-age=300, No-Store")]), None);
        assert_eq!(of(&[("cache-control", "max-age=5"), ("age", "100")]), None);
        assert_eq!(of(&[]), Some(7));
    }

    #[test]
    fn forgets_what_is_old() {
        let cache = Cache::new(10);
        let url = |name: &str| Url::parse(&format!("http://a/{name}#x")).unwrap();
        let minute = Duration::from_secs(60);
        cache.insert(&url("a"), 'a', 5, minute);
        cache.insert(&url("b"), 'b', 5, minute);
        assert_eq!(cache.get(&url("a")), Some('a'));
        cache.insert(&url("c"), 'c', 5, minute);
        cache.insert(&url("huge"), 'h', 11, minute);
        cache.insert(&url("expired"), 'e', 0, Duration::ZERO);
        let found = ["a", "b", "c", "huge", "expired"].map(|name| cache.get(&url(name)));
        assert_eq!(found, [Some('a'), None, Some('c'), None, None]);
    }
}
