//! Gate 2 (memory architecture P2): the post-extraction memory reading, the
//! `[memory]` config knob, the force override, and the end-to-end invariant —
//! **the gate changes performance, never output**.

use reprise::config::Config;
use reprise::memory;
use std::path::PathBuf;

fn wild_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("benches/wild")
}

// Every assertion about what `memory::decide` READS lives in
// tests/memory_gate_reading.rs, which owns its own process. Two kinds of
// process-global state make that mandatory: RSS (the scan tests below allocate
// hundreds of MB in parallel threads) and REPRISE_MEMORY_FORCE_GATE (set and
// cleared by the force-override test below, which would make any concurrent
// `decide` call report over regardless of its budget).

#[test]
fn trip_point_has_hysteresis_headroom() {
    // Trips at TRIP_FRACTION of budget, not at 100%: headroom for the residency
    // that lands between two reads.
    let budget = 1_000_000u64;
    let below = (budget as f64 * memory::TRIP_FRACTION) as u64 - 1;
    let at = (budget as f64 * memory::TRIP_FRACTION) as u64 + 1;
    assert!(!memory::trips(below, budget));
    assert!(memory::trips(at, budget));
    assert!(memory::trips(budget + 1, budget));
    // A zero budget (misconfiguration) fails safe: everything trips.
    assert!(memory::trips(1, 0));
}

#[test]
fn budget_resolves_pinned_bytes_over_fraction() {
    let mut cfg = Config::default();
    cfg.memory.budget_bytes = Some(123_456_789);
    assert_eq!(
        memory::resolve_budget(&cfg.memory),
        123_456_789,
        "explicit budget_bytes must win over the RAM fraction"
    );
    // Default path: a fraction of detected system RAM — positive on any
    // machine this suite runs on.
    let auto = memory::resolve_budget(&Config::default().memory);
    assert!(auto > 0, "RAM-derived default budget must be positive");
}

#[test]
fn force_gate_overrides_the_reading_config_then_env() {
    // An idle process never trips a real budget; force_gate = "always" must trip
    // it anyway (the CI/dev knob for exercising the spill path), and "never" must
    // hold it under even against a 1-byte budget that measured RSS blows through.
    // The env check lives in the SAME test because env vars are process-global —
    // a parallel test setting REPRISE_MEMORY_FORCE_GATE would race the config
    // assertions.
    let mut cfg = Config::default();
    cfg.memory.force_gate = reprise::config::ForceGate::Always;
    cfg.memory.budget_bytes = Some(1 << 60); // unreachable; "always" wins anyway
    assert!(memory::decide(&cfg).over);

    cfg.memory.force_gate = reprise::config::ForceGate::Never;
    cfg.memory.budget_bytes = Some(1); // absurdly over budget; "never" wins anyway
    assert!(!memory::decide(&cfg).over);

    cfg.memory.force_gate = reprise::config::ForceGate::Auto;
    assert!(
        memory::decide(&cfg).over,
        "auto with a 1-byte budget must trip"
    );

    // REPRISE_MEMORY_FORCE_GATE outranks config — the identity harness forces
    // the spill path on a release binary without editing any config file.
    let plain = Config::default(); // force_gate = "auto", real budget
    unsafe { std::env::set_var("REPRISE_MEMORY_FORCE_GATE", "always") };
    let over = memory::decide(&plain).over;
    unsafe { std::env::remove_var("REPRISE_MEMORY_FORCE_GATE") };
    assert!(over, "env override must force the gate on");
}

#[test]
fn digests_exist_exactly_when_the_gate_is_over() {
    // The approved lazy-digest semantics (P2: "under budget → today's path,
    // zero new work"): `corpus_units` computes the fused digests ONLY over the
    // gate — under it the vector is empty and every consumer walks the
    // resident trees exactly as before the drop-trees work. This is also the
    // Tier-2 join contract: digests exist exactly when a gate is over.
    let root = wild_root();
    let mut under = Config::default();
    under.cache.mode = reprise::config::CacheMode::Off;
    let corpus = reprise::corpus_units(&root, &under).expect("under-gate corpus");
    assert!(
        !corpus.gate.over,
        "wild fixtures must not trip a real budget"
    );
    assert!(
        corpus.digests.is_empty(),
        "under-gate corpus_units must not compute digests (zero new work)"
    );

    let mut over = Config::default();
    over.cache.mode = reprise::config::CacheMode::Off;
    over.memory.force_gate = reprise::config::ForceGate::Always;
    let corpus = reprise::corpus_units(&root, &over).expect("over-gate corpus");
    assert!(corpus.gate.over);
    assert_eq!(
        corpus.digests.len(),
        corpus.units.len(),
        "over-gate digests must be index-aligned with units"
    );
    // Trees are still resident at the corpus_units boundary either way —
    // spilling is scan()'s business, strictly after this returns.
    assert!(corpus.units.iter().all(|u| u.tree.resident().is_some()));
}

#[test]
fn forced_gate_scan_spills_and_reports_it() {
    // End-to-end over-gate scan of a real fixture corpus: the gate must be
    // observable in stats (which path ran, how much spilled) — measurements
    // need a live number, not an assumption.
    let mut cfg = Config::default();
    cfg.cache.mode = reprise::config::CacheMode::Off;
    cfg.memory.force_gate = reprise::config::ForceGate::Always;
    let report = reprise::scan(&wild_root(), &cfg).expect("forced-over-gate scan");
    let s = &report.stats;
    assert!(s.memory_gate_tripped, "forced gate must report as tripped");
    assert!(
        s.memory_spilled_trees > 0,
        "over-gate scan must spill trees to the pack"
    );
    assert!(
        s.memory_pack_bytes > 0,
        "spilled trees must occupy pack bytes"
    );
    assert!(s.memory_budget_bytes > 0);
    // Every boundary the gate reads at is reported, in scan order, with the RSS it
    // acted on (D92) — the extraction boundary alone sees under half the peak.
    use reprise::memory::GateBoundary;
    let boundaries: Vec<GateBoundary> = s.memory_gate_reads.iter().map(|r| r.boundary).collect();
    assert_eq!(
        boundaries,
        [
            GateBoundary::Extraction,
            GateBoundary::PostInline,
            GateBoundary::PreJoin
        ],
        "the gate must report a reading at each boundary it reads"
    );
    assert!(
        s.memory_gate_reads
            .iter()
            .all(|r| r.rss_bytes > 0 && r.tripped),
        "every reading must carry the RSS it acted on, and a forced gate trips at all of them"
    );

    // Under-gate control: same corpus, defaults — nothing spills, and the
    // gate decision is still observable.
    let mut under = Config::default();
    under.cache.mode = reprise::config::CacheMode::Off;
    let control = reprise::scan(&wild_root(), &under).expect("under-gate scan");
    assert!(!control.stats.memory_gate_tripped);
    assert_eq!(control.stats.memory_spilled_trees, 0);
    assert_eq!(control.stats.memory_pack_bytes, 0);

    // P2's invariant at the finding level: identical groups both sides.
    // (tests/characterization.rs pins the full report; this is the quick
    // in-place cross-check.)
    let key = |r: &reprise::ScanReport| -> Vec<(String, String, u32)> {
        r.groups
            .iter()
            .chain(&r.test_groups)
            .chain(&r.api_groups)
            .chain(&r.weak_groups)
            .map(|g| (g.tier.to_string(), g.fingerprint.clone(), g.token_count))
            .collect()
    };
    assert_eq!(
        key(&report),
        key(&control),
        "the gate changed output — P2 violation"
    );
}

/// THE correctness stake of the memory gate (D92): a scan in a container smaller
/// than its peak must COMPLETE, with the same report, rather than be OOM-killed —
/// an OOM-killed scan gives the user no report at all. redis peaks near 0.68 GB
/// uncapped; inside a 512 MiB cgroup the extraction-boundary reading alone either
/// misses the peak or trips a spill whose freed pages never leave RSS, and the scan
/// died with exit 137 under both `auto` and `always` before D92.
///
/// Ignored by default: it needs a systemd user manager (`systemd-run --user`), the
/// fetched redis corpus (`just corpus-fetch`), and the RELEASE binary (a debug
/// build's footprint is not the shipped one). Run it with:
///
///   just corpus-fetch
///   cargo test --release --test memory_gate -- --ignored a_capped_redis_scan
///
/// (or set `REPRISE_REDIS_CORPUS=<redis checkout>` instead of fetching).
#[test]
#[ignore = "needs systemd-run --user, the fetched benches/corpus/redis, and --release"]
fn a_capped_redis_scan_completes_with_the_uncapped_report() {
    use std::process::Command;
    if cfg!(debug_assertions) {
        panic!("run this with --release: the cap is sized against the shipped binary");
    }
    // `REPRISE_REDIS_CORPUS` points at a redis checkout elsewhere (a worktree whose
    // submodules are not fetched).
    let corpus = std::env::var_os("REPRISE_REDIS_CORPUS")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("benches/corpus/redis"));
    assert!(
        corpus.join("src/server.c").exists(),
        "redis corpus not fetched at {} — run `just corpus-fetch`",
        corpus.display()
    );
    let bin = env!("CARGO_BIN_EXE_reprise");
    let scan = |cap: &str| -> std::process::Output {
        let mut cmd = Command::new("systemd-run");
        cmd.args(["--user", "--scope", "-q"])
            .arg(format!("-pMemoryMax={cap}"))
            .arg("-pMemorySwapMax=0")
            .arg(bin);
        cmd.args(["scan", "--format", "json"]).arg(&corpus);
        // A systemd user manager is reached through these; set them when the
        // environment (an agent session, a CI shell) does not.
        let uid = std::fs::read_to_string("/proc/self/loginuid").unwrap_or_default();
        let uid = uid.trim();
        if std::env::var_os("XDG_RUNTIME_DIR").is_none() && !uid.is_empty() {
            cmd.env("XDG_RUNTIME_DIR", format!("/run/user/{uid}"));
        }
        if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none() && !uid.is_empty() {
            cmd.env(
                "DBUS_SESSION_BUS_ADDRESS",
                format!("unix:path=/run/user/{uid}/bus"),
            );
        }
        cmd.output().expect("launching the scan")
    };
    let stripped = |out: &std::process::Output| -> serde_json::Value {
        let mut v: serde_json::Value =
            serde_json::from_slice(&out.stdout).expect("scan emits JSON");
        v.as_object_mut().unwrap().remove("stats");
        v
    };

    // "Uncapped" is 4 GiB — six times redis's peak, so nothing the gate does is
    // engaged, while still inside a cgroup like every measurement scan (CLAUDE.md).
    let uncapped = scan("4G");
    assert!(uncapped.status.success(), "the uncapped scan failed");
    let capped = scan("512M");
    assert!(
        capped.status.success(),
        "the 512 MiB-capped redis scan did not complete ({:?}; 137 = OOM-killed). stderr: {}",
        capped.status.code(),
        String::from_utf8_lossy(&capped.stderr)
    );
    assert_eq!(
        stripped(&capped),
        stripped(&uncapped),
        "the capped scan completed with a different report — the gate changed output"
    );
}
