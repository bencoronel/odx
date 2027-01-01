//! What plugins' health checks and facts last answered, kept until each answer expires.
use std::{
    collections::HashMap,
    sync::{Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};

/// Environment, plugin, and the id of the check or fact.
type Key = (String, String, String);

struct Entry<T> {
    value: T,
    recorded_at: Instant,
    expires_at: Instant,
}

/// At most `MAX` answers; the oldest one makes room.
pub(crate) struct PluginReads<T, const MAX: usize>(Mutex<State<T>>);

struct State<T> {
    entries: HashMap<Key, Entry<T>>,
    /// How many times answers were dropped.
    forgets: u64,
}

impl<T, const MAX: usize> Default for PluginReads<T, MAX> {
    fn default() -> Self {
        Self(Mutex::new(State {
            entries: HashMap::new(),
            forgets: 0,
        }))
    }
}

impl<T: Clone, const MAX: usize> PluginReads<T, MAX> {
    fn state(&self) -> MutexGuard<'_, State<T>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The answer, unless it expired.
    pub(crate) fn get(&self, key: &Key) -> Option<T> {
        self.state()
            .entries
            .get(key)
            .filter(|entry| entry.expires_at > Instant::now())
            .map(|entry| entry.value.clone())
    }

    /// Taken before asking Odoo, for `insert` to tell whether answers were dropped meanwhile.
    pub(crate) fn forgets(&self) -> u64 {
        self.state().forgets
    }

    /// Keeps an answer asked for at `since` (`forgets`), unless a change dropped answers after that: it may be
    /// from before the change.
    // shortcut: a drop anywhere discards every answer in flight, which is asked for again; track keys if that gets common.
    pub(crate) fn insert(&self, since: u64, key: Key, ttl: Duration, value: T) {
        let now = Instant::now();
        let mut state = self.state();
        if state.forgets != since {
            return;
        }
        let entries = &mut state.entries;
        if !entries.contains_key(&key)
            && entries.len() >= MAX
            && let Some(oldest) = entries
                .iter()
                .min_by_key(|(_, entry)| entry.recorded_at)
                .map(|(key, _)| key.clone())
        {
            entries.remove(&oldest);
        }
        entries.insert(
            key,
            Entry {
                value,
                recorded_at: now,
                expires_at: now + ttl,
            },
        );
    }

    /// Drop the answers whose environment and plugin `dropped` says. Only `Core::forget_odoo_reads` calls it.
    pub(crate) fn forget(&self, dropped: impl Fn(&str, &str) -> bool) {
        let mut state = self.state();
        state.forgets += 1;
        state
            .entries
            .retain(|(env, plugin, _), _| !dropped(env, plugin));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_expire_and_the_oldest_makes_room() {
        let cache = PluginReads::<u8, 2>::default();
        let key = |id: &str| ("env".to_owned(), "plugin".to_owned(), id.to_owned());
        cache.insert(0, key("gone"), Duration::ZERO, 1);
        assert_eq!(cache.get(&key("gone")), None, "expired");
        let minute = Duration::from_secs(60);
        cache.insert(0, key("a"), minute, 2);
        cache.insert(0, key("a"), minute, 3);
        cache.insert(0, key("b"), minute, 4);
        assert_eq!(
            cache.state().entries.len(),
            2,
            "replacing one drops no other"
        );
        assert_eq!(cache.get(&key("a")), Some(3));
        cache.insert(0, key("c"), minute, 5);
        assert_eq!(cache.get(&key("a")), None, "the oldest left");
        assert_eq!(cache.get(&key("b")), Some(4));
    }
}
