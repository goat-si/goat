//! Fixpoint sensitive-host alias & container flow analyzer for `cookie_guard`.
//!
//! Linear-time structure (Wave 19): every bracket, paren and brace is matched once in one stack pass
//! (`Toks`), scans jump over nested groups instead of rescanning them, classification is memoized
//! per alias version, and range checks use prefix counts. Mirrors
//! packages/secret-redaction/src/evaluateGuardAliases.ts rule for rule.

mod chain;
mod collect;
mod state;
mod tokens;

pub(super) use self::chain::{
    classify_expr_at, classify_host_expr, classify_spreadable_host, walk_host_chain,
};
pub(super) use self::collect::collect_sensitive_aliases;
pub(super) use self::state::{AliasRules, HostKind, SensitiveAliases};
pub(super) use self::tokens::{
    Toks, build_sensitive_target_prefix, ends_value, find_expr_end, find_matching_brace_end,
    find_matching_bracket_end, find_matching_paren_end, find_opening_delim, is_dot, is_spread,
    is_type_tested, match_method_after, match_simple_member_name, skip_opt_dot,
    slice_mentions_sensitive_target, split_top_level, split_top_level_args,
};

/// Names that hold a window. `this` is the window in a page-level `evaluate` (and anything else it
/// can be is treated as one, failing closed); `opener` is the window that opened this one.
pub(super) const GLOBAL_HOSTS: &[&str] = &[
    "window",
    "self",
    "globalThis",
    "top",
    "parent",
    "frames",
    "this",
    "opener",
];
pub(super) const DOC_PROTOTYPE_TARGETS: &[&str] = &["document", "Document", "HTMLDocument"];
pub(super) const SENSITIVE_PROTO_TARGETS: &[&str] = &[
    "document",
    "Document",
    "HTMLDocument",
    "Storage",
    "Navigator",
    "Performance",
];
/// Methods whose result may still hold (or be) an element of the container they were called on,
/// including callback results that can hand the element straight back (`map(x => x)`, `reduce((a, x) => x)`).
const CONTAINER_KEEP_METHODS: &[&str] = &[
    "at",
    "pop",
    "shift",
    "find",
    "findLast",
    "slice",
    "filter",
    "reverse",
    "toReversed",
    "sort",
    "toSorted",
    "concat",
    "flat",
    "splice",
    "values",
    "entries",
    "keys",
    "get",
    "with",
    "deref",
    "next",
    "map",
    "flatMap",
    "reduce",
    "reduceRight",
];
/// Methods that hand each element of the container to a callback.
const ITERATION_CALLBACK_METHODS: &[&str] = &[
    "map",
    "forEach",
    "filter",
    "find",
    "findLast",
    "findIndex",
    "findLastIndex",
    "some",
    "every",
    "reduce",
    "reduceRight",
    "flatMap",
    "sort",
    "toSorted",
];
const ARRAY_FACTORY_METHODS: &[&str] = &["from", "of"];
const CONTAINER_CONSTRUCTORS: &[&str] = &[
    "Array", "Set", "Map", "WeakSet", "WeakMap", "WeakRef", "Proxy",
];
/// Keywords after which `[` or `(` starts a new expression rather than indexing or calling.
const EXPRESSION_KEYWORDS: &[&str] = &[
    "return",
    "typeof",
    "void",
    "delete",
    "in",
    "of",
    "case",
    "yield",
    "await",
    "new",
    "throw",
    "else",
    "do",
    "instanceof",
];
/// Nested classifications (array in array, group in group, getPrototypeOf of getPrototypeOf, ...)
/// deeper than this stop recursing and mark the expression `too_deep`, which the guard refuses.
pub(super) const MAX_HOST_NESTING: usize = 64;

const NONE: usize = usize::MAX;
