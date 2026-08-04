//! Gate 2 reads memory; it does not model it.
//!
//! These live in their own integration binary ON PURPOSE — two distinct pieces
//! of process-global state make it mandatory:
//!
//!   * **RSS.** `memory_gate.rs` runs real scans in parallel threads of one
//!     process, moving hundreds of MB under any assertion about current RSS.
//!   * **`REPRISE_MEMORY_FORCE_GATE`.** That file's force-override test sets and
//!     clears the env var, and `decide` consults it — so a concurrent `decide`
//!     reports over regardless of its budget.
//!
//! Both were observed, not anticipated: each broke one of these tests when they
//! lived next door.

use reprise::config::Config;
use reprise::memory;

#[test]
fn the_gate_decides_from_measured_rss_not_a_model() {
    // The gate no longer predicts residency — it reads it. A budget far below
    // this process's real RSS must trip; a budget far above must not.
    //
    // This replaces a pinned phase-max model whose constants were fit to two
    // corpora (fs, net) and which, measured across eight others, UNDER-predicted
    // actual peak on every one of them (0.18x-0.97x) while OVER-predicting at
    // drivers scale (26 GB est vs 9.2 GB actual). A model wrong in both
    // directions cannot be re-fit; a reading cannot be wrong about itself.
    let mut cfg = Config::default();

    cfg.memory.budget_bytes = Some(1 << 20); // 1 MiB — below any real process RSS
    assert!(
        memory::decide(&cfg).over,
        "a budget below actual RSS must trip the gate"
    );

    cfg.memory.budget_bytes = Some(1 << 60); // ~1 EiB — unreachable
    assert!(
        !memory::decide(&cfg).over,
        "a budget far above actual RSS must not trip the gate"
    );
}

#[test]
fn the_gate_reacts_to_a_real_allocation_rather_than_a_model_of_one() {
    // THE property the deleted estimator could not have, and the reason it was
    // deleted: the decision must MOVE when real memory is consumed. Nothing
    // about the corpus changes here — no units, no tokens, no config — only the
    // process's actual residency. A decision derived from token counts cannot
    // see this at all, and a stub returning a constant fails it too.
    let rss = memory::current_rss_bytes().expect("Linux exposes VmRSS");

    // A budget whose trip point sits ~256 MiB above current RSS: not over yet.
    let headroom = 256u64 << 20;
    let mut cfg = Config::default();
    cfg.memory.budget_bytes = Some(((rss + headroom) as f64 / memory::TRIP_FRACTION) as u64);
    assert!(
        !memory::decide(&cfg).over,
        "gate tripped before the allocation that is supposed to trip it"
    );

    // Consume past the trip point for real — touch every page, since an
    // untouched Vec may never become resident.
    let mut hog: Vec<u8> = vec![0; 512 << 20];
    for i in (0..hog.len()).step_by(4096) {
        hog[i] = 1;
    }
    assert!(
        memory::decide(&cfg).over,
        "the gate did not react to a real 512 MiB resident allocation — it is not \
         reading memory"
    );
    drop(hog);
}
