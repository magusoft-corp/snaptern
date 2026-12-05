//! Global allocator that maps large blocks straight from the OS and unmaps them on free.
//!
//! Screenshots are big: one Retina screen is a 24 MB RGBA buffer, a capture passes through
//! several of them, and one OCR pass allocates hundreds of MB of feature maps. macOS
//! libmalloc keeps every freed large block cached and counted in the process footprint for
//! the life of the process (`malloc_zone_pressure_relief` does not return it), so a few
//! captures left the app at hundreds of MB that held no data.
//!
//! Blocks of 1 MiB and more go to `mmap`/`munmap`; smaller ones stay with the system
//! allocator. Faulting in fresh pages costs about 0.8 ms more per 24 MB than reusing a cached
//! block, which is small next to the work done on a buffer that size. Keeping freed blocks
//! for reuse in a small timed cache was tried and held more memory during bursts of captures
//! than it saved in time.
//!
//! Windows needs none of this: its heap already maps and frees blocks above 512 KiB
//! directly.

use std::alloc::{GlobalAlloc, Layout, System};

pub struct Allocator;

/// Below this the system allocator's own caches are worth keeping.
const LARGE: usize = 1 << 20;
/// `mmap` returns page-aligned memory; every supported platform has pages of at least 4 KiB.
const MAP_ALIGN: usize = 4096;

fn mapped(layout: Layout) -> bool {
    layout.size() >= LARGE && layout.align() <= MAP_ALIGN
}

// SAFETY: large blocks come from `mmap` and go back to `munmap` with the same length, which
// `GlobalAlloc` guarantees by passing the allocation's own layout to `dealloc` and `realloc`.
unsafe impl GlobalAlloc for Allocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if mapped(layout) {
            map(layout.size())
        } else {
            unsafe { System.alloc(layout) }
        }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        if mapped(layout) {
            // Fresh anonymous pages are already zero.
            map(layout.size())
        } else {
            unsafe { System.alloc_zeroed(layout) }
        }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        if mapped(layout) {
            // SAFETY: `ptr` is a mapping of `layout.size()` bytes made by `map`.
            unsafe { libc::munmap(ptr.cast(), layout.size()) };
        } else {
            unsafe { System.dealloc(ptr, layout) }
        }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let new = unsafe { Layout::from_size_align_unchecked(new_size, layout.align()) };
        if !mapped(layout) && !mapped(new) {
            return unsafe { System.realloc(ptr, layout, new_size) };
        }
        let out = unsafe { self.alloc(new) };
        if !out.is_null() {
            unsafe {
                std::ptr::copy_nonoverlapping(ptr, out, layout.size().min(new_size));
                self.dealloc(ptr, layout);
            }
        }
        out
    }
}

fn map(size: usize) -> *mut u8 {
    // SAFETY: an anonymous private mapping with no address hint has no preconditions.
    let ptr = unsafe {
        libc::mmap(
            std::ptr::null_mut(),
            size,
            libc::PROT_READ | libc::PROT_WRITE,
            libc::MAP_PRIVATE | libc::MAP_ANON,
            -1,
            0,
        )
    };
    if ptr == libc::MAP_FAILED {
        std::ptr::null_mut()
    } else {
        ptr.cast()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn large_blocks_round_trip_grow_and_shrink() {
        let a = Allocator;
        let layout = Layout::from_size_align(LARGE * 3 + 5, 64).unwrap();
        unsafe {
            let p = a.alloc(layout);
            for i in 0..layout.size() {
                *p.add(i) = i as u8;
            }
            let q = a.realloc(p, layout, LARGE * 5);
            assert!((0..layout.size()).all(|i| *q.add(i) == i as u8));
            let r = a.realloc(q, Layout::from_size_align(LARGE * 5, 64).unwrap(), 10);
            assert!((0..10).all(|i| *r.add(i) == i as u8));
            a.dealloc(r, Layout::from_size_align(10, 64).unwrap());
        }
    }

    #[test]
    fn zeroed_large_blocks_are_zero() {
        let a = Allocator;
        let layout = Layout::from_size_align(LARGE * 2, 8).unwrap();
        unsafe {
            let z = a.alloc_zeroed(layout);
            assert!((0..layout.size()).all(|i| *z.add(i) == 0));
            a.dealloc(z, layout);
        }
    }
}
