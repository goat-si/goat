//! Sensitive-host alias table, rule switches, and classification memoization state.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};

use super::{GLOBAL_HOSTS, SENSITIVE_PROTO_TARGETS};

/// Classification cache: (start, end) -> (alias version it was computed at, kind).
type ClassifyMemo = HashMap<(usize, usize), (u64, Option<HostKind>)>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(in super::super) enum HostKind {
    Doc,
    Global,
    Nav,
    Perf,
}

/// Which rules find aliases.
#[derive(Clone, Copy)]
pub(in super::super) struct AliasRules {
    /// `Object.create`, `Proxy`, a callback after a spread, a statement ended by a line break, and a frame's window
    /// or document read off a known host.
    pub(in super::super) wide: bool,
    /// `?.['name']` on a host is read by its name, else it stays a host's.
    pub(in super::super) names: bool,
}

pub(in super::super) struct SensitiveAliases {
    pub(in super::super) doc: HashSet<String>,
    pub(in super::super) global: HashSet<String>,
    pub(in super::super) nav: HashSet<String>,
    pub(in super::super) perf: HashSet<String>,
    pub(in super::super) doc_props: HashSet<String>,
    pub(in super::super) global_props: HashSet<String>,
    pub(in super::super) nav_props: HashSet<String>,
    pub(in super::super) perf_props: HashSet<String>,
    pub(in super::super) doc_fns: HashSet<String>,
    pub(in super::super) global_fns: HashSet<String>,
    pub(in super::super) nav_fns: HashSet<String>,
    pub(in super::super) perf_fns: HashSet<String>,
    /// Bumped on every new alias; memoized classifications from older versions are ignored.
    pub(super) version: u64,
    pub(super) classify_memo: RefCell<ClassifyMemo>,
    pub(super) depth: Cell<usize>,
    pub(super) too_deep: Cell<bool>,
    /// An alias one rule adds can hide one of another kind, so the guard judges the expression again without
    /// the rules it used (`widened`, `named`).
    pub(super) rules: AliasRules,
    widened: Cell<bool>,
    pub(super) named: Cell<bool>,
}

/// Host kind reached by reading member `name` directly off a global (`window`) object.
pub(super) fn global_member_host_kind(name: &str) -> Option<HostKind> {
    match name {
        "document" => Some(HostKind::Doc),
        "navigator" => Some(HostKind::Nav),
        "performance" => Some(HostKind::Perf),
        n if GLOBAL_HOSTS.contains(&n) => Some(HostKind::Global),
        _ => None,
    }
}

impl SensitiveAliases {
    pub(super) fn new(rules: AliasRules) -> Self {
        Self {
            doc: HashSet::from(["document".to_string()]),
            global: GLOBAL_HOSTS.iter().map(|s| (*s).to_string()).collect(),
            nav: HashSet::from(["navigator".to_string()]),
            perf: HashSet::from(["performance".to_string()]),
            doc_props: HashSet::from(["ownerDocument".to_string(), "contentDocument".to_string()]),
            global_props: HashSet::from([
                "contentWindow".to_string(),
                "defaultView".to_string(),
                "opener".to_string(),
            ]),
            nav_props: HashSet::new(),
            perf_props: HashSet::new(),
            doc_fns: HashSet::new(),
            global_fns: HashSet::new(),
            nav_fns: HashSet::new(),
            perf_fns: HashSet::new(),
            version: 0,
            classify_memo: RefCell::new(HashMap::new()),
            depth: Cell::new(0),
            too_deep: Cell::new(false),
            rules,
            widened: Cell::new(false),
            named: Cell::new(false),
        }
    }

    /// Whether a wider rule that matched may be used here; notes that it was.
    pub(super) fn widens(&self) -> bool {
        self.widened.set(self.widened.get() || self.rules.wide);
        self.rules.wide
    }

    /// Whether a wider rule was used.
    pub(in super::super) fn widened(&self) -> bool {
        self.widened.get()
    }

    /// Whether the chain of a host held a `?.['name']`.
    pub(in super::super) fn named(&self) -> bool {
        self.named.get()
    }

    /// True once a classification nested deeper than `MAX_HOST_NESTING`; the guard then refuses.
    pub(in super::super) fn too_deep(&self) -> bool {
        self.too_deep.get()
    }

    pub(super) fn insert(&mut self, kind: HostKind, name: &str, as_prop: bool) -> bool {
        let target = match (kind, as_prop) {
            (HostKind::Doc, false) => &mut self.doc,
            (HostKind::Global, false) => &mut self.global,
            (HostKind::Nav, false) => &mut self.nav,
            (HostKind::Perf, false) => &mut self.perf,
            (HostKind::Doc, true) => &mut self.doc_props,
            (HostKind::Global, true) => &mut self.global_props,
            (HostKind::Nav, true) => &mut self.nav_props,
            (HostKind::Perf, true) => &mut self.perf_props,
        };
        let added = target.insert(name.to_string());
        if added {
            self.version += 1;
        }
        added
    }

    pub(super) fn insert_fn(&mut self, kind: HostKind, name: &str) -> bool {
        let target = match kind {
            HostKind::Doc => &mut self.doc_fns,
            HostKind::Global => &mut self.global_fns,
            HostKind::Nav => &mut self.nav_fns,
            HostKind::Perf => &mut self.perf_fns,
        };
        let added = target.insert(name.to_string());
        if added {
            self.version += 1;
        }
        added
    }

    pub(in super::super) fn fn_kind(&self, name: &str) -> Option<HostKind> {
        if self.doc_fns.contains(name) {
            Some(HostKind::Doc)
        } else if self.global_fns.contains(name) {
            Some(HostKind::Global)
        } else if self.nav_fns.contains(name) {
            Some(HostKind::Nav)
        } else if self.perf_fns.contains(name) {
            Some(HostKind::Perf)
        } else {
            None
        }
    }

    pub(super) fn prop_kind(&self, name: &str) -> Option<HostKind> {
        if self.doc_props.contains(name) {
            Some(HostKind::Doc)
        } else if self.global_props.contains(name) {
            Some(HostKind::Global)
        } else if self.nav_props.contains(name) {
            Some(HostKind::Nav)
        } else if self.perf_props.contains(name) {
            Some(HostKind::Perf)
        } else {
            None
        }
    }

    /// Whether a member of this name holds a host object whatever it is read from (`frame.contentWindow`).
    pub(in super::super) fn is_host_prop(&self, name: &str) -> bool {
        self.prop_kind(name).is_some()
    }

    pub(in super::super) fn var_kind(&self, name: &str) -> Option<HostKind> {
        if self.doc.contains(name) {
            Some(HostKind::Doc)
        } else if self.global.contains(name) {
            Some(HostKind::Global)
        } else if self.nav.contains(name) {
            Some(HostKind::Nav)
        } else if self.perf.contains(name) {
            Some(HostKind::Perf)
        } else {
            None
        }
    }

    /// What `name[...]` is read from; a document's own keys are checked apart.
    pub(in super::super) fn indexed_kind(&self, name: &str) -> Option<HostKind> {
        [
            (&self.global, HostKind::Global),
            (&self.nav, HostKind::Nav),
            (&self.perf, HostKind::Perf),
        ]
        .into_iter()
        .find_map(|(names, kind)| names.contains(name).then_some(kind))
    }

    pub(super) fn is_sensitive_target_ident(&self, id: &str) -> bool {
        SENSITIVE_PROTO_TARGETS.contains(&id)
            || self.var_kind(id).is_some()
            || self.is_host_prop(id)
            || self.fn_kind(id).is_some()
    }
}
