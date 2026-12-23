// SPDX-License-Identifier: AGPL-3.0-only
//! A counting global allocator for tests that code does not allocate.
//!
//! ```ignore
//! #[global_allocator]
//! static ALLOCATOR: quorum_test_alloc::CountingAllocator = quorum_test_alloc::CountingAllocator;
//!
//! let (result, allocations) = quorum_test_alloc::count(|| hot_path(&input, &mut output));
//! assert_eq!(allocations, 0);
//! ```
//!
//! The count is per thread, so parallel tests do not charge each other; the counted work must
//! run on the test's thread.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

thread_local! {
    // `const` initialisation and no destructor, so access never allocates inside the allocator.
    static COUNT: Cell<u64> = const { Cell::new(0) };
}

fn bump() {
    // A thread being torn down may have no slot.
    let _ = COUNT.try_with(|count| count.set(count.get().wrapping_add(1)));
}

/// Forwards to the system allocator and counts requests for memory.
#[derive(Debug, Clone, Copy)]
pub struct CountingAllocator;

// SAFETY: every method forwards its arguments unchanged to `System`, which upholds the
// `GlobalAlloc` contract; the only addition is incrementing a thread-local counter, which neither
// allocates nor touches the memory handed out.
unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        bump();
        // SAFETY: the caller upholds `alloc`'s contract for `layout`; it is passed on unchanged.
        unsafe { System.alloc(layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        bump();
        // SAFETY: as in `alloc`.
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        bump();
        // SAFETY: `ptr` and `layout` come from the caller, who owns that contract, unchanged.
        unsafe { System.realloc(ptr, layout, new_size) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: `ptr` was obtained from this allocator with `layout`; `System` allocated it.
        unsafe { System.dealloc(ptr, layout) }
    }
}

/// Allocations of the current thread since it started.
#[must_use]
pub fn allocations() -> u64 {
    COUNT.try_with(Cell::get).unwrap_or(0)
}

/// Runs `work` and returns its result and the allocations made, `realloc` included.
pub fn count<R>(work: impl FnOnce() -> R) -> (R, u64) {
    let before = allocations();
    let result = work();
    (result, allocations().wrapping_sub(before))
}
