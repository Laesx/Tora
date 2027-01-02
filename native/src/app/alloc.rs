//! Counts what Tora itself has allocated, for Settings → Diagnostics.
//!
//! On the Mac, big blocks (decoded pictures, files being read) come straight from the system and go back to it
//! the moment they are freed. macOS's own allocator keeps what was freed in the app's footprint: browsing a few
//! hundred covers left more than half of it empty, and `malloc_zone_pressure_relief` gives nothing back.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

static LIVE: AtomicUsize = AtomicUsize::new(0);

/// Bytes allocated right now. The database and the system's libraries have their own ways.
pub fn live() -> usize {
    LIVE.load(Relaxed)
}

/// What `make` keeps allocated. Other threads add a little noise.
pub fn cost<T>(make: impl FnOnce() -> T) -> usize {
    let before = live();
    let made = make();
    let after = live();
    drop(made);
    after.saturating_sub(before)
}

pub struct Allocator;

#[cfg(target_os = "macos")]
use mac::Blocks;
#[cfg(not(target_os = "macos"))]
use System as Blocks;

// SAFETY: everything is passed on as it is.
unsafe impl GlobalAlloc for Allocator {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        LIVE.fetch_add(l.size(), Relaxed);
        Blocks.alloc(l)
    }

    unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
        LIVE.fetch_add(l.size(), Relaxed);
        Blocks.alloc_zeroed(l)
    }

    unsafe fn dealloc(&self, block: *mut u8, l: Layout) {
        LIVE.fetch_sub(l.size(), Relaxed);
        Blocks.dealloc(block, l)
    }

    unsafe fn realloc(&self, block: *mut u8, l: Layout, size: usize) -> *mut u8 {
        LIVE.fetch_add(size, Relaxed);
        LIVE.fetch_sub(l.size(), Relaxed);
        Blocks.realloc(block, l, size)
    }
}

#[cfg(target_os = "macos")]
mod mac {
    use std::alloc::{GlobalAlloc, Layout, System};
    use std::ptr::null_mut;

    /// From here on. Smaller blocks are many and short-lived: asking the system for each would be slow.
    const BIG: usize = 128 * 1024;
    /// The smallest page size of any Mac: what the system promises about a block's address
    const PAGE: usize = 4096;

    pub struct Blocks;

    fn big(size: usize, align: usize) -> bool {
        size >= BIG && align <= PAGE
    }

    /// Zeroed, as the system hands it out.
    unsafe fn map(size: usize) -> *mut u8 {
        let (access, kind) = (libc::PROT_READ | libc::PROT_WRITE, libc::MAP_PRIVATE | libc::MAP_ANON);
        match libc::mmap(null_mut(), size, access, kind, -1, 0) {
            libc::MAP_FAILED => null_mut(),
            block => block.cast(),
        }
    }

    // SAFETY: `big` depends only on the layout, so a block is always freed the way it was allocated.
    unsafe impl GlobalAlloc for Blocks {
        unsafe fn alloc(&self, l: Layout) -> *mut u8 {
            if big(l.size(), l.align()) { map(l.size()) } else { System.alloc(l) }
        }

        unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
            if big(l.size(), l.align()) { map(l.size()) } else { System.alloc_zeroed(l) }
        }

        unsafe fn dealloc(&self, block: *mut u8, l: Layout) {
            if big(l.size(), l.align()) {
                libc::munmap(block.cast(), l.size());
            } else {
                System.dealloc(block, l)
            }
        }

        unsafe fn realloc(&self, block: *mut u8, l: Layout, size: usize) -> *mut u8 {
            if !big(l.size(), l.align()) && !big(size, l.align()) {
                return System.realloc(block, l, size);
            }
            let to = Layout::from_size_align_unchecked(size, l.align());
            let new = self.alloc(to);
            if !new.is_null() {
                std::ptr::copy_nonoverlapping(block, new, l.size().min(size));
                self.dealloc(block, l);
            }
            new
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_what_is_kept() {
        let bytes = cost(|| vec![1u8; 50 << 20]);
        // Other tests allocate at the same time
        assert!((45 << 20..90 << 20).contains(&bytes), "{bytes}");
    }

    /// The tests run on it too.
    #[test]
    fn a_block_keeps_its_content_growing_and_shrinking_past_the_limit() {
        let mut v: Vec<u32> = Vec::new();
        for i in 0..200_000 {
            v.push(i);
        }
        v.truncate(1000);
        v.shrink_to_fit();
        v.extend(1000..90_000);
        assert!(v.iter().copied().eq(0..90_000));
        assert!(vec![0u8; 3 << 20].iter().all(|b| *b == 0));
    }
}
