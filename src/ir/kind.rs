//! The canonical IR node-set (`docs/SIMILARITY-IR.md` §5) — a **closed**
//! vocabulary (the CodeQL `dbscheme` discipline, §12.1). Under D-IR-1(a) the IR
//! reuses `NormNode`'s shape, so a "kind" is just one of these strings; frontends
//! lower into them and the language-agnostic algorithms match on them. The cache
//! key needs no vocabulary version: this file is under `src/`, so the extraction
//! source hash (D91) moves with any change to the set.

// ---- structural ----
pub const UNIT: &str = "Unit";
pub const BLOCK: &str = "Block";
pub const LOOP: &str = "Loop";
/// The one unified conditional (§14): if-chains / match / when / switch / ternary.
pub const BRANCH: &str = "Branch";
/// A `(guard, body)` member of a [`BRANCH`].
pub const ARM: &str = "Arm";
pub const ASSIGN: &str = "Assign";
pub const RETURN: &str = "Return";
pub const BREAK: &str = "Break";
pub const CONTINUE: &str = "Continue";

// ---- expression ----
pub const CALL: &str = "Call";
pub const BINOP: &str = "Binop";
pub const UNOP: &str = "Unop";
pub const INDEX: &str = "Index";
pub const FIELD: &str = "Field";
pub const LAMBDA: &str = "Lambda";
pub const VAR: &str = "Var";
pub const LIT: &str = "Lit";

// ---- escape hatch (§12.1: category-specific, opaque, resolution-free) ----
pub const NATIVE_STMT: &str = "NativeStmt";
pub const NATIVE_EXPR: &str = "NativeExpr";
pub const NATIVE_PAT: &str = "NativePat";
pub const NATIVE_TYPE: &str = "NativeType";

// ---- ⚠ open (start as its simplest form / `Native`; §5, resolved by P1) ----
/// The iteration protocol as an explicit node (today: synthetic `__has_next`/`__next`).
pub const ITER: &str = "Iter";

/// Every canonical kind. Frontends must emit only these (or a language token /
/// `Native*` leaf); the closed set is what lets one schema serve five frontends.
pub const ALL: &[&str] = &[
    UNIT,
    BLOCK,
    LOOP,
    BRANCH,
    ARM,
    ASSIGN,
    RETURN,
    BREAK,
    CONTINUE,
    CALL,
    BINOP,
    UNOP,
    INDEX,
    FIELD,
    LAMBDA,
    VAR,
    LIT,
    NATIVE_STMT,
    NATIVE_EXPR,
    NATIVE_PAT,
    NATIVE_TYPE,
    ITER,
];

/// Is `kind` a member of the canonical vocabulary? (A tree-sitter CST kind such
/// as `"call_expression"` is not — that is the pre-lowering surface.)
pub fn is_canonical(kind: &str) -> bool {
    ALL.contains(&kind)
}

/// Is `kind` one of the opaque escape-hatch categories? A `Native*` node carries
/// its language discriminator in its label and matches only same-tag (§12.1).
pub fn is_native(kind: &str) -> bool {
    matches!(kind, NATIVE_STMT | NATIVE_EXPR | NATIVE_PAT | NATIVE_TYPE)
}

/// Pre-registered [`crate::intern::Kind`] ids for the canonical vocabulary
/// (interning-id-conversion WP) — every comparison site against one of these names
/// (`node.kind == kind::id::LOOP`) compiles to a bare `u16` equality, never a string
/// compare. The numeric value of each const is its POSITION in [`ALL`] — this is
/// exactly the order `crate::intern::kind_interner()`'s pre-registration loop walks,
/// so `Kind::intern(LOOP) == id::LOOP` always holds (pinned by
/// `canonical_kind_ids_match_pre_registration` below); the consts are never
/// constructed from a hand-picked number.
pub mod id {
    use crate::intern::Kind;

    pub const UNIT: Kind = Kind::from_registered_index(0);
    pub const BLOCK: Kind = Kind::from_registered_index(1);
    pub const LOOP: Kind = Kind::from_registered_index(2);
    pub const BRANCH: Kind = Kind::from_registered_index(3);
    pub const ARM: Kind = Kind::from_registered_index(4);
    pub const ASSIGN: Kind = Kind::from_registered_index(5);
    pub const RETURN: Kind = Kind::from_registered_index(6);
    pub const BREAK: Kind = Kind::from_registered_index(7);
    pub const CONTINUE: Kind = Kind::from_registered_index(8);
    pub const CALL: Kind = Kind::from_registered_index(9);
    pub const BINOP: Kind = Kind::from_registered_index(10);
    pub const UNOP: Kind = Kind::from_registered_index(11);
    pub const INDEX: Kind = Kind::from_registered_index(12);
    pub const FIELD: Kind = Kind::from_registered_index(13);
    pub const LAMBDA: Kind = Kind::from_registered_index(14);
    pub const VAR: Kind = Kind::from_registered_index(15);
    pub const LIT: Kind = Kind::from_registered_index(16);
    pub const NATIVE_STMT: Kind = Kind::from_registered_index(17);
    pub const NATIVE_EXPR: Kind = Kind::from_registered_index(18);
    pub const NATIVE_PAT: Kind = Kind::from_registered_index(19);
    pub const NATIVE_TYPE: Kind = Kind::from_registered_index(20);
    pub const ITER: Kind = Kind::from_registered_index(21);
}

#[cfg(test)]
mod id_tests {
    use super::*;

    #[test]
    fn canonical_kind_ids_match_pre_registration() {
        assert_eq!(crate::intern::Kind::intern(UNIT), id::UNIT);
        assert_eq!(crate::intern::Kind::intern(BLOCK), id::BLOCK);
        assert_eq!(crate::intern::Kind::intern(LOOP), id::LOOP);
        assert_eq!(crate::intern::Kind::intern(BRANCH), id::BRANCH);
        assert_eq!(crate::intern::Kind::intern(ARM), id::ARM);
        assert_eq!(crate::intern::Kind::intern(ASSIGN), id::ASSIGN);
        assert_eq!(crate::intern::Kind::intern(RETURN), id::RETURN);
        assert_eq!(crate::intern::Kind::intern(BREAK), id::BREAK);
        assert_eq!(crate::intern::Kind::intern(CONTINUE), id::CONTINUE);
        assert_eq!(crate::intern::Kind::intern(CALL), id::CALL);
        assert_eq!(crate::intern::Kind::intern(BINOP), id::BINOP);
        assert_eq!(crate::intern::Kind::intern(UNOP), id::UNOP);
        assert_eq!(crate::intern::Kind::intern(INDEX), id::INDEX);
        assert_eq!(crate::intern::Kind::intern(FIELD), id::FIELD);
        assert_eq!(crate::intern::Kind::intern(LAMBDA), id::LAMBDA);
        assert_eq!(crate::intern::Kind::intern(VAR), id::VAR);
        assert_eq!(crate::intern::Kind::intern(LIT), id::LIT);
        assert_eq!(crate::intern::Kind::intern(NATIVE_STMT), id::NATIVE_STMT);
        assert_eq!(crate::intern::Kind::intern(NATIVE_EXPR), id::NATIVE_EXPR);
        assert_eq!(crate::intern::Kind::intern(NATIVE_PAT), id::NATIVE_PAT);
        assert_eq!(crate::intern::Kind::intern(NATIVE_TYPE), id::NATIVE_TYPE);
        assert_eq!(crate::intern::Kind::intern(ITER), id::ITER);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn all_kinds_unique_and_recognized() {
        let mut seen = HashSet::new();
        for &k in ALL {
            assert!(seen.insert(k), "duplicate canonical kind: {k}");
            assert!(is_canonical(k), "{k} missing from is_canonical");
        }
    }

    #[test]
    fn native_kinds_classify() {
        for &k in &[NATIVE_STMT, NATIVE_EXPR, NATIVE_PAT, NATIVE_TYPE] {
            assert!(is_native(k));
            assert!(is_canonical(k));
        }
        assert!(!is_native(LOOP));
        // A raw tree-sitter kind is never canonical — it is the surface the
        // frontend lowers *from*.
        assert!(!is_canonical("call_expression"));
    }
}
