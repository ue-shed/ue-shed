//! Overlap slow Windows opens without adding header parsers, buffers or dictionaries.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use rayon::{ThreadPool, ThreadPoolBuilder};

use super::HEADER_RESULT_BUFFER;

/// Cached opens usually take tens of microseconds.
const SLOW_OPEN: Duration = Duration::from_millis(1);

/// A few millisecond-scale waits can dominate a chunk of otherwise cached files.
/// Sample only the reader's own opens, so the threshold scales down when a helper
/// takes half the chunk. One outlier never starts a pool.
fn should_overlap(slow: usize, total: usize) -> bool {
    slow >= 2 && slow >= total.div_ceil(4)
}

/// Only half the workers may request help. Each can have at most half of its current
/// chunk open ahead, all within the existing ordered window.
pub(super) struct Openers {
    helpers: usize,
    pool: OnceLock<Option<ThreadPool>>,
}

impl Openers {
    pub(super) fn new(workers: usize, packages: usize) -> Self {
        Self {
            helpers: if cfg!(windows) && packages > HEADER_RESULT_BUFFER {
                workers / 2
            } else {
                0
            },
            pool: OnceLock::new(),
        }
    }

    pub(super) fn worker(&self, index: usize) -> Worker<'_> {
        Worker {
            openers: (index < self.helpers).then_some(self),
            slow: false,
        }
    }

    fn pool(&self) -> Option<&ThreadPool> {
        self.pool
            .get_or_init(|| {
                ThreadPoolBuilder::new()
                    .num_threads(self.helpers)
                    .build()
                    .ok()
            })
            .as_ref()
    }
}

pub(super) struct Worker<'a> {
    openers: Option<&'a Openers>,
    slow: bool,
}

impl Worker<'_> {
    /// Measure opens alone. Slow parsing or one outlier must not start more I/O.
    /// The caller processes both halves in order on its own thread, even on open errors.
    pub(super) fn for_each<T: Send>(
        &mut self,
        entries: &[u32],
        stop: &AtomicBool,
        open: impl Fn(u32) -> T + Sync,
        mut process: impl FnMut(T),
    ) {
        let running = || !stop.load(Ordering::Relaxed);
        let open_next = |&entry: &u32| running().then(|| open(entry));
        let Some(openers) = self.openers else {
            entries.iter().map_while(open_next).for_each(process);
            return;
        };
        let mut read = |batch: &[u32]| {
            let mut slow = 0;
            for entry in batch {
                let start = Instant::now();
                let Some(item) = open_next(entry) else {
                    return false;
                };
                slow += usize::from(start.elapsed() >= SLOW_OPEN);
                process(item);
            }
            should_overlap(slow, batch.len())
        };
        if self.slow
            && entries.len() > 1
            && let Some(pool) = openers.pool()
        {
            let (first, second) = entries.split_at(entries.len().div_ceil(2));
            let mut ahead = Vec::with_capacity(second.len());
            self.slow = pool.in_place_scope(|scope| {
                scope.spawn(|_| ahead.extend(second.iter().map_while(open_next)));
                read(first)
            });
            ahead
                .into_iter()
                .take_while(|_| running())
                .for_each(process);
        } else {
            self.slow = read(entries);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one_helper() -> Openers {
        Openers {
            helpers: 1,
            pool: OnceLock::new(),
        }
    }

    #[test]
    fn mixed_opens_start_and_sustain_overlap_but_isolated_stalls_do_not() {
        assert!(!should_overlap(3, 16));
        assert!(should_overlap(4, 16));
        assert!(should_overlap(8, 16));
        assert!(should_overlap(2, 8));
        assert!(!should_overlap(1, 8));
        assert!(!should_overlap(1, 4));
    }

    #[test]
    fn small_scans_and_unassisted_workers_never_create_a_pool() {
        let small = Openers::new(32, HEADER_RESULT_BUFFER);
        assert!(small.worker(0).openers.is_none());
        let openers = one_helper();
        assert!(openers.worker(1).openers.is_none());
        let mut worker = openers.worker(0);
        worker.for_each(&[1, 2, 3, 4], &AtomicBool::new(false), |n| n, |_| {});
        assert!(openers.pool.get().is_none());
    }

    #[test]
    fn overlapping_opens_deliver_errors_and_odd_chunks_in_order_on_the_reader() {
        let openers = one_helper();
        let reader = std::thread::current().id();
        let mut worker = openers.worker(0);
        worker.slow = true;
        let mut seen = Vec::new();
        worker.for_each(
            &[0, 1, 2, 3, 4],
            &AtomicBool::new(false),
            |n| {
                assert_eq!(std::thread::current().id() == reader, n < 3);
                if n == 3 { Err(n) } else { Ok(n) }
            },
            |item| {
                assert_eq!(std::thread::current().id(), reader);
                seen.push(item);
            },
        );
        assert_eq!(seen, [Ok(0), Ok(1), Ok(2), Err(3), Ok(4)]);
    }

    #[test]
    fn stopping_before_delivery_drops_prefetched_files_without_reading_them() {
        let openers = one_helper();
        let mut worker = openers.worker(0);
        worker.slow = true;
        let stop = AtomicBool::new(false);
        let (ready, opened) = std::sync::mpsc::channel();
        let mut seen = Vec::new();
        worker.for_each(
            &[0, 1],
            &stop,
            |n| {
                if n == 1 {
                    ready.send(()).expect("reader waiting");
                }
                n
            },
            |n| {
                opened
                    .recv_timeout(Duration::from_secs(5))
                    .expect("second file opened");
                seen.push(n);
                stop.store(true, Ordering::Relaxed);
            },
        );
        assert_eq!(seen, [0]);
    }

    #[test]
    fn unavailable_helpers_fall_back_to_direct_opens() {
        let openers = one_helper();
        openers.pool.get_or_init(|| None);
        let mut worker = openers.worker(0);
        worker.slow = true;
        let mut seen = Vec::new();
        worker.for_each(&[1, 2, 3], &AtomicBool::new(false), |n| n, |n| seen.push(n));
        assert_eq!(seen, [1, 2, 3]);
    }
}
