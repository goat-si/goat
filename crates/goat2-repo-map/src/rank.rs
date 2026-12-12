//! Ranking: a PageRank over the files, where a file that references a name links to every other
//! file defining it, then each file's rank spread over the definitions it uses.
//!
//! Edge weight from a referencing file to a defining file is `sqrt(uses)` times the name's rarity
//! (`ln(files / files referencing it)`, so names every file uses, like `map` or `new`, carry little),
//! x10 for a focus identifier, x10 for a long compound name (`snake_case`/`camelCase`, 8+
//! characters), x0.1 for a `_private` name or one defined in more than five files, and x50 when the
//! referencing file is a focus file. Names defined in more than [MAX_DEFINERS] files link nothing.
//! The teleport vector favours focus files and files defining or named after a focus identifier
//! (uniform without focus). Definitions in test files rank at a tenth. The iteration is bounded
//! and deterministic.

use std::collections::{HashMap, HashSet};

use crate::extract::FileTags;

const DAMPING: f64 = 0.85;
const MAX_ITERATIONS: usize = 100;
const TOLERANCE: f64 = 1e-9;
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
    if name.starts_with('_') {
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
/// A file's vote for a name reaches every other file defining it with the same weight, so the
/// iteration runs over names: each round sums the votes per name, then hands each defining file the
/// sum minus its own vote. That costs the number of uses plus definitions per round, not their product.
pub(crate) fn rank(
    files: &[RankFile<'_>],
    focus_idents: &[String],
    exclude_unranked: bool,
) -> Vec<Item> {
    let n = files.len();
    if n == 0 {
        return Vec::new();
    }
    let focus: HashSet<String> = focus_idents.iter().map(|s| s.to_lowercase()).collect();
    let is_focus = |name: &str| !focus.is_empty() && focus.contains(&name.to_lowercase());

    // Names by id and the files defining each, in file order.
    let mut ids: HashMap<&str, usize> = HashMap::new();
    let mut names: Vec<&str> = Vec::new();
    let mut definers: Vec<Vec<usize>> = Vec::new();
    for (i, file) in files.iter().enumerate() {
        for def in file.tags.defs.iter().filter(|d| d.graph) {
            let id = *ids.entry(def.name.as_str()).or_insert_with(|| {
                names.push(def.name.as_str());
                definers.push(Vec::new());
                definers.len() - 1
            });
            if definers[id].last() != Some(&i) {
                definers[id].push(i);
            }
        }
    }
    let defines = |file: usize, id: usize| definers[id].binary_search(&file).is_ok();
    // Per file: the linking names it uses, with `sqrt(plain) + MEMBER_FACTOR * sqrt(member)`.
    let mut uses: Vec<Vec<(usize, f64)>> = files
        .iter()
        .enumerate()
        .map(|(r, file)| {
            let mut by_id: Vec<(usize, f64)> = Vec::new();
            for (list, factor) in [
                (&file.tags.refs, 1.0),
                (&file.tags.member_refs, MEMBER_FACTOR),
            ] {
                for (name, count) in list {
                    let Some(&id) = ids.get(name.as_str()) else {
                        continue;
                    };
                    let others = definers[id].len() - usize::from(defines(r, id));
                    if others > 0 && definers[id].len() <= MAX_DEFINERS {
                        by_id.push((id, factor * f64::from(*count).sqrt()));
                    }
                }
            }
            by_id.sort_by_key(|(id, _)| *id);
            by_id.dedup_by(|later, kept| {
                if later.0 == kept.0 {
                    kept.1 += later.1;
                    true
                } else {
                    false
                }
            });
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
            *weight *= name_weight(name, definers[*id].len(), is_focus(name)) * rarity;
            if files[r].focus {
                *weight *= 50.0;
            }
            out_weight[r] += *weight * (definers[*id].len() - usize::from(defines(r, *id))) as f64;
        }
    }
    // Per file: the linking names it defines, with its own vote weight for each (subtracted from
    // what it receives: a file never votes for itself).
    let defined: Vec<Vec<(usize, f64)>> = files
        .iter()
        .enumerate()
        .map(|(d, file)| {
            let mut list: Vec<(usize, f64)> = file
                .tags
                .defs
                .iter()
                .filter(|def| def.graph)
                .filter_map(|def| ids.get(def.name.as_str()).copied())
                .filter(|id| definers[*id].len() <= MAX_DEFINERS)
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
    // What each definition receives: the votes for its name, less its own file's.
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
        for (k, def) in file.tags.defs.iter().enumerate() {
            let mut score = match ids.get(def.name.as_str()) {
                Some(&id) if def.graph && definers[id].len() <= MAX_DEFINERS => flow(i, id),
                _ => 0.0,
            };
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
    fn weights_favour_focus_and_compound_names() {
        assert!(name_weight("compute_total", 1, false) > name_weight("total", 1, false));
        assert!(name_weight("total", 1, true) > name_weight("total", 1, false));
        assert!(name_weight("_hidden", 1, false) < name_weight("hidden", 1, false));
        assert!(name_weight("new", 9, false) < name_weight("new", 1, false));
    }
}
