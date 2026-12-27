//! Completed translations and online dictionary entries, in memory only.
use std::collections::VecDeque;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};

use super::{GenerationGuard, RequestKind};

const TTL: Duration = Duration::from_secs(120);
const CAPACITY: usize = 64;
const MAX_BYTES: usize = 16 * 1024;

type Key = [u8; 32];

struct Entry {
    key: Key,
    value: Box<str>,
    expires: Instant,
}

#[derive(Default)]
struct Cache {
    entries: VecDeque<Entry>,
    cleaning: bool,
}

static CACHE: LazyLock<Mutex<Cache>> = LazyLock::new(Mutex::default);

// Keep the selection out of the key. Frame fields so boundaries are unambiguous.
pub(super) fn key(guard: &GenerationGuard, service: &str, text: &str) -> Key {
    let mut digest = Sha256::new();
    for part in [
        service,
        &guard.source_language,
        &guard.target_language,
        text,
    ] {
        digest.update(part.len().to_le_bytes());
        digest.update(part);
    }
    digest.finalize().into()
}

impl Cache {
    fn get(&self, key: Key, kind: RequestKind, now: Instant) -> Option<String> {
        if kind == RequestKind::Retry {
            return None;
        }
        self.entries
            .iter()
            .rev()
            .find(|entry| entry.key == key && entry.expires > now)
            .map(|entry| entry.value.to_string())
    }

    fn insert(&mut self, key: Key, value: &str, now: Instant) {
        if value.len() > MAX_BYTES || value.trim().is_empty() {
            return;
        }
        self.entries.retain(|entry| entry.key != key);
        if self.entries.len() == CAPACITY {
            self.entries.pop_front();
        }
        self.entries.push_back(Entry {
            key,
            value: value.into(),
            expires: now + TTL,
        });
    }

    fn next_expiry(&mut self, now: Instant) -> Option<Instant> {
        while self
            .entries
            .front()
            .is_some_and(|entry| entry.expires <= now)
        {
            self.entries.pop_front();
        }
        self.entries.front().map(|entry| entry.expires)
    }
}

pub(super) fn get(key: Key, kind: RequestKind) -> Option<String> {
    CACHE.lock().unwrap().get(key, kind, Instant::now())
}

pub(super) fn remember(guard: &GenerationGuard, key: Key, value: &str) {
    let mut cache = CACHE.lock().unwrap();
    // A request started before a configuration change must not repopulate the cache.
    if guard.is_stale() {
        return;
    }
    cache.insert(key, value, Instant::now());
    if !cache.cleaning && !cache.entries.is_empty() {
        cache.cleaning = true;
        crate::runtime::handle().spawn(expire_idle_entries());
    }
}

// One timer releases results even if the user stops translating.
async fn expire_idle_entries() {
    loop {
        let deadline = {
            let mut cache = CACHE.lock().unwrap();
            let Some(deadline) = cache.next_expiry(Instant::now()) else {
                cache.cleaning = false;
                return;
            };
            deadline
        };
        tokio::time::sleep_until(deadline.into()).await;
    }
}

pub(crate) fn clear() {
    CACHE.lock().unwrap().entries.clear();
}

#[cfg(test)]
mod tests {
    use super::*;
    use RequestKind::{Automatic, Manual, Retry};

    #[test]
    fn hits_do_not_extend_expiry_and_retry_refreshes_only_its_own_entry() {
        let mut cache = Cache::default();
        let now = Instant::now();
        cache.insert([0; 32], "first", now);
        cache.insert([1; 32], "second", now);
        let later = now + Duration::from_secs(1);
        assert_eq!(cache.get([0; 32], Manual, later).as_deref(), Some("first"));
        assert_eq!(cache.get([1; 32], Retry, later), None);
        cache.insert([1; 32], "new", later);
        assert_eq!(cache.get([0; 32], Automatic, now + TTL), None);
        assert_eq!(cache.next_expiry(now + TTL), Some(later + TTL));
        assert_eq!(
            cache.get([1; 32], Automatic, now + TTL).as_deref(),
            Some("new")
        );
        assert_eq!(cache.next_expiry(later + TTL), None);
        assert!(cache.entries.is_empty());
    }

    #[test]
    fn size_limits_evict_the_oldest_result() {
        let mut cache = Cache::default();
        let now = Instant::now();
        cache.insert([0; 32], "  ", now);
        cache.insert([0; 32], &"a".repeat(MAX_BYTES + 1), now);
        assert!(cache.entries.is_empty());
        for i in 0..=CAPACITY {
            cache.insert([i as u8; 32], "value", now);
        }
        assert_eq!(cache.entries.len(), CAPACITY);
        assert_eq!(cache.get([0; 32], Manual, now), None);
        assert!(cache.get([1; 32], Automatic, now).is_some());
    }
}
