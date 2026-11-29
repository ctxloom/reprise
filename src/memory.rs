//! Gate 2 — the memory gate (memory architecture P2).
//!
//! The gate **reads this process's resident memory** and compares it to the
//! budget's hysteresis point, at three phase boundaries: during and at the end of
//! extraction (the per-wave guard), after inline, and before the near-tier join
//! (D92; each reading is reported in `stats.memory_gate_reads`). It only ever
//! flips one way. Under budget at every reading: trees stay resident, verify reads
//! them directly, ZERO new work — the common case pays nothing. Once over: `scan()`
//! spills trees (and sequence streams) to the scan-scoped pack ([`crate::pack`]),
//! near-tier verify materializes pairs through the LRU, and [`release_freed`]
//! returns the freed pages to the OS so the spill lowers the RSS a cgroup kills on.
//!
//! One boundary is not enough: the extraction boundary sees 38% of redis's peak and
//! 52% of fs's (D92); the rest lands in inline and the near-tier join.
//!
//! **The gate does not predict residency; it measures it.** It used to estimate
//! from unit/token counts through a pinned phase-max model. That model was
//! measured wrong in *both* directions — across eight corpora it under-predicted
//! actual peak every time (0.18x-0.97x, and the 15% hysteresis covered the gap on
//! only one of them), while at `drivers/` scale it over-predicted 26 GB against a
//! 9.2 GB actual. A single per-node constant set cannot be both, so re-fitting
//! only relocates the error. The dangerous direction was under-prediction: the
//! gate staying shut when it must open is an OOM, and the containerised-CI case
//! ([`effective_ram`]) is exactly where `reprise check` runs.
//!
//! Its own test could not have caught this — it asserted "never under-predicts"
//! against the two corpora the constants were fit to.
//!
//! The reading was already the real decision before this: `scan()`'s per-wave
//! guard spilled on measured RSS and then OVERWROTE the model's verdict with what
//! actually happened. [`over_budget`] is now that one rule, used by both.
//!
//! **Invariant: the gate changes performance, never output** — pinned by
//! tests/memory_gate.rs and tests/characterization.rs on both sides. This is what
//! makes a reactive, non-deterministic decision admissible: identity constrains
//! the paths, not the timing.

use crate::config::{Config, MemoryCfg};

/// Hysteresis headroom (P2): the gate trips at 85% of budget, not at 100%.
///
/// With the decision now a *reading* rather than a prediction, this covers the
/// residency that lands between two reads — a wave's worth of trees, the pack
/// and spill buffers, the verify LRU, the grouped report, tree-sitter parser
/// scratch, and allocator fragmentation (jemalloc). It is headroom against
/// latency, not a fudge factor absorbing a modelling error.
///
/// It was 0.70 to absorb "the estimator's known undercounts". That framing
/// outlived two rewrites and was wrong both times — first because the index was
/// already fused into the per-token constant, then because the residual it was
/// sized against varied 5x by corpus. Neither problem exists once the number is
/// measured instead of modelled.
pub const TRIP_FRACTION: f64 = 0.85;

/// The Gate-2 outcome, surfaced verbatim into `Stats::memory_*` so
/// measurements can confirm which path ran.
#[derive(Debug, Clone, Copy)]
pub struct GateDecision {
    pub budget_bytes: u64,
    pub over: bool,
}

/// Where in the scan a gate reading was taken (D92). The gate is read at more than
/// one boundary because the extraction boundary sees well under half the peak:
/// measured, 259 of 681 MB at redis and 903 of 1732 MB at fs arrive before it, the
/// rest in inline and the near-tier join.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum GateBoundary {
    /// Every plain unit's tree exists; nothing has spilled unless the per-wave
    /// guard engaged during extraction.
    Extraction,
    /// After inline: the variants exist, the spliced trees are gone.
    PostInline,
    /// After the exact tiers, before the near tier builds its landmark index and
    /// join — the largest transient of a scan.
    PreJoin,
}

/// One gate reading: the RSS it saw, and whether the gate was over budget once it
/// had read. `tripped` stays true at every later boundary — the gate never
/// un-spills.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub struct GateRead {
    pub boundary: GateBoundary,
    pub rss_bytes: u64,
    pub tripped: bool,
}

/// Whether `bytes` trips the gate against `budget`. A zero/absurd budget fails
/// safe: everything trips.
pub fn trips(bytes: u64, budget: u64) -> bool {
    bytes as f64 >= TRIP_FRACTION * budget as f64
}

/// **The one spill rule.** An explicit `force_gate` override if present,
/// otherwise this process's measured resident memory against the budget's
/// hysteresis point.
///
/// Both callers are this function: `scan()`'s per-wave reactive guard
/// (`ScanSpill::should_engage`) and the post-extraction gate ([`decide`]). They
/// used to differ — the guard read RSS, the gate consulted a token-count model —
/// which meant the two could disagree about the same process at the same instant,
/// and the gate's answer was discarded and overwritten by the guard's anyway.
///
/// A reading that cannot be taken (non-Linux) is treated as under budget: the
/// gate exists to bound a peak it can observe, and fabricating a number to gate
/// on is how the deleted model got here.
pub fn over_budget(force: Option<bool>, budget_bytes: u64) -> bool {
    match force {
        Some(forced) => forced,
        None => current_rss_bytes()
            .map(|rss| trips(rss, budget_bytes))
            .unwrap_or(false),
    }
}

/// Smallest verify tree LRU we will ever hand out: below this, a single verify
/// pair does not fit comfortably and *every* pair thrashes. Load-bearing floor.
const TREE_LRU_FLOOR_BYTES: u64 = 64 << 20;

/// The verify tree LRU: the cache that serves reloads of spilled trees during
/// near-tier verify. **A 1/8 slice of the scan's budget.**
///
/// It used to be `(budget / 8).clamp(64 MiB, 1 GiB)` — and that **1 GiB ceiling
/// froze the cache for every budget at or above 8 GiB.** Give reprise 16 GiB or
/// 64 GiB and the cache was 1 GiB either way, so past that point the knob a user
/// reaches for (more memory) bought verify nothing at all.
///
/// The ceiling arrived with the original spill work carrying no comment and no
/// recorded reason; the surrounding comment justifies only the *floor*. The `/8`
/// is the actual policy and it is safe by construction — 12.5% of a budget
/// cannot exceed it — so the ceiling was a second, absolute limit quietly
/// cancelling a policy that already scaled.
///
/// Measured cost of that at `drivers/` on a 16 GiB budget: **643,310 LRU misses**
/// against 3,885,614 hits, each miss a disk read and a deserialize. An offline
/// simulation of the access trace (validated to within ~1% of that real miss
/// count) found the **clamp, not the access order**, to be the dominant term —
/// block-tiling the work was measured to be *worse than doing nothing*, because
/// the candidate graph is one giant component spanning ~87% of touched units.
pub fn tree_lru_bytes(budget_bytes: u64) -> u64 {
    (budget_bytes / 8).max(TREE_LRU_FLOOR_BYTES)
}

/// Floor for the raw-tree memo's bounded LRU (WP-D, raw-trees elimination,
/// session `woozy-uncut-comic`). MEASURED (`raw-trees-elimination.md` §3,
/// inherited from that design doc — not independently re-derived by this WP):
/// the miss curve is FLAT in LRU size — 32 MiB and 256 MiB land within 2 MiB
/// of the same peak on both fs and net (34.1 MiB vs 208.7 MiB "peak" at those
/// two budgets — giving it MORE than the flat point bought nothing). This is
/// a flat floor, not a fraction of `gate.budget_bytes`: unlike the verify-tree
/// LRU ([`tree_lru_bytes`]), scaling this with a bigger scan budget was
/// measured to add nothing, because splice locality (not budget) is what sets
/// the miss rate.
pub const RAW_TREE_MEMO_BYTES: u64 = 32 << 20;

/// The raw-tree memo's budget: unbounded under the gate (P2 — the common
/// case, residency stays under budget and pays nothing beyond the projection),
/// the measured flat floor over it. One flag, reused from the SAME
/// [`GateDecision`] already computed — never a second gate decision.
pub fn raw_tree_memo_bytes(gate: &GateDecision) -> Option<u64> {
    gate.over.then_some(RAW_TREE_MEMO_BYTES)
}

/// This process's peak resident set size — the high-water mark, `VmHWM`.
///
/// Reported, not gated on: the gate acts on CURRENT residency
/// ([`current_rss_bytes`], via [`over_budget`]), while this high-water mark says
/// where the peak actually landed once the scan is over. Both are emitted so a
/// run shows what the gate saw and what it got.
///
/// Until reprise could observe its own memory, every measurement bolted on an
/// external `wait4`/`ru_maxrss` harness — and a model nobody could check against
/// reality is how a 6.8 GB dev/prod allocator skew, a 3.3x-understated index row,
/// and a double-counted memory "hump" all survived. The gate's own model was the
/// last of those; it is gone, for the same reason.
///
/// Linux only (`/proc/self/status`): `None` elsewhere, and the stat then reports
/// 0 rather than a fabricated figure.
pub fn peak_rss_bytes() -> Option<u64> {
    proc_status_bytes("VmHWM:")
}

/// This process's CURRENT resident set size (`VmRSS`) — a phase-boundary reading,
/// so a scan can attribute its peak (extraction vs the phases after it) instead
/// of reporting one scalar nobody can decompose.
pub fn current_rss_bytes() -> Option<u64> {
    proc_status_bytes("VmRSS:")
}

/// Give the pages freed memory occupies back to the OS, now and from here on.
///
/// Over the gate this is what makes a spill *count*. jemalloc keeps freed pages
/// resident as "dirty" for `dirty_decay_ms` (10 s) before returning them, so the
/// trees a spill frees stay in RSS — and RSS, not live bytes, is what a cgroup
/// OOM-kills on. Measured at redis (D92): forcing the spill moved the peak from 539
/// to only ~645 MB of RSS with the default decay, but to 375-417 MB with decay 0; at
/// the extraction boundary RSS read 259 MB against 152 MB live.
///
/// Mechanism: sets every arena's dirty and muzzy decay to 0, which purges what is
/// dirty now and makes later frees return their pages as they happen. (The direct
/// `arena.<i>.purge` mallctl takes no value, which `tikv_jemalloc_ctl::raw` cannot
/// express — jemalloc rejects its zero-length write with EPERM.) Idempotent; calling
/// it again purges anything left since.
///
/// Callers invoke it ONLY while the gate is over budget: a scan under budget never
/// calls it and keeps jemalloc's default decay, paying nothing. A no-op where
/// jemalloc is not compiled in (Windows, macOS). Where it is compiled in but is not
/// the global allocator (the library linked into another binary, unit tests), it
/// configures an allocator nothing allocates from — harmless.
pub fn release_freed() {
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        // New arenas (initialized lazily, per thread) inherit these defaults.
        // SAFETY: both are read-write `ssize_t` (`isize`) keys.
        for name in [
            &b"arenas.dirty_decay_ms\0"[..],
            &b"arenas.muzzy_decay_ms\0"[..],
        ] {
            let _ = unsafe { tikv_jemalloc_ctl::raw::write(name, 0isize) };
        }
        let Ok(narenas) = tikv_jemalloc_ctl::arenas::narenas::read() else {
            return;
        };
        for i in 0..narenas {
            for kind in ["dirty", "muzzy"] {
                let name = format!("arena.{i}.{kind}_decay_ms\0");
                // SAFETY: `arena.<i>.{dirty,muzzy}_decay_ms` is a read-write
                // `ssize_t`, and `isize` is `ssize_t` on every jemalloc target. An
                // arena index that was never initialized fails with EFAULT, which
                // leaves nothing to purge and is ignored.
                let _ = unsafe { tikv_jemalloc_ctl::raw::write(name.as_bytes(), 0isize) };
            }
        }
    }
}

/// `/proc/self/status` reports these in kB; the field is absent on non-Linux.
fn proc_status_bytes(key: &str) -> Option<u64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    status
        .lines()
        .find_map(|line| line.strip_prefix(key))
        .and_then(|rest| rest.split_whitespace().next()?.parse::<u64>().ok())
        .map(|kb| kb * 1024)
}

/// The scan's byte budget: pinned `budget_bytes` when set, else
/// `budget_fraction` of the RAM the process can actually use — which under a
/// container memory limit is the CGROUP's limit, not the host's RAM.
pub fn resolve_budget(cfg: &MemoryCfg) -> u64 {
    if let Some(bytes) = cfg.budget_bytes {
        return bytes;
    }
    let mut sys = sysinfo::System::new_with_specifics(
        sysinfo::RefreshKind::nothing()
            .with_memory(sysinfo::MemoryRefreshKind::nothing().with_ram()),
    );
    let ram = effective_ram(sys.total_memory(), our_cgroup_limit(&mut sys));
    (ram as f64 * cfg.budget_fraction) as u64
}

/// This process's own cgroup memory limit, if it is in a constrained cgroup.
///
/// Deliberately the PROCESS accessor, not `System::cgroup_limits()`: the latter
/// reads the ROOT cgroup (`/sys/fs/cgroup`), which on any normal host is
/// unlimited — it answers a question nobody asked. Only
/// `Process::cgroup_limits()` resolves `/proc/self/cgroup` to the cgroup this
/// process actually lives in, which is the one that will OOM-kill it. (sysinfo
/// handles v2 `memory.max` — including the `"max"` sentinel — and v1
/// `memory.limit_in_bytes`, walking up to the effective parent limit.)
fn our_cgroup_limit(sys: &mut sysinfo::System) -> Option<u64> {
    let pid = sysinfo::Pid::from_u32(std::process::id());
    sys.refresh_processes_specifics(
        sysinfo::ProcessesToUpdate::Some(&[pid]),
        true,
        sysinfo::ProcessRefreshKind::nothing(),
    );
    sys.process(pid)
        .and_then(|p| p.cgroup_limits())
        .map(|l| l.total_memory)
}

/// The RAM this process may actually use: the tighter of the host's RAM and any
/// cgroup memory limit.
///
/// The memory gate spills trees to avoid an OOM kill — and inside a container
/// the kill comes from the CGROUP, long before the host runs out. Budgeting from
/// host RAM there means the gate does not trip when it must: measured, a scan in
/// a 2 GiB cgroup resolved a 15.51 GiB budget (7.75x its real ceiling). This is
/// the containerised-CI case, which is exactly where `reprise check` runs.
///
/// A cgroup limit at or above host RAM carries no information (cgroup v2 spells
/// "unlimited" as a sentinel at least that large), and a zero/garbage limit must
/// never starve the budget to nothing — that would spill unconditionally on
/// every scan. Both degrade to host RAM.
fn effective_ram(host: u64, cgroup: Option<u64>) -> u64 {
    match cgroup {
        Some(limit) if limit > 0 && limit < host => limit,
        _ => host,
    }
}

/// The force override: `REPRISE_MEMORY_FORCE_GATE` env var (harness knob),
/// then `memory.force_gate` config. `Some(true)` = spill, `Some(false)` =
/// resident, `None` = decide on the measured reading.
///
/// `pub(crate)`: Step 2b's per-wave `ScanSpill` (`src/lib.rs`) reads this
/// once, up front, so its pressure flip can honor `force_gate = always` /
/// `never` exactly like `decide` does below, instead of re-parsing the same
/// env var / config key a second way.
pub(crate) fn force_override(cfg: &Config) -> Option<bool> {
    if let Ok(env) = std::env::var("REPRISE_MEMORY_FORCE_GATE")
        && let Some(f) = crate::config::ForceGate::parse(&env)
    {
        return f.forced();
    }
    cfg.memory.force_gate.forced()
}

/// Gate 2's extraction-boundary decision, where every tree exists and nothing has
/// spilled — so the reading [`over_budget`] takes is of exactly the residency the
/// gate is deciding about.
///
/// On `scan()`'s streaming path this decision is superseded by whether the
/// per-wave guard actually engaged, and the gate is read again after inline and
/// before the near-tier join (D92); it stands on its own only for the resident-out
/// path (`corpus_units_from`), which never spills.
pub fn decide(cfg: &Config) -> GateDecision {
    let budget_bytes = resolve_budget(&cfg.memory);
    GateDecision {
        budget_bytes,
        over: over_budget(force_override(cfg), budget_bytes),
    }
}

#[cfg(test)]
mod budget_tests {
    use super::*;

    /// The gate exists to spill trees and avoid OOM. Under a container memory
    /// limit — Docker `--memory`, a k8s pod limit, containerised CI, which is
    /// exactly where `reprise check` runs — the OOM comes from the CGROUP, not
    /// from the host running out of RAM. A budget computed from the host's RAM
    /// therefore does not trip when it must, and the runtime kills the scan.
    ///
    /// Measured before the fix: inside a 2 GiB cgroup, reprise resolved a
    /// 15.51 GiB budget — 7.75x the real limit.
    #[test]
    fn a_cgroup_limit_below_host_ram_is_what_bounds_the_budget() {
        let host = 31 << 30; // 31 GiB
        let cgroup = 2 << 30; // a 2 GiB container
        assert_eq!(effective_ram(host, Some(cgroup)), cgroup);
    }

    /// No cgroup, or an unlimited one, must leave today's behavior untouched —
    /// and a cgroup limit ABOVE host RAM is not a licence to over-budget: the
    /// host is still the real ceiling. cgroup v2 reports "max" for unlimited,
    /// which sysinfo surfaces as a value at or above host RAM.
    #[test]
    fn an_absent_or_unlimited_cgroup_falls_back_to_host_ram() {
        let host = 31 << 30;
        assert_eq!(effective_ram(host, None), host);
        assert_eq!(effective_ram(host, Some(u64::MAX)), host);
        assert_eq!(effective_ram(host, Some(64 << 30)), host);
    }

    /// A zero/garbage limit must never yield a zero budget — that would trip the
    /// gate on every scan, spilling unconditionally.
    #[test]
    fn a_zero_cgroup_limit_is_ignored_rather_than_starving_the_budget() {
        let host = 31 << 30;
        assert_eq!(effective_ram(host, Some(0)), host);
    }
}

#[cfg(test)]
mod spill_rule_tests {
    use super::*;

    /// There is exactly ONE spill rule, and both callers must be it: the
    /// per-wave reactive guard (`ScanSpill::should_engage`) and the
    /// post-extraction gate ([`decide`]). Before this, the wave guard read RSS
    /// while the gate consulted a token-count model, so the two could disagree
    /// about the same process at the same instant — and the gate's answer was
    /// then discarded and overwritten by the guard's anyway.
    #[test]
    fn an_explicit_force_outranks_the_reading_in_both_directions() {
        // `always` trips against a budget nothing could reach; `never` holds
        // under against a budget everything blows through. The reading is not
        // consulted in either case.
        assert!(over_budget(Some(true), u64::MAX));
        assert!(!over_budget(Some(false), 1));
    }

    /// A zero/garbage budget must fail SAFE — spill rather than pretend there is
    /// room. Mirrors [`trips`]'s own contract at the rule level.
    #[test]
    fn a_zero_budget_fails_safe_by_spilling() {
        assert!(over_budget(None, 0));
    }

    /// The `auto` path is a reading, not a prediction: an unreachable budget is
    /// under, and this asserts the reading is actually consulted rather than
    /// stubbed to a constant (a stub passes one of these two, never both).
    #[test]
    fn auto_compares_measured_rss_against_the_budget() {
        assert!(!over_budget(None, u64::MAX));
        assert!(
            over_budget(None, 1 << 20),
            "1 MiB budget must trip — this process's RSS is far above it"
        );
    }
}

#[cfg(test)]
mod peak_tests {
    use super::*;

    /// reprise could not observe its own memory. Every gate battery in this
    /// project bolted on an external `wait4`/`ru_maxrss` harness *purely because
    /// the tool cannot report its own peak* — and that missing feedback loop is
    /// why a 6.8 GB dev/prod allocator skew, a 3.3x-understated index row and a
    /// double-counted "hump" all survived unchallenged. Read the number.
    #[test]
    fn peak_rss_is_observable_and_nonzero() {
        let peak = peak_rss_bytes().expect("Linux exposes VmHWM in /proc/self/status");
        assert!(peak > 0, "peak RSS reported as zero");
    }

    /// Not a tautology: the peak must actually TRACK a real allocation. A stub
    /// returning a constant, or reading the wrong field, passes the non-zero test
    /// above and fails this one.
    #[test]
    fn peak_rss_rises_to_cover_a_large_allocation() {
        let before = peak_rss_bytes().unwrap();
        // Touch every page — an untouched Vec may never become resident.
        let mut hog: Vec<u8> = vec![0; 256 << 20];
        for i in (0..hog.len()).step_by(4096) {
            hog[i] = 1;
        }
        let after = peak_rss_bytes().unwrap();
        assert!(
            after >= before + (200 << 20),
            "peak did not track a 256 MiB resident allocation: {before} -> {after}"
        );
        drop(hog);
        // And it is a HIGH-WATER mark, not current RSS: after the free, RSS
        // collapses to a few MB while the peak must stay up at ~256 MiB. This is
        // the assertion that kills a `VmRSS:` typo, which would pass every other
        // check here.
        //
        // Deliberately NOT `later >= after`: the kernel reports
        // `max(stored_hiwater, current_rss)` and only refreshes `stored_hiwater`
        // at certain events, so successive reads can DIP slightly (measured: 488
        // KiB, 0.2%) once RSS falls away. VmHWM is therefore monotone in spirit
        // but not across arbitrary reads — and it can under-report a brief
        // transient spike by that margin.
        let later = peak_rss_bytes().unwrap();
        assert!(
            later >= before + (200 << 20),
            "peak collapsed toward current RSS after the free ({before} -> {later}) \
             — that is VmRSS, not the high-water mark"
        );
    }
}

#[cfg(test)]
mod lru_tests {
    use super::*;

    /// The verify tree LRU is the cache that serves reloads of spilled trees.
    /// It was `(budget / 8).clamp(64 MiB, 1 GiB)` — and that **1 GiB ceiling
    /// froze the cache size for every budget at or above 8 GiB.** Give reprise
    /// 16 GiB or 64 GiB and the cache stayed 1 GiB either way.
    ///
    /// Measured consequence at drivers/ on a 16 GiB budget: 643,310 LRU misses
    /// against 3,885,614 hits — each miss a disk read and a deserialize. An
    /// offline simulation (validated to within ~1% of that real miss count)
    /// found the CLAMP, not the access order, to be the dominant cost.
    ///
    /// The `/8` IS the policy: 12.5% of the budget, which scales safely by
    /// construction. The ceiling was a second, absolute limit that quietly
    /// cancelled it — with no comment, and no reason recorded.
    #[test]
    fn the_tree_lru_scales_with_the_budget_it_is_given() {
        let eight = tree_lru_bytes(8 << 30);
        let sixteen = tree_lru_bytes(16 << 30);
        let sixtyfour = tree_lru_bytes(64 << 30);
        assert!(
            sixteen > eight && sixtyfour > sixteen,
            "the LRU stopped growing with the budget: 8 GiB -> {eight}, \
             16 GiB -> {sixteen}, 64 GiB -> {sixtyfour}"
        );
        // And it stays the documented 1/8 slice rather than growing unbounded.
        assert_eq!(sixtyfour, (64u64 << 30) / 8);
    }

    /// The floor is load-bearing and must survive: a tiny budget must still
    /// leave a cache big enough that a verify pair fits comfortably, or every
    /// single pair thrashes.
    #[test]
    fn a_small_budget_still_gets_the_floor() {
        assert_eq!(tree_lru_bytes(64 << 20), 64 << 20);
        assert_eq!(tree_lru_bytes(0), 64 << 20);
    }

    /// The cache may never exceed the budget it is a slice of — that would be
    /// the LRU blowing the very ceiling the spill exists to respect.
    #[test]
    fn the_lru_never_exceeds_its_own_budget() {
        for gib in [1u64, 2, 8, 16, 64, 256] {
            let budget = gib << 30;
            assert!(
                tree_lru_bytes(budget) <= budget,
                "LRU exceeds the budget at {gib} GiB"
            );
        }
    }
}
