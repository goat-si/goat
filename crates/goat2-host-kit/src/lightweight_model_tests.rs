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
        cand("opencode", "big-pickle"),
        cand("opencode", "gpt-5.4-mini"),
        cand("antigravity", "gemini-4-hydrogen"),
        cand("claudeAgent", "claude-haiku-5-5"),
        cand("codex", "gpt-6-luna"),
    ];
    let expected = [
        ("codex", "gpt-6-luna", Some(0)),
        ("claudeAgent", "claude-haiku-5-5", Some(1)),
        ("antigravity", "gemini-4-hydrogen", Some(2)),
        ("opencode", "gpt-5.4-mini", None),
        ("opencode", "big-pickle", None),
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
    let flash = cand("opencode", "gemini-3-flash");
    let mini = cand("grok", "gpt-5-mini");
    let heavy = cand("opencode", "big-pickle");
    for pool in [
        [heavy, mini, flash],
        [flash, mini, heavy],
        [mini, heavy, flash],
    ] {
        assert_eq!(picked(&pool).unwrap().1, "gemini-3-flash");
    }
    // Equal keys keep the pool order.
    let same = AutoCandidate {
        instance_id: "opencode-2",
        ..flash
    };
    assert_eq!(picked(&[same, flash]).unwrap().0, "opencode-2");
    assert_eq!(picked(&[flash, same]).unwrap().0, "opencode");

    // A known price comes first (cheapest first), even for a heavy model; then the caller's mark
    // and cost rank.
    let priced = |model_id, micros| AutoCandidate {
        input_cost_micros_per_mtok: Some(micros),
        ..cand("opencode", model_id)
    };
    assert_eq!(
        picked(&[flash, priced("big", 3_000_000), priced("bigger", 2_000_000)])
            .unwrap()
            .1,
        "bigger"
    );
    let marked = AutoCandidate {
        lightweight: true,
        ..cand("opencode", "zeta")
    };
    let ranked = AutoCandidate {
        cost_rank: Some(1),
        ..cand("opencode", "zz-mini")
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
        ..cand("opencode", "c-20261101")
    };
    assert!(alias_candidate.is_lightweight(), "an alias marks it light");
    // Another driver's catalog listing the same id is not the chain step (it is still light).
    assert_eq!(
        chain_step("opencode", "opencode", "gpt-6-luna", no_aliases),
        None
    );
    assert!(cand("opencode", "gpt-6-luna").is_lightweight());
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
const CLIENT_SETTINGS_TS: &str = include_str!("../../../packages/goat2-client/src/settings.ts");

/// Drops a `//` comment that runs to the end of the line.
fn without_comment(line: &str) -> &str {
    line.split_once("//").map_or(line, |(code, _)| code)
}

/// A quoted literal (either quote, optional `as const`) or `ProviderDriverKind.make(<literal>)`, else a constant
/// model.ts declares.
fn ts_value(expr: &str, constants: &BTreeMap<String, String>) -> Option<String> {
    let expr = expr.trim();
    let expr = expr.strip_suffix("as const").map_or(expr, str::trim);
    let inner = expr
        .strip_prefix("ProviderDriverKind.make(")
        .and_then(|e| e.strip_suffix(')'))
        .map_or(expr, str::trim);
    ['"', '\'']
        .iter()
        .find_map(|q| inner.strip_prefix(*q).and_then(|e| e.strip_suffix(*q)))
        .map(str::to_owned)
        .or_else(|| constants.get(expr).cloned())
}

/// The one-line `const NAME[: Type] = <literal>;` declarations of a TS source.
fn ts_constants(src: &str) -> BTreeMap<String, String> {
    let mut constants = BTreeMap::new();
    for line in src.lines().map(|l| without_comment(l).trim()) {
        let Some(rest) = line
            .strip_prefix("export const ")
            .or_else(|| line.strip_prefix("const "))
        else {
            continue;
        };
        if let Some((name, value)) = rest.split_once('=')
            && let Some(value) = ts_value(value.trim().trim_end_matches(';'), &BTreeMap::new())
        {
            let name = name.split_once(':').map_or(name, |(n, _)| n).trim();
            constants.insert(name.to_owned(), value);
        }
    }
    constants
}

/// The `[driver]: model` entries of the record a TS source exports as `name`, however its lines wrap (a later
/// duplicate key must agree with the earlier one).
fn ts_record(
    src: &str,
    name: &str,
    constants: &BTreeMap<String, String>,
) -> BTreeMap<String, String> {
    let start = src
        .find(&format!("export const {name}"))
        .unwrap_or_else(|| panic!("the source exports {name}"));
    let after = &src[start..];
    let open = after.find('=').expect("an initializer") + 1;
    let open = open + after[open..].find('{').expect("a record literal") + 1;
    let len = after[open..].find('}').expect("the record's end");
    let body: String = after[open..open + len]
        .lines()
        .map(without_comment)
        .collect::<Vec<_>>()
        .join(" ");
    let mut record = BTreeMap::new();
    for entry in body.split(',').map(str::trim).filter(|e| !e.is_empty()) {
        let (key, value) = entry
            .strip_prefix('[')
            .and_then(|e| e.split_once(']'))
            .and_then(|(k, v)| Some((k, v.trim().strip_prefix(':')?)))
            .unwrap_or_else(|| panic!("a [driver]: model entry in {name}: {entry}"));
        let key = ts_value(key, constants)
            .unwrap_or_else(|| panic!("a known driver key in {name}: {entry}"));
        let value = ts_value(value, constants)
            .unwrap_or_else(|| panic!("a known model value in {name}: {entry}"));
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
    let constants = ts_constants(MODEL_TS);
    assert_eq!(
        constants
            .get("DEFAULT_TEXT_GENERATION_MODEL")
            .map(String::as_str),
        Some(DEFAULT_TEXT_GENERATION_MODEL)
    );
    assert_eq!(
        ts_record(
            MODEL_TS,
            "DEFAULT_TEXT_GENERATION_MODEL_BY_PROVIDER",
            &constants
        ),
        rust_record(TEXT_GENERATION_MODEL_BY_DRIVER),
        "TEXT_GENERATION_MODEL_BY_DRIVER drifted from model.ts"
    );
    assert_eq!(
        ts_record(MODEL_TS, "DEFAULT_MODEL_BY_PROVIDER", &constants),
        rust_record(DEFAULT_MODEL_BY_DRIVER),
        "DEFAULT_MODEL_BY_DRIVER drifted from model.ts"
    );
}

/// The value text generation reads as Auto is the same everywhere: the Rust contract default (an unset field), the
/// Settings reset literal in packages/goat2-client and model.ts's default model and effort.
#[test]
fn the_auto_sentinel_matches_the_contract_the_client_reset_and_model_ts() {
    let constants = ts_constants(MODEL_TS);
    let effort = constants
        .get("DEFAULT_TEXT_GENERATION_REASONING_EFFORT")
        .expect("model.ts declares the default effort");
    let sentinel = goat2_contracts::ModelSelection {
        instance_id: AUTO_CHAIN[0].driver.into(),
        model: DEFAULT_TEXT_GENERATION_MODEL.into(),
        options: Some(vec![goat2_contracts::ProviderOptionSelection {
            id: "reasoningEffort".into(),
            value: goat2_contracts::ProviderOptionSelectionValue::Text(effort.clone()),
        }]),
    };
    assert_eq!(
        goat2_contracts::default_text_generation_model_selection(),
        sentinel
    );

    let start = CLIENT_SETTINGS_TS
        .find("export const DEFAULT_TEXT_GENERATION_MODEL_SELECTION")
        .expect("goat2-client exports the reset value");
    let block = &CLIENT_SETTINGS_TS[start..];
    let block = &block[..block.find("};").expect("the literal's end")];
    let field = |text: &str, name: &str| -> Option<String> {
        let rest = text.split_once(&format!("{name}:"))?.1.trim_start();
        let quote = rest.chars().next().filter(|c| matches!(c, '"' | '\''))?;
        rest[1..].split(quote).next().map(str::to_owned)
    };
    let options = block.split_once("options:").expect("reset options").1;
    assert_eq!(
        [
            field(block, "instanceId"),
            field(block, "model"),
            field(options, "id"),
            field(options, "value"),
        ],
        [
            Some(AUTO_CHAIN[0].driver.to_owned()),
            Some(DEFAULT_TEXT_GENERATION_MODEL.to_owned()),
            Some("reasoningEffort".to_owned()),
            Some(effort.clone()),
        ],
        "packages/goat2-client DEFAULT_TEXT_GENERATION_MODEL_SELECTION drifted from the contract default"
    );
}

/// The parser reads model.ts's record through harmless reformatting (quotes, `as const`, wrapped lines,
/// comments) and still sees a changed model.
#[test]
fn the_drift_parser_survives_reformatting() {
    let src = "const CODEX = ProviderDriverKind.make('codex');\n\
               export const LIGHT: string = 'gpt-6-luna' as const; // light\n\
               export const BY_DRIVER: Partial<Record<ProviderDriverKind, string>> =\n\
               {\n\
                 [CODEX]:\n    LIGHT, // the default\n\
                 [ProviderDriverKind.make(\"claudeAgent\")]: \"claude-haiku-5-5\" as const,\n\
                 // a comment line\n\
                 [ProviderDriverKind.make('omo')]: 'default', [ProviderDriverKind.make('omo')]: 'default'\n\
               };\n";
    let constants = ts_constants(src);
    assert_eq!(
        ts_record(src, "BY_DRIVER", &constants),
        rust_record(&[
            ("codex", "gpt-6-luna"),
            ("claudeAgent", "claude-haiku-5-5"),
            ("omo", "default"),
        ])
    );
    let changed = src.replace("claude-haiku-5-5", "claude-haiku-6-0");
    assert_ne!(
        ts_record(&changed, "BY_DRIVER", &constants),
        rust_record(&[
            ("codex", "gpt-6-luna"),
            ("claudeAgent", "claude-haiku-5-5"),
            ("omo", "default"),
        ])
    );
}

#[test]
fn drivers_that_keep_their_configured_model() {
    for driver in ["omo", "pi", "muse", "fx", "acpRegistry"] {
        assert!(keeps_configured_model(driver), "{driver}");
    }
    for driver in [
        "codex",
        "claudeAgent",
        "antigravity",
        "opencode",
        "opencode",
        "grok",
        "aside",
        "custom",
    ] {
        assert!(!keeps_configured_model(driver), "{driver}");
    }
}
