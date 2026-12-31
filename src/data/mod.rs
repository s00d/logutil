//! The data: `open` opens the input, `load` parses it in threads and follows it, `store` puts records and counters
//! together in the main thread, `view` selects and counts by conditions.

pub mod batch;
pub mod chunks;
pub mod condition;
pub mod file;
pub mod follow;
pub mod keys;
pub mod load;
pub mod names;
pub mod open;
pub mod row;
pub mod stats;
pub mod store;
pub mod view;

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};

pub fn threads() -> usize {
    std::thread::available_parallelism().map_or(4, |n| n.get())
}

/// Divides work between threads: each takes the next number as soon as it finishes the previous one. A single number
/// needs no threads.
pub fn parallel<T: Send>(
    tasks: usize,
    work: impl Fn(&mut dyn Iterator<Item = usize>) -> T + Sync,
) -> Vec<T> {
    let next = AtomicUsize::new(0);
    let run = || {
        work(&mut std::iter::from_fn(|| {
            Some(next.fetch_add(1, Ordering::Relaxed)).filter(|number| *number < tasks)
        }))
    };
    match threads().min(tasks) {
        0 => Vec::new(),
        1 => vec![run()],
        count => std::thread::scope(|scope| {
            let workers: Vec<_> = (0..count).map(|_| scope.spawn(run)).collect();
            workers
                .into_iter()
                .map(|worker| {
                    worker
                        .join()
                        .unwrap_or_else(|e| std::panic::resume_unwind(e))
                })
                .collect()
        }),
    }
}

/// Parts come from the threads in any order and are given out by number.
pub struct InOrder<T> {
    next: u64,
    waiting: BTreeMap<u64, T>,
}

impl<T> Default for InOrder<T> {
    fn default() -> Self {
        InOrder {
            next: 0,
            waiting: BTreeMap::new(),
        }
    }
}

impl<T> InOrder<T> {
    pub fn put(&mut self, number: u64, value: T) {
        self.waiting.insert(number, value);
    }

    pub fn take(&mut self) -> Option<T> {
        let value = self.waiting.remove(&self.next)?;
        self.next += 1;
        Some(value)
    }
}
