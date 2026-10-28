use super::CommandKey;
use std::collections::{HashMap, VecDeque};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Pool {
    General,
    Protected,
}

/// One FIFO for general work, with an independent protected path for small jobs.
/// Protected admission never consumes memory reserved for the general FIFO head.
pub(super) struct Queue {
    waiting: VecDeque<(CommandKey, u64)>,
    active: HashMap<CommandKey, (Pool, u64)>,
    general: u64,
    protected: u64,
    small: u64,
    general_used: u64,
    protected_used: u64,
    retained_custody: u64,
}

impl Queue {
    pub(super) fn new(general: u64, protected: u64, small: u64) -> Self {
        Self {
            waiting: VecDeque::new(),
            active: HashMap::new(),
            general,
            protected,
            small,
            general_used: 0,
            protected_used: 0,
            retained_custody: 0,
        }
    }

    pub(super) fn push(&mut self, key: CommandKey, bytes: u64) {
        self.waiting.push_back((key, bytes));
    }

    /// Restore capacity already owned by an allocation found on disk.
    /// Failed recovery leaves any matching waiter available for later admission.
    pub(super) fn recover_active(&mut self, key: CommandKey, bytes: u64) -> Result<(), String> {
        if self.active.contains_key(&key) {
            return Ok(());
        }
        let pool =
            if bytes <= self.small && bytes <= self.protected.saturating_sub(self.protected_used) {
                Pool::Protected
            } else if bytes <= self.general.saturating_sub(self.general_used) {
                Pool::General
            } else {
                return Err("recovered command allocations exceed configured capacity".into());
            };
        self.waiting.retain(|(waiting, _)| waiting != &key);
        match pool {
            Pool::Protected => self.protected_used += bytes,
            Pool::General => self.general_used += bytes,
        }
        self.active.insert(key, (pool, bytes));
        Ok(())
    }

    pub(super) fn retain_external_custody(&mut self, bytes: u64) {
        self.retained_custody = bytes;
    }

    pub(super) fn next(&mut self) -> Option<(CommandKey, u64)> {
        let remaining = (u128::from(self.general) + u128::from(self.protected))
            .saturating_sub(u128::from(self.general_used) + u128::from(self.protected_used))
            .saturating_sub(u128::from(self.retained_custody));
        let protected = self.waiting.iter().position(|(_, bytes)| {
            u128::from(*bytes) <= remaining
                && *bytes <= self.small
                && *bytes <= self.protected - self.protected_used
        });
        let (position, pool) = if let Some(position) = protected {
            (position, Pool::Protected)
        } else if u128::from(self.waiting.front()?.1) <= remaining
            && self.waiting.front()?.1 <= self.general - self.general_used
        {
            (0, Pool::General)
        } else {
            return None;
        };
        let (key, bytes) = self.waiting.remove(position)?;
        match pool {
            Pool::General => self.general_used += bytes,
            Pool::Protected => self.protected_used += bytes,
        }
        self.active.insert(key.clone(), (pool, bytes));
        Some((key, bytes))
    }

    pub(super) fn release(&mut self, key: &CommandKey) {
        self.waiting.retain(|(waiting, _)| waiting != key);
        if let Some((pool, bytes)) = self.active.remove(key) {
            match pool {
                Pool::General => self.general_used -= bytes,
                Pool::Protected => self.protected_used -= bytes,
            }
        }
    }
}

#[cfg(test)]
#[path = "queue_tests.rs"]
mod tests;
