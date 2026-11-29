//! `memory::release_freed` must actually hand freed pages back to the OS (D92).
//!
//! Its own integration binary, with jemalloc as THIS binary's global allocator —
//! the condition the shipped `reprise` binary runs under (`src/main.rs`) — and so
//! that no concurrent test moves this process's RSS under the assertions.
#![cfg(target_os = "linux")]

#[global_allocator]
static GLOBAL: tikv_jemallocator::Jemalloc = tikv_jemallocator::Jemalloc;

use reprise::memory;

/// Without the release, jemalloc keeps freed pages resident for its decay window
/// (10 s), so RSS — what a cgroup OOM-kills on — does not drop when a spill frees
/// trees. Measured at redis: the forced spill barely moved the peak until the
/// freed pages were returned. Small allocations, like the `NormNode`s a spill
/// frees, not one big Vec (which jemalloc would unmap on free regardless).
#[test]
fn release_freed_returns_freed_small_allocations_to_the_os() {
    let before = memory::current_rss_bytes().expect("Linux exposes VmRSS");
    let mut nodes: Vec<Box<[u8; 96]>> = Vec::with_capacity(3 << 20);
    for i in 0..(3usize << 20) {
        let mut b = Box::new([0u8; 96]);
        b[i % 96] = 1; // touch the page
        nodes.push(b);
    }
    let held = memory::current_rss_bytes().unwrap();
    assert!(
        held > before + (250 << 20),
        "the allocation did not become resident"
    );
    drop(nodes);
    let freed = memory::current_rss_bytes().unwrap();
    memory::release_freed();
    let released = memory::current_rss_bytes().unwrap();
    assert!(
        released + (150 << 20) < freed,
        "release_freed did not return freed pages: rss {} MB after free, {} MB after release",
        freed >> 20,
        released >> 20
    );
    // Idempotent: a second call with nothing left to purge is harmless.
    memory::release_freed();
}
