//! Ranking: a PageRank over the files, where a file that references a name links to the files
//! defining what it can mean, then each file's rank spread over the definitions it uses; its best
//! definition ranks with the whole file.
//!
//! A name resolves within one language family (Rust; TypeScript, TSX and JavaScript; Swift; Kotlin;
//! Go; Python). A plain reference can mean the name's top-level and module definitions, and a member
//! (of an impl, class, trait, protocol, ...) only where the file also names or declares that
//! container. A member access (`x.name`), whose receiver is unknown, can mean any definition of it.
//!
//! Edge weight from a referencing file to a defining file is `sqrt(uses)` split over the definers
//! the reference can mean (a tenth for a member access), times the rarity of what is meant
//! (`ln(files / files linking to it)`, so names every file uses carry little), x10 for a focus
//! identifier, x10 for a long compound name (`snake_case`/`camelCase`, 8+ characters), x0.1 for a
//! `_private` or standard library name or one defined in more than five files, and x50 when the
//! referencing file is a focus file. Names defined in more than [MAX_DEFINERS] files link nothing.
//! "Five files" and [MAX_DEFINERS] count definers of every family: a common word stays common in a
//! language that rarely declares it.
//! The teleport vector favours focus files and files defining or named after a focus identifier
//! (uniform without focus). Definitions in test files rank at a tenth. The iteration is bounded
//! and deterministic.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use crate::extract::{Def, DefKind, FileTags};
use crate::lang::Lang;

const DAMPING: f64 = 0.85;
const MAX_ITERATIONS: usize = 100;
const TOLERANCE: f64 = 1e-6;
/// A name defined in more files than this (`new`, `default`, `render`) links no files.
const MAX_DEFINERS: usize = 50;
/// Rank factor of a test file's definitions.
const TEST_FILE_FACTOR: f64 = 0.1;
/// Weight of a member access (`x.name`) against a plain reference.
const MEMBER_FACTOR: f64 = 0.1;

/// One mapped file as the ranking sees it.
pub(crate) struct RankFile<'a> {
    pub(crate) rel: &'a str,
    pub(crate) tags: &'a FileTags,
    pub(crate) focus: bool,
}

/// One entry of the ranked order: a definition, or a file without definitions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Item {
    pub(crate) file: usize,
    pub(crate) def: Option<usize>,
}

/// A linkable definition's word, and the two symbols it is reached by.
type DefSymbols = Option<(usize, [usize; 2])>;

/// What a name of one language family stands for.
#[derive(Default)]
struct Word {
    /// The symbol of all its definitions (what `x.name` can mean), and of the top-level ones.
    any: Option<usize>,
    top: Option<usize>,
    /// Its members as a container: `(member word, symbol)`.
    members: Vec<(usize, usize)>,
}

/// The language a file's names resolve in: TypeScript, TSX and JavaScript are one family, and Java
/// and Objective-C (with C headers) resolve with their interop language, Kotlin and Swift.
fn family(rel: &str) -> Option<Lang> {
    Some(match (Lang::of(Path::new(rel))?, rel.rsplit_once('.')?.1) {
        (Lang::Tsx, _) => Lang::TypeScript,
        (Lang::Outline, "java") => Lang::Kotlin,
        (Lang::Outline, "m" | "mm" | "h") => Lang::Swift,
        (lang, _) => lang,
    })
}

/// The type a member belongs to (its impl, class, trait, ...); `None` at top level or in a module.
fn container<'a>(defs: &'a [Def], def: &Def) -> Option<&'a str> {
    let mut owner = defs.get(def.parent? as usize)?;
    // A companion's members are reached through the class around it (`Type.create()`).
    if owner.signature.contains("companion object") {
        owner = defs.get(owner.parent? as usize)?;
    }
    (owner.kind != DefKind::Module).then_some(owner.name.as_str())
}

fn name_weight(name: &str, definers: usize, focus: bool) -> f64 {
    let mut weight = 1.0;
    if focus {
        weight *= 10.0;
    }
    let compound = name.contains('_')
        || (name.chars().any(|c| c.is_lowercase())
            && name.chars().skip(1).any(|c| c.is_uppercase()));
    if compound && name.chars().count() >= 8 {
        weight *= 10.0;
    }
    // Private names, and the standard library's or runtime's own: a use rarely means ours.
    let std = matches!(
        name,
        "Copy" | "ErrorKind" | "Send" | "URL" | "clearTimeout" | "setTimeout"
    );
    if name.starts_with('_') || std {
        weight *= 0.1;
    }
    if definers > 5 {
        weight *= 0.1;
    }
    weight
}

fn stem(rel: &str) -> String {
    let file = rel.rsplit('/').next().unwrap_or(rel);
    file.split('.').next().unwrap_or(file).to_lowercase()
}

/// Test sources by the usual folder and file name conventions of the six languages.
pub(crate) fn is_test_path(rel: &str) -> bool {
    let lower = rel.to_ascii_lowercase();
    let file = lower.rsplit('/').next().unwrap_or(&lower);
    lower.split('/').any(|part| {
        matches!(
            part,
            "tests" | "test" | "__tests__" | "testdata" | "fixtures"
        )
    }) || matches!(file, "tests.rs" | "test.rs" | "conftest.py")
        || file.contains(".test.")
        || file.contains(".spec.")
        || file.ends_with("_test.go")
        || file.ends_with("_tests.rs")
        || file.ends_with("_test.rs")
        || file.ends_with("_test.py")
        || file.starts_with("test_")
        || file.ends_with("tests.swift")
        || file.ends_with("test.kt")
}

/// The ranked order of every definition (and, unless `exclude_unranked`, every file without one).
///
/// A file's vote for a symbol reaches every other file defining it with the same weight, so the
/// iteration runs over symbols: each round sums the votes per symbol, then hands each defining file
/// the sum minus its own vote. That costs the number of uses plus definitions per round, not their
/// product.
pub(crate) fn rank<'a>(
    files: &[RankFile<'a>],
    focus_idents: &[String],
    exclude_unranked: bool,
) -> Vec<Item> {
    let n = files.len();
    if n == 0 {
        return Vec::new();
    }
    let focus: HashSet<String> = focus_idents.iter().map(|s| s.to_lowercase()).collect();
    let is_focus = |name: &str| !focus.is_empty() && focus.contains(&name.to_lowercase());

    // Symbols (what a reference can mean): each one's name and defining files, in file order.
    let langs: Vec<Option<Lang>> = files.iter().map(|f| family(f.rel)).collect();
    let size = files.iter().map(|f| f.tags.defs.len()).sum();
    let mut index: HashMap<(Option<Lang>, &str), usize> = HashMap::with_capacity(size);
    let mut words: Vec<Word> = Vec::new();
    let mut members: HashMap<(usize, usize), usize> = HashMap::new();
    let mut names: Vec<&str> = Vec::new();
    let mut definers: Vec<Vec<usize>> = Vec::new();
    // Per name, over all families: the files defining it.
    let mut total: HashMap<&str, usize> = HashMap::with_capacity(size);
    // Per file and definition.
    let mut reached_by: Vec<Vec<DefSymbols>> = Vec::with_capacity(n);
    for (i, file) in files.iter().enumerate() {
        let (lang, defs) = (langs[i], &file.tags.defs);
        let symbols = defs.iter().map(|def| {
            let name = def.name.as_str();
            // Literals are never names, even where a grammar reads them as identifiers.
            if !def.graph || matches!(name, "null" | "true" | "false") {
                return None;
            }
            let mut intern = |text| {
                *index.entry((lang, text)).or_insert_with(|| {
                    words.push(Word::default());
                    words.len() - 1
                })
            };
            let (w, owner) = (intern(name), container(defs, def).map(&mut intern));
            let mut symbol = || {
                names.push(name);
                definers.push(Vec::new());
                definers.len() - 1
            };
            let any = *words[w].any.get_or_insert_with(&mut symbol);
            let own = match owner {
                None => *words[w].top.get_or_insert_with(&mut symbol),
                Some(owner) => *members.entry((owner, w)).or_insert_with(|| {
                    let id = symbol();
                    words[owner].members.push((w, id));
                    id
                }),
            };
            if definers[any].last() != Some(&i) {
                *total.entry(name).or_default() += 1;
            }
            for id in [any, own] {
                if definers[id].last() != Some(&i) {
                    definers[id].push(i);
                }
            }
            Some((w, [any, own]))
        });
        reached_by.push(symbols.collect());
    }
    let spread: Vec<usize> = names.iter().map(|name| total[name]).collect();
    let defines = |file: usize, id: usize| definers[id].binary_search(&file).is_ok();
    // Per word, stamped with the file (plus one) that set it: a plain use's count and the definers
    // it can mean, and whether the word's members were taken.
    let mut plain = vec![(0, 0u32, 0usize); words.len()];
    let mut taken = vec![0; words.len()];
    let mut reach: Vec<(usize, usize)> = Vec::new();
    // Per file: the symbols it links to, with `sqrt(uses)` shared over the definers it can mean.
    let mut uses: Vec<Vec<(usize, f64)>> = files
        .iter()
        .enumerate()
        .map(|(r, file)| {
            let stamp = r + 1;
            let tags = file.tags;
            let as_plain = tags.refs.iter().map(|x| (x, false));
            let refs: Vec<(usize, u32, bool)> = as_plain
                .chain(tags.member_refs.iter().map(|x| (x, true)))
                .filter_map(|((name, count), access)| {
                    let w = *index.get(&(langs[r], name.as_str()))?;
                    Some((w, *count, access))
                })
                .collect();
            for &(w, count, access) in &refs {
                if !access {
                    let top = words[w].top.map_or(0, |id| definers[id].len());
                    plain[w] = (stamp, count, top);
                }
            }
            // Plain names can also mean the members of containers the file names or declares.
            reach.clear();
            let declared = reached_by[r].iter().flatten().map(|(w, _)| *w);
            for owner in refs.iter().map(|x| x.0).chain(declared) {
                if std::mem::replace(&mut taken[owner], stamp) == stamp {
                    continue;
                }
                for &(w, id) in &words[owner].members {
                    if plain[w].0 == stamp {
                        plain[w].2 += definers[id].len();
                        reach.push((w, id));
                    }
                }
            }
            let share = |count: u32, meant: usize| f64::from(count).sqrt() / meant as f64;
            let mut by_id: Vec<(usize, f64)> = Vec::new();
            for &(w, count, access) in &refs {
                let Some(any) = words[w].any else {
                    continue;
                };
                if access {
                    by_id.push((any, MEMBER_FACTOR * share(count, definers[any].len())));
                } else if let Some(top) = words[w].top {
                    by_id.push((top, share(count, plain[w].2)));
                }
            }
            for &(w, id) in &reach {
                by_id.push((id, share(plain[w].1, plain[w].2)));
            }
            by_id.retain(|&(id, _)| {
                spread[id] <= MAX_DEFINERS && definers[id].len() > usize::from(defines(r, id))
            });
            by_id.sort_by_key(|(id, _)| *id);
            by_id
        })
        .collect();
    let mut users = vec![0u32; names.len()];
    for list in &uses {
        for (id, _) in list {
            users[*id] += 1;
        }
    }
    // Final weights, and each file's total outgoing weight (one share per other defining file).
    let mut out_weight = vec![0.0; n];
    for (r, list) in uses.iter_mut().enumerate() {
        for (id, weight) in list.iter_mut() {
            let name = names[*id];
            let rarity = (n as f64 / f64::from(users[*id].max(1))).ln().max(0.1);
            *weight *= name_weight(name, spread[*id], is_focus(name)) * rarity;
            if files[r].focus {
                *weight *= 50.0;
            }
            out_weight[r] += *weight * (definers[*id].len() - usize::from(defines(r, *id))) as f64;
        }
    }
    // Per file: the symbols it is reached by, with its own vote weight for each (subtracted from
    // what it receives: a file never votes for itself).
    let defined: Vec<Vec<(usize, f64)>> = reached_by
        .iter()
        .enumerate()
        .map(|(d, symbols)| {
            let mut list: Vec<(usize, f64)> = symbols
                .iter()
                .flatten()
                .flat_map(|(_, ids)| *ids)
                .filter(|&id| users[id] > 0)
                .map(|id| {
                    let own = uses[d]
                        .binary_search_by_key(&id, |(u, _)| *u)
                        .map_or(0.0, |at| uses[d][at].1);
                    (id, own)
                })
                .collect();
            list.sort_by_key(|(id, _)| *id);
            list.dedup_by_key(|(id, _)| *id);
            list
        })
        .collect();
    // Another file uses one of its names (its own use, if any, is the one with `own > 0`).
    let incoming: Vec<bool> = defined
        .iter()
        .map(|list| {
            list.iter()
                .any(|(id, own)| users[*id] > u32::from(*own > 0.0))
        })
        .collect();

    // Teleport vector.
    let mut teleport = vec![0.0; n];
    for (i, file) in files.iter().enumerate() {
        if file.focus {
            teleport[i] += 1.0;
        }
        if !focus.is_empty() {
            if focus.contains(&stem(file.rel)) {
                teleport[i] += 1.0;
            }
            if file.tags.defs.iter().any(|d| is_focus(&d.name)) {
                teleport[i] += 1.0;
            }
        }
    }
    let in_focus: Vec<bool> = teleport.iter().map(|t| *t > 0.0).collect();
    let total: f64 = teleport.iter().sum();
    if total > 0.0 {
        teleport.iter_mut().for_each(|t| *t /= total);
    } else {
        teleport.iter_mut().for_each(|t| *t = 1.0 / n as f64);
    }

    // Votes per name for a rank vector: `sum over users of rank / out_weight * weight`.
    let votes = |rank: &[f64], mass: &mut Vec<f64>| {
        mass.clear();
        mass.resize(names.len(), 0.0);
        for (r, list) in uses.iter().enumerate() {
            if out_weight[r] > 0.0 {
                let share = rank[r] / out_weight[r];
                for (id, weight) in list {
                    mass[*id] += share * weight;
                }
            }
        }
    };
    let mut rank = teleport.clone();
    let mut next = vec![0.0; n];
    let mut mass = Vec::new();
    for _ in 0..MAX_ITERATIONS {
        let dangling: f64 = (0..n)
            .filter(|&i| out_weight[i] == 0.0)
            .map(|i| rank[i])
            .sum();
        votes(&rank, &mut mass);
        for (d, slot) in next.iter_mut().enumerate() {
            let own_share = if out_weight[d] > 0.0 {
                rank[d] / out_weight[d]
            } else {
                0.0
            };
            let received: f64 = defined[d]
                .iter()
                .map(|(id, own)| mass[*id] - own_share * own)
                .sum();
            *slot = (1.0 - DAMPING) * teleport[d] + DAMPING * (dangling * teleport[d] + received);
        }
        let delta: f64 = next.iter().zip(&rank).map(|(a, b)| (a - b).abs()).sum();
        std::mem::swap(&mut rank, &mut next);
        if delta < TOLERANCE {
            break;
        }
    }
    // What each definition receives: the votes for its symbols, less its own file's.
    votes(&rank, &mut mass);
    let flow = |d: usize, id: usize| -> f64 {
        let own_share = if out_weight[d] > 0.0 {
            rank[d] / out_weight[d]
        } else {
            0.0
        };
        let own = defined[d]
            .binary_search_by_key(&id, |(i, _)| *i)
            .map_or(0.0, |at| defined[d][at].1);
        (mass[id] - own_share * own).max(0.0)
    };

    let factor: Vec<f64> = files
        .iter()
        .map(|f| {
            if is_test_path(f.rel) {
                TEST_FILE_FACTOR
            } else {
                1.0
            }
        })
        .collect();
    let order_rank: Vec<f64> = rank.iter().zip(&factor).map(|(r, f)| r * f).collect();
    let ranked_file = |i: usize| out_weight[i] > 0.0 || incoming[i] || in_focus[i];
    let mut scored: Vec<(f64, usize, usize)> = Vec::new();
    let mut rest: Vec<(usize, usize)> = Vec::new();
    let mut bare: Vec<usize> = Vec::new();
    for (i, file) in files.iter().enumerate() {
        if exclude_unranked && !ranked_file(i) {
            continue;
        }
        if file.tags.defs.is_empty() {
            bare.push(i);
            continue;
        }
        let first = scored.len();
        for (k, def) in file.tags.defs.iter().enumerate() {
            let mut score: f64 =
                reached_by[i][k].map_or(0.0, |(_, ids)| ids.iter().map(|&id| flow(i, id)).sum());
            if is_focus(&def.name) {
                score += 1.0;
            } else if def
                .parent
                .and_then(|p| file.tags.defs.get(p as usize))
                .is_some_and(|container| is_focus(&container.name))
            {
                // The members of a focus type (its impl, class or trait body) come with it.
                score += 0.5;
            }
            if file.focus {
                score += rank[i];
            }
            score *= factor[i];
            if score > 0.0 {
                scored.push((score, i, k));
            } else {
                rest.push((i, k));
            }
        }
        // A file's best definition ranks with the whole file, so a file used through many
        // definitions shows even when no one of them is used enough by itself.
        if let Some(best) = scored[first..]
            .iter_mut()
            .max_by(|a, b| a.0.total_cmp(&b.0))
        {
            best.0 = best.0.max(order_rank[i]);
        }
    }
    let by_file = |a: usize, b: usize| {
        order_rank[b]
            .total_cmp(&order_rank[a])
            .then_with(|| files[a].rel.cmp(files[b].rel))
    };
    let line = |i: usize, k: usize| files[i].tags.defs[k].line;
    scored.sort_by(|a, b| {
        b.0.total_cmp(&a.0)
            .then_with(|| by_file(a.1, b.1))
            .then_with(|| line(a.1, a.2).cmp(&line(b.1, b.2)))
            .then_with(|| a.2.cmp(&b.2))
    });
    rest.sort_by(|a, b| {
        by_file(a.0, b.0)
            .then_with(|| line(a.0, a.1).cmp(&line(b.0, b.1)))
            .then_with(|| a.1.cmp(&b.1))
    });
    bare.sort_by(|a, b| by_file(*a, *b));
    if exclude_unranked {
        bare.clear();
    }
    scored
        .into_iter()
        .map(|(_, file, def)| Item {
            file,
            def: Some(def),
        })
        .chain(rest.into_iter().map(|(file, def)| Item {
            file,
            def: Some(def),
        }))
        .chain(bare.into_iter().map(|file| Item { file, def: None }))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::extract::{Def, DefKind};

    fn tags(defs: &[&str], refs: &[(&str, u32)]) -> FileTags {
        FileTags {
            defs: defs
                .iter()
                .enumerate()
                .map(|(i, name)| Def {
                    name: (*name).to_owned(),
                    kind: DefKind::Function,
                    line: u32::try_from(i + 1).unwrap(),
                    end_line: u32::try_from(i + 1).unwrap(),
                    signature: format!("fn {name}()"),
                    parent: None,
                    graph: true,
                })
                .collect(),
            refs: refs.iter().map(|(n, c)| ((*n).to_owned(), *c)).collect(),
            member_refs: Vec::new(),
        }
    }

    #[test]
    fn the_most_referenced_definition_ranks_first_and_ties_are_stable() {
        let hub = tags(&["hub_function_name"], &[]);
        let a = tags(&["a_caller"], &[("hub_function_name", 3)]);
        let b = tags(&["b_caller"], &[("hub_function_name", 1), ("a_caller", 1)]);
        let lone = tags(&["lone"], &[]);
        let files = [
            RankFile {
                rel: "a.rs",
                tags: &a,
                focus: false,
            },
            RankFile {
                rel: "b.rs",
                tags: &b,
                focus: false,
            },
            RankFile {
                rel: "hub.rs",
                tags: &hub,
                focus: false,
            },
            RankFile {
                rel: "lone.rs",
                tags: &lone,
                focus: false,
            },
        ];
        let order = rank(&files, &[], false);
        assert_eq!(
            order[0],
            Item {
                file: 2,
                def: Some(0)
            }
        );
        assert_eq!(order, rank(&files, &[], false), "deterministic");
        let ranked = rank(&files, &[], true);
        assert!(
            ranked.iter().all(|item| item.file != 3),
            "lone.rs has no edge"
        );
        assert_eq!(ranked.len(), 3);
    }

    #[test]
    fn a_name_every_file_uses_links_less_than_a_rare_one() {
        // common_helper is used by every file, rare_helper_name by one: rarity favours the latter.
        let common = tags(&["common_helper"], &[]);
        let rare = tags(&["rare_helper_name"], &[]);
        let mut users = Vec::new();
        for i in 0..8 {
            let refs: Vec<(&str, u32)> = if i == 0 {
                vec![("common_helper", 1), ("rare_helper_name", 1)]
            } else {
                vec![("common_helper", 1)]
            };
            users.push(tags(&[], &refs));
        }
        let names: Vec<String> = (0..8).map(|i| format!("u{i}.rs")).collect();
        let mut files = vec![
            RankFile {
                rel: "common.rs",
                tags: &common,
                focus: false,
            },
            RankFile {
                rel: "rare.rs",
                tags: &rare,
                focus: false,
            },
        ];
        for (i, t) in users.iter().enumerate() {
            files.push(RankFile {
                rel: &names[i],
                tags: t,
                focus: i == 0,
            });
        }
        // Only u0 votes (it is the focus): most of its vote goes to the name few files use.
        let order = rank(&files, &[], true);
        assert_eq!(order[0].file, 1, "rare.rs first: {order:?}");
        // Without focus every user votes, and the name all of them use wins.
        files[2].focus = false;
        assert_eq!(rank(&files, &[], true)[0].file, 0);
    }

    #[test]
    fn test_files_rank_below_sources() {
        for rel in [
            "crates/a/tests/it.rs",
            "src/search/tests.rs",
            "src/a_tests.rs",
            "web/a.test.ts",
            "pkg/a_test.go",
            "py/test_a.py",
            "ios/StoreTests.swift",
        ] {
            assert!(is_test_path(rel), "{rel}");
        }
        for rel in ["src/lib.rs", "web/attest.ts", "pkg/contest.go"] {
            assert!(!is_test_path(rel), "{rel}");
        }
        let used = tags(&["shared_thing_name"], &[]);
        let in_test = tags(&["shared_thing_name"], &[]);
        let user = tags(&[], &[("shared_thing_name", 1)]);
        let files = [
            RankFile {
                rel: "src/tests/fixture.rs",
                tags: &in_test,
                focus: false,
            },
            RankFile {
                rel: "src/thing.rs",
                tags: &used,
                focus: false,
            },
            RankFile {
                rel: "src/user.rs",
                tags: &user,
                focus: false,
            },
        ];
        let order = rank(&files, &[], true);
        assert_eq!(order[0].file, 1, "{order:?}");
    }

    #[test]
    fn a_literal_keyword_is_never_a_linkable_name() {
        // The Kotlin grammar reads `null`, `true` and `false` as identifiers, and a misparsed
        // declaration can end up named after one.
        let misparsed = tags(&["null", "true", "false"], &[]);
        let user = tags(&[], &[("false", 1), ("null", 6), ("true", 2)]);
        let files = [
            RankFile {
                rel: "a.kt",
                tags: &misparsed,
                focus: false,
            },
            RankFile {
                rel: "b.kt",
                tags: &user,
                focus: false,
            },
        ];
        assert_eq!(rank(&files, &[], true), Vec::new());
    }

    #[test]
    fn weights_favour_focus_and_compound_names() {
        assert!(name_weight("compute_total", 1, false) > name_weight("total", 1, false));
        assert!(name_weight("total", 1, true) > name_weight("total", 1, false));
        assert!(name_weight("_hidden", 1, false) < name_weight("hidden", 1, false));
        assert!(name_weight("new", 9, false) < name_weight("new", 1, false));
        assert!(name_weight("Copy", 1, false) < name_weight("Shape", 1, false));
    }
}
