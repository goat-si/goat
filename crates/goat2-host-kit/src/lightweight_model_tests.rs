use std::collections::BTreeMap;

use super::*;

fn cand<'a>(driver: &'a str, model_id: &'a str) -> AutoCandidate<'a> {
    AutoCandidate {
        driver,
        instance_id: driver,
        model_id,
        ..AutoCandidate::default()
    }
}

/// The picked (instance, model) and whether a chain step (its index) chose it.
fn picked(pool: &[AutoCandidate<'_>]) -> Option<(String, String, Option<usize>)> {
    pick_auto(pool).map(|(at, choice)| {
        let c = &pool[at];
        let step = match choice {
            AutoChoice::Chain { index, .. } => Some(index),
            AutoChoice::LowestTier => None,
        };
        (c.instance_id.to_owned(), c.model_id.to_owned(), step)
    })
}

#[test]
fn the_chain_ranks_luna_then_haiku_then_hydrogen_then_light_then_heavy() {
    let mut pool = vec![
        cand("cursor", "composer-2"),
        cand("cursor", "gpt-5.4-mini"),
        cand("antigravity", "gemini-4-hydrogen"),
        cand("claudeAgent", "claude-haiku-5-5"),
        cand("codex", "gpt-6-luna"),
    ];
    let expected = [
        ("codex", "gpt-6-luna", Some(0)),
        ("claudeAgent", "claude-haiku-5-5", Some(1)),
        ("antigravity", "gemini-4-hydrogen", Some(2)),
        ("cursor", "gpt-5.4-mini", None),
        ("cursor", "composer-2", None),
    ];
    for (instance, model, step) in expected {
        assert_eq!(
            picked(&pool),
            Some((instance.to_owned(), model.to_owned(), step))
        );
        let at = pool.iter().position(|c| c.model_id == model).unwrap();
        pool.remove(at);
    }
    assert_eq!(picked(&pool), None);
}

#[test]
fn ties_are_deterministic() {
    // The same chain step on two instances: the earlier candidate wins, whatever the ids.
    let work = AutoCandidate {
        instance_id: "codex-work",
        ..cand("codex", "gpt-6-luna")
    };
    let default = cand("codex", "openai.gpt-6-luna");
    assert_eq!(picked(&[work, default]).unwrap().0, "codex-work");
    assert_eq!(picked(&[default, work]).unwrap().0, "codex");

    // A later chain step never beats an earlier one, wherever it sits in the pool.
    let haiku = cand("claudeAgent", "claude-haiku-5-5");
    let hydrogen = cand("antigravity", "gemini-4-hydrogen");
    assert_eq!(picked(&[hydrogen, haiku]).unwrap().2, Some(1));

    // Lowest tier without prices: light before heavy, then by id, in either pool order.
    let flash = cand("cursor", "gemini-3-flash");
    let mini = cand("grok", "gpt-5-mini");
    let heavy = cand("cursor", "composer-2");
    for pool in [
        [heavy, mini, flash],
        [flash, mini, heavy],
        [mini, heavy, flash],
    ] {
        assert_eq!(picked(&pool).unwrap().1, "gemini-3-flash");
    }
    // Equal keys keep the pool order.
    let same = AutoCandidate {
        instance_id: "cursor-2",
        ..flash
    };
    assert_eq!(picked(&[same, flash]).unwrap().0, "cursor-2");
    assert_eq!(picked(&[flash, same]).unwrap().0, "cursor");

    // A known price comes first (cheapest first), even for a heavy model; then the caller's mark
    // and cost rank.
    let priced = |model_id, micros| AutoCandidate {
        input_cost_micros_per_mtok: Some(micros),
        ..cand("cursor", model_id)
    };
    assert_eq!(
        picked(&[flash, priced("big", 3_000_000), priced("bigger", 2_000_000)])
            .unwrap()
            .1,
        "bigger"
    );
    let marked = AutoCandidate {
        lightweight: true,
        ..cand("cursor", "zeta")
    };
    let ranked = AutoCandidate {
        cost_rank: Some(1),
        ..cand("cursor", "zz-mini")
    };
    assert_eq!(picked(&[heavy, marked]).unwrap().1, "zeta");
    assert_eq!(picked(&[mini, ranked]).unwrap().1, "zz-mini");
}

#[test]
fn the_chain_matches_aliases_vendor_prefixes_and_case_for_its_driver_only() {
    let no_aliases: &[String] = &[];
    for id in [
        "claude-haiku-5-5",
        "claude-haiku-5.5",
        "anthropic.Claude-Haiku-5-5",
        " claude-haiku-5-5 ",
    ] {
        assert_eq!(
            chain_step("claudeAgent", "claudeAgent", id, no_aliases).map(|s| s.0),
            Some(1),
            "{id}"
        );
    }
    // A catalog that lists the model under a dated slug still matches through its alias.
    let aliases = vec!["claude-haiku-5-5".to_owned()];
    assert_eq!(
        chain_step(
            "claudeAgent",
            "claude-work",
            "claude-haiku-5-5-20261101",
            &aliases
        )
        .map(|s| s.0),
        Some(1)
    );
    let alias_candidate = AutoCandidate {
        aliases: &aliases,
        ..cand("cursor", "c-20261101")
    };
    assert!(alias_candidate.is_lightweight(), "an alias marks it light");
    // Another driver's catalog listing the same id is not the chain step (it is still light).
    assert_eq!(
        chain_step("cursor", "cursor", "gpt-6-luna", no_aliases),
        None
    );
    assert!(cand("cursor", "gpt-6-luna").is_lightweight());
    // The default instance named after the driver matches too; a longer id does not.
    assert_eq!(
        chain_step("custom", "antigravity", "antigravity-hydrogen", no_aliases).map(|s| s.0),
        Some(2)
    );
    assert_eq!(
        chain_step("codex", "codex", "gpt-6-luna-pro", no_aliases),
        None
    );
}

#[test]
fn chain_reasons_are_the_dreaming_telemetry_ids() {
    let reasons: Vec<String> = AUTO_CHAIN
        .iter()
        .enumerate()
        .map(|(i, step)| step.reason(i))
        .collect();
    assert_eq!(
        reasons,
        [
            "priority_1_gpt_6_luna",
            "priority_2_claude_haiku_5_5",
            "priority_3_gemini_4_hydrogen"
        ]
    );
}

#[test]
fn every_chain_model_is_a_light_chat_model_led_by_its_driver_s_light_text_model() {
    for step in AUTO_CHAIN {
        assert!(!step.models.is_empty(), "{step:?}");
        for model in step.models {
            assert!(
                is_lightweight_model_id(model) && is_chat_model_id(model),
                "{model}"
            );
        }
        if let Some(text) =
            text_generation_model(step.driver).filter(|m| is_lightweight_model_id(m))
        {
            assert_eq!(step.models[0], text, "{step:?}");
        }
    }
    // Auto's first step is the background model a settings file without the field reads as.
    let default = goat2_contracts::default_text_generation_model_selection();
    assert_eq!(
        (default.instance_id.as_str(), default.model.as_str()),
        (AUTO_CHAIN[0].driver, AUTO_CHAIN[0].models[0])
    );
}

const MODEL_TS: &str = include_str!("../../../packages/contracts/src/model.ts");

/// A string literal or `ProviderDriverKind.make("x")`, else a constant declared in model.ts.
fn ts_value(expr: &str, constants: &BTreeMap<String, String>) -> Option<String> {
    let expr = expr.trim();
    let literal = expr
        .strip_prefix("ProviderDriverKind.make(")
        .and_then(|e| e.strip_suffix(')'))
        .unwrap_or(expr);
    match literal.strip_prefix('"').and_then(|e| e.strip_suffix('"')) {
        Some(text) => Some(text.to_owned()),
        None => constants.get(expr).cloned(),
    }
}

/// model.ts's one-line `const NAME = <literal>;` declarations.
fn ts_constants() -> BTreeMap<String, String> {
    let mut constants = BTreeMap::new();
    for line in MODEL_TS.lines().map(str::trim) {
        let Some(rest) = line
            .strip_prefix("export const ")
            .or_else(|| line.strip_prefix("const "))
        else {
            continue;
        };
        if let Some((name, value)) = rest.split_once(" = ")
            && let Some(value) = ts_value(value.trim_end_matches(';'), &BTreeMap::new())
        {
            constants.insert(name.to_owned(), value);
        }
    }
    constants
}

/// The `[driver]: model` entries of the record model.ts exports as `name` (a later duplicate key
/// must agree with the earlier one).
fn ts_record(name: &str, constants: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    let start = MODEL_TS
        .find(&format!("export const {name}:"))
        .unwrap_or_else(|| panic!("model.ts exports {name}"));
    let body = &MODEL_TS[start..];
    let open = body.find("= {").expect("a record literal") + 3;
    let len = body[open..].find("};").expect("the record's end");
    let mut record = BTreeMap::new();
    for line in body[open..open + len].lines().map(str::trim) {
        if line.is_empty() || line.starts_with("//") {
            continue;
        }
        let (key, value) = line
            .trim_end_matches(',')
            .split_once("]: ")
            .unwrap_or_else(|| panic!("a one-line [driver]: model entry in {name}: {line}"));
        let key = ts_value(key.trim_start_matches('['), constants)
            .unwrap_or_else(|| panic!("a known driver key in {name}: {line}"));
        let value = ts_value(value, constants)
            .unwrap_or_else(|| panic!("a known model value in {name}: {line}"));
        if let Some(earlier) = record.insert(key.clone(), value.clone()) {
            assert_eq!(
                earlier, value,
                "{name} lists {key} twice with different models"
            );
        }
    }
    record
}

fn rust_record(table: &[(&str, &str)]) -> BTreeMap<String, String> {
    let record: BTreeMap<String, String> = table
        .iter()
        .map(|(d, m)| ((*d).to_owned(), (*m).to_owned()))
        .collect();
    assert_eq!(record.len(), table.len(), "a driver listed twice");
    record
}

/// Drift guard: the tables here and packages/contracts/src/model.ts list the same models, so a
/// model change is one edit in each (this test names the side that is behind).
#[test]
fn the_tables_match_packages_contracts_model_ts() {
    let constants = ts_constants();
    assert_eq!(
        constants
            .get("DEFAULT_TEXT_GENERATION_MODEL")
            .map(String::as_str),
        Some(DEFAULT_TEXT_GENERATION_MODEL)
    );
    assert_eq!(
        ts_record("DEFAULT_TEXT_GENERATION_MODEL_BY_PROVIDER", &constants),
        rust_record(TEXT_GENERATION_MODEL_BY_DRIVER),
        "TEXT_GENERATION_MODEL_BY_DRIVER drifted from model.ts"
    );
    assert_eq!(
        ts_record("DEFAULT_MODEL_BY_PROVIDER", &constants),
        rust_record(DEFAULT_MODEL_BY_DRIVER),
        "DEFAULT_MODEL_BY_DRIVER drifted from model.ts"
    );
}
