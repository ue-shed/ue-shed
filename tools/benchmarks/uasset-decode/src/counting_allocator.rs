//! Counts heap allocations for the measurements.
//!
//! GlobalAlloc requires unsafe forwarding. This is the only unsafe module; each call delegates
//! the caller's unchanged pointer/layout contract to System and records successful allocations.
#![allow(unsafe_code)]

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

pub struct CountingAllocator;

static COUNT: AtomicU64 = AtomicU64::new(0);
static BYTES: AtomicU64 = AtomicU64::new(0);
static LIVE: AtomicU64 = AtomicU64::new(0);
static PEAK: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Copy)]
pub struct Snapshot {
    count: u64,
    bytes: u64,
    live: u64,
}

#[derive(Default)]
pub struct Measurement {
    pub count: u64,
    pub bytes: u64,
    pub peak: u64,
}

pub fn start() -> Snapshot {
    let live = LIVE.load(Relaxed);
    PEAK.store(live, Relaxed);
    Snapshot {
        count: COUNT.load(Relaxed),
        bytes: BYTES.load(Relaxed),
        live,
    }
}

pub fn finish(start: Snapshot) -> Measurement {
    Measurement {
        count: COUNT.load(Relaxed) - start.count,
        bytes: BYTES.load(Relaxed) - start.bytes,
        peak: PEAK.load(Relaxed).saturating_sub(start.live),
    }
}

fn allocated(size: usize) {
    COUNT.fetch_add(1, Relaxed);
    BYTES.fetch_add(size as u64, Relaxed);
    let live = LIVE.fetch_add(size as u64, Relaxed) + size as u64;
    PEAK.fetch_max(live, Relaxed);
}

unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: GlobalAlloc's caller supplies a valid allocation layout.
        let pointer = unsafe { System.alloc(layout) };
        if !pointer.is_null() {
            allocated(layout.size());
        }
        pointer
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        // SAFETY: The original allocation layout is forwarded unchanged.
        let pointer = unsafe { System.alloc_zeroed(layout) };
        if !pointer.is_null() {
            allocated(layout.size());
        }
        pointer
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        // SAFETY: The caller supplies System's live pointer and its original layout.
        unsafe { System.dealloc(pointer, layout) };
        LIVE.fetch_sub(layout.size() as u64, Relaxed);
    }

    unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        // SAFETY: The pointer, old layout, and new size retain the caller's contract.
        let replacement = unsafe { System.realloc(pointer, layout, new_size) };
        if !replacement.is_null() {
            LIVE.fetch_sub(layout.size() as u64, Relaxed);
            // A successful realloc counts once, with its full requested new size.
            allocated(new_size);
        }
        replacement
    }
}
