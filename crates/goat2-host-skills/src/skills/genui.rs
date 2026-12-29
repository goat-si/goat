//! First-class built-in `genui` skill: concise authoring guide for zero-egress interactive GenUI
//! cards validated by `goat2_contracts::validate_genui_card`.
//!
//! Contains zero currency-sigil characters so downstream skill parsers never misread skill prose
//! as skill mentions.

use std::path::{Path, PathBuf};

use crate::skills::builtin::BUILTIN_SKILLS_DIR_NAME;
use crate::skills::skill_tree::{Installer, SkillFiles};

/// Canonical kebab-case slug for the built-in GenUI authoring skill.
pub const GENUI_SKILL_SLUG: &str = "genui";

/// Full `genui/SKILL.md` written to `<dataDir>/builtin-skills/genui/SKILL.md` and loadable on
/// demand via built-in skill resolution (`named_built_in_skill_body_by_name`).
///
/// Every fenced `genui` JSON example below is validated by unit tests against
/// `goat2_contracts::validate_genui_card`.
pub const GENUI_SKILL_MD: &str = r#"---
name: genui
description: Author zero-egress, CSP-safe interactive GenUI cards using fenced genui JSON blocks validated by validate_genui_card.
---

# GenUI Interactive Cards (GOAT built-in skill)

Use a fenced `genui` JSON block whenever the user benefits from an interactive decision card,
parameter form, checklist, filterable summary, or safe action confirmation rendered natively on
web and mobile. Prefer simpler Markdown tables, `mermaid`, or `chart-json` for static display.

## Top-Level Card Schema (`GenUiCardSpec`)

Emit a single JSON object inside a fenced `genui` code block:

- `version`: `1` (required)
- `cardId`: ASCII identifier (`1..=64` of `A-Z a-z 0-9 _ - .`)
- `title?`, `subtitle?`: plain text (zero HTML, zero URLs)
- `root`: root `GenUiNode`
- `initialState?`: map of `stateKey -> null | boolean | finite number | string | string[]`
- `bindings?`: array of `GenUiStateBinding`
- `intents?`: map of `intentId -> GenUiIntent`
- `dismissible?`: boolean

## Closed Tokens & Hard Limits

- **Limits**: `<= 64 KiB` serialized, `<= 256` nodes, depth `<= 8`, `<= 128` bindings, `<= 64`
  intents, `<= 128` state entries, `<= 4096` chars per string, `<= 100` items per collection.
- **Identifiers**: `1..=64` ASCII `[A-Za-z0-9_.-]`. Never use `__proto__`, `constructor`,
  `prototype`, `toString`, `valueOf`, or `hasOwnProperty`.
- **Zero-egress / CSP**: never include `http://`, `https://`, `javascript:`, `vbscript:`, `data:`,
  `blob:`, `file:`, `about:`, `url(`, `@import`, `<script`, `<iframe`, `<object`, `<embed`,
  protocol-relative `//host.tld`, or NUL bytes in any text/state/template field.
- **Workspace paths (`open_file`)**: strictly workspace-relative (`relativePath`, `1..=512` bytes,
  no leading `/` or `~`, no drive letters, no `.` or `..` segments, no URI schemes, `line?: 1..=1000000`).
- **Spacing**: `"compact" | "default" | "relaxed"` | **Direction**: `"vertical" | "horizontal"`
- **Align**: `"start" | "center" | "end" | "stretch"` | **Justify**: `"start" | "center" | "end" | "between"`
- **Tone**: `"neutral" | "muted" | "info" | "danger"` | **Button variant**: `"primary" | "secondary" | "ghost" | "danger"`
- **Text style**: `"body" | "muted" | "caption" | "mono"` | **List style**: `"unordered" | "ordered" | "checklist"`

## 22 Node Types (`type` discriminator, camelCase fields)

- **Layout (6)**:
  - `stack`: `{id, direction?, gap?, align?, justify?, wrap?, children}`
  - `grid`: `{id, columns: 1..=4, gap?, children}`
  - `section`: `{id, title, collapsible?, defaultCollapsed?, children}`
  - `divider`: `{id, label?}`
  - `spacer`: `{id, size?}`
  - `tabs`: `{id, stateKey?, tabs: [{id, label, children}]}` (1..=12 tabs)
- **Display (10)**:
  - `heading`: `{id, text, level?: 1..=3}`
  - `text`: `{id, text, style?, tone?}`
  - `badge`: `{id, label, tone?}`
  - `metric`: `{id, label, value, delta?, unit?}`
  - `key_value`: `{id, items: [{key, value, mono?}]}`
  - `table`: `{id, columns: [{key, label, align?, numeric?}], rows: string[][], caption?}`
  - `code`: `{id, code, language?, copyable?}`
  - `progress`: `{id, value, max?, label?}` (`value >= 0`, `max > 0`)
  - `callout`: `{id, title?, body, tone?}`
  - `list`: `{id, style?, items: [{text, checked?}]}`
- **Controls (6)**:
  - `button`: `{id, label, intentId, variant?, disabled?}` (`intentId` must exist in `intents`)
  - `text_input`: `{id, label, stateKey, placeholder?, multiline?, submitIntentId?}`
  - `select`: `{id, label, stateKey, options: [{value, label, description?}]}`
  - `toggle`: `{id, label, stateKey, description?}`
  - `slider`: `{id, label, stateKey, min, max, step?, unit?}` (`min < max`, `step > 0`)
  - `radio_group`: `{id, label, stateKey, options: [{value, label, description?}]}`

## 5 State Bindings (`kind`) & 8 Typed Intents (`kind`)

- **Bindings**:
  - `value`: `{nodeId, stateKey, defaultValue?}`
  - `visibility` / `disabled`: `{nodeId, stateKey, op: "truthy"|"falsy"|"equals"|"not_equals", compareTo?}`
  - `text_template`: `{nodeId, template}` (safe plain-text `{{key}}` interpolation)
  - `computed`: `{targetKey, op: "count"|"sum"|"join"|"not"|"equals"|"gt"|"lt", sourceKeys, separator?}`
- **Intents (user-gesture gated, zero auto-execution)**:
  - `send_prompt`: `{promptTemplate}`
  - `submit_form`: `{title?, fields: string[]}`
  - `set_state`: `{stateKey, value}`
  - `reset_state`: `{}`
  - `copy_text`: `{textTemplate}`
  - `open_file`: `{relativePath, line?}`
  - `run_command_proposal`: `{commandTemplate, rationale?}` (proposes command to composer; never executes)
  - `dismiss`: `{}`

## Valid Examples

### 1. Interactive Release Readiness & Action Card

```genui
{
  "version": 1,
  "cardId": "release-gate-v1",
  "title": "Release Gate",
  "subtitle": "Configure target environment and review checks before proceeding.",
  "dismissible": true,
  "initialState": { "targetEnv": "staging", "dryRun": true, "notes": "", "rolloutPct": 25 },
  "bindings": [
    { "kind": "text_template", "nodeId": "summary-text", "template": "Target: {{targetEnv}} | Rollout: {{rolloutPct}}%" },
    { "kind": "visibility", "nodeId": "prod-callout", "stateKey": "targetEnv", "op": "equals", "compareTo": "production" }
  ],
  "intents": {
    "submit_release": { "kind": "submit_form", "title": "Release configuration", "fields": ["targetEnv", "dryRun", "rolloutPct", "notes"] },
    "propose_checks": { "kind": "run_command_proposal", "commandTemplate": "pnpm check:ratchets", "rationale": "Verify repository ratchets" },
    "inspect_changelog": { "kind": "open_file", "relativePath": "docs/design/devlog/README.md", "line": 1 },
    "reset_fields": { "kind": "reset_state" }
  },
  "root": {
    "type": "stack",
    "id": "root-stack",
    "direction": "vertical",
    "gap": "default",
    "children": [
      {
        "type": "grid",
        "id": "kpi-grid",
        "columns": 2,
        "gap": "compact",
        "children": [
          { "type": "metric", "id": "tests-metric", "label": "Targeted Tests", "value": "42/42", "delta": "0 failed" },
          { "type": "progress", "id": "gate-progress", "value": 100, "max": 100, "label": "Gate readiness" }
        ]
      },
      { "type": "callout", "id": "prod-callout", "title": "Production target selected", "body": "Confirm rollback owner before approval.", "tone": "danger" },
      {
        "type": "select",
        "id": "env-select",
        "label": "Environment",
        "stateKey": "targetEnv",
        "options": [
          { "value": "staging", "label": "Staging" },
          { "value": "production", "label": "Production" }
        ]
      },
      { "type": "slider", "id": "rollout-slider", "label": "Canary percentage", "stateKey": "rolloutPct", "min": 5, "max": 100, "step": 5, "unit": "%" },
      { "type": "toggle", "id": "dry-run-toggle", "label": "Dry run only", "stateKey": "dryRun" },
      { "type": "text_input", "id": "notes-input", "label": "Release notes", "stateKey": "notes", "placeholder": "Optional summary" },
      { "type": "text", "id": "summary-text", "text": "Target: staging | Rollout: 25%", "style": "muted" },
      {
        "type": "stack",
        "id": "actions-row",
        "direction": "horizontal",
        "gap": "compact",
        "wrap": true,
        "children": [
          { "type": "button", "id": "btn-submit", "label": "Submit Decision", "intentId": "submit_release", "variant": "primary" },
          { "type": "button", "id": "btn-checks", "label": "Propose Checks", "intentId": "propose_checks", "variant": "secondary" },
          { "type": "button", "id": "btn-open", "label": "Open Devlog", "intentId": "inspect_changelog", "variant": "ghost" },
          { "type": "button", "id": "btn-reset", "label": "Reset", "intentId": "reset_fields", "variant": "ghost" }
        ]
      }
    ]
  }
}
```

### 2. Tabbed Diagnostic & Quick Action Card

```genui
{
  "version": 1,
  "cardId": "mcp-pool-status-v1",
  "title": "MCP Pool Overview",
  "initialState": { "activeTab": "summary", "severity": "info", "aCount": 2, "bCount": 3 },
  "bindings": [
    { "kind": "computed", "targetKey": "totalCount", "op": "sum", "sourceKeys": ["aCount", "bCount"] }
  ],
  "intents": {
    "ask_details": { "kind": "send_prompt", "promptTemplate": "Inspect MCP pool partition details for severity={{severity}}." },
    "copy_diag": { "kind": "copy_text", "textTemplate": "pool=active severity={{severity}}" },
    "set_warn": { "kind": "set_state", "stateKey": "severity", "value": "danger" },
    "close_card": { "kind": "dismiss" }
  },
  "root": {
    "type": "stack",
    "id": "diag-root",
    "direction": "vertical",
    "gap": "compact",
    "children": [
      {
        "type": "tabs",
        "id": "diag-tabs",
        "stateKey": "activeTab",
        "tabs": [
          {
            "id": "summary",
            "label": "Summary",
            "children": [
              {
                "type": "key_value",
                "id": "kv-meta",
                "items": [
                  { "key": "Transport", "value": "stdio-shared", "mono": true },
                  { "key": "Isolation", "value": "principal + workspace + sandbox + env-hmac" }
                ]
              },
              {
                "type": "table",
                "id": "tbl-servers",
                "columns": [
                  { "key": "name", "label": "Server" },
                  { "key": "leases", "label": "Leases", "numeric": true }
                ],
                "rows": [["docs-mcp", "3"], ["repo-mcp", "2"]]
              }
            ]
          },
          {
            "id": "checklist",
            "label": "Checklist",
            "children": [
              {
                "type": "list",
                "id": "chk-list",
                "style": "checklist",
                "items": [
                  { "text": "Zero secret values in pool keys", "checked": true },
                  { "text": "Idle teardown armed at zero leases", "checked": true }
                ]
              },
              { "type": "code", "id": "cmd-snippet", "language": "bash", "code": "cargo test --locked -p goat2-host-mcp stdio_pool", "copyable": true }
            ]
          }
        ]
      },
      { "type": "divider", "id": "diag-div" },
      {
        "type": "radio_group",
        "id": "sev-radio",
        "label": "Filter",
        "stateKey": "severity",
        "options": [
          { "value": "info", "label": "Info" },
          { "value": "danger", "label": "Critical" }
        ]
      },
      {
        "type": "stack",
        "id": "diag-actions",
        "direction": "horizontal",
        "gap": "compact",
        "children": [
          { "type": "button", "id": "btn-ask", "label": "Ask Follow-Up", "intentId": "ask_details", "variant": "primary" },
          { "type": "button", "id": "btn-copy", "label": "Copy Summary", "intentId": "copy_diag", "variant": "secondary" },
          { "type": "button", "id": "btn-close", "label": "Dismiss", "intentId": "close_card", "variant": "ghost" }
        ]
      }
    ]
  }
}
```
"#;

/// Returns the rendered body for the built-in `genui` skill.
pub fn genui_skill_md() -> String {
    GENUI_SKILL_MD.to_owned()
}

/// Atomically materializes `<dataDir>/builtin-skills/genui/SKILL.md` when missing or changed.
pub fn materialize_genui_skill(data_dir: &Path) -> Option<PathBuf> {
    let dir = data_dir
        .join(BUILTIN_SKILLS_DIR_NAME)
        .join(GENUI_SKILL_SLUG);
    Installer::new().install(
        &dir,
        &SkillFiles::from([("SKILL.md", GENUI_SKILL_MD.into())]),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::skills::builtin::{
        canonical_built_in_skill_name, is_registered_built_in_skill_name,
        named_built_in_skill_body_by_name,
    };
    use crate::skills::{GlobalSkills, SkillListOptions, TurnSkillContext};
    use goat2_contracts::genui::{GenUiCardSpec, validate_genui_card};

    /// Extracts every fenced ```` ```genui ... ``` ```` JSON block from markdown.
    fn extract_fenced_genui_blocks(markdown: &str) -> Vec<String> {
        let mut blocks = Vec::new();
        let mut in_genui = false;
        let mut current = String::new();
        for line in markdown.lines() {
            let trimmed = line.trim();
            if !in_genui {
                if trimmed == "```genui" {
                    in_genui = true;
                    current.clear();
                }
            } else if trimmed == "```" {
                in_genui = false;
                blocks.push(current.clone());
                current.clear();
            } else {
                current.push_str(line);
                current.push('\n');
            }
        }
        assert!(
            !in_genui,
            "unclosed ```genui fenced block found in GENUI_SKILL_MD"
        );
        blocks
    }

    #[test]
    fn documented_genui_skill_examples_pass_validate_genui_card() {
        let blocks = extract_fenced_genui_blocks(GENUI_SKILL_MD);
        assert!(
            blocks.len() >= 2,
            "GENUI_SKILL_MD must document at least 2 fenced genui examples, found {}",
            blocks.len()
        );
        for (idx, raw) in blocks.iter().enumerate() {
            let spec: GenUiCardSpec = serde_json::from_str(raw).unwrap_or_else(|err| {
                panic!(
                    "fenced genui example #{} failed JSON deserialization: {err}\n{raw}",
                    idx + 1
                )
            });
            validate_genui_card(&spec).unwrap_or_else(|err| {
                panic!(
                    "fenced genui example #{} ('{}') failed validate_genui_card: {err}",
                    idx + 1,
                    spec.card_id
                )
            });
        }
    }

    #[test]
    fn genui_skill_frontmatter_compactness_and_no_currency_mentions() {
        assert!(GENUI_SKILL_MD.starts_with("---\nname: genui\n"));
        assert!(
            !GENUI_SKILL_MD.contains('$'),
            "GENUI_SKILL_MD must not contain currency-sigil skill mentions"
        );
        assert!(
            GENUI_SKILL_MD.len() < 12_000,
            "GENUI_SKILL_MD should stay compact, got {} bytes",
            GENUI_SKILL_MD.len()
        );
    }

    #[test]
    fn genui_skill_is_registered_loadable_materializable_and_disableable() {
        assert!(is_registered_built_in_skill_name("genui"));
        assert_eq!(canonical_built_in_skill_name(" genui "), Some("genui"));

        let body = named_built_in_skill_body_by_name("genui", |_| true)
            .expect("genui built-in skill must be loadable by name");
        assert_eq!(body, GENUI_SKILL_MD);

        let tmp = tempfile::tempdir().unwrap();
        let path = materialize_genui_skill(tmp.path()).expect("materialize genui SKILL.md");
        assert!(path.ends_with("builtin-skills/genui/SKILL.md"));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), GENUI_SKILL_MD);

        let skills = GlobalSkills::for_data_dir(tmp.path());
        let inv = skills.list_unified(&SkillListOptions {
            include_built_in: true,
            ..Default::default()
        });
        assert!(
            inv.skills
                .iter()
                .any(|s| s.slug.as_deref() == Some("genui") && s.enabled),
            "list_unified(include_built_in: true) must register genui"
        );

        let ctx = TurnSkillContext::default();
        let injected = skills.read_for_turn_with_roots(&["genui".into()], &ctx, |_| true);
        assert!(injected.contains("<goat_skill name=\"genui\">"));
        assert!(injected.contains("release-gate-v1"));

        // Restricted session (personal_skills = false) must still load $genui on demand.
        let restricted = skills.read_for_turn_with_policy(&["genui".into()], &ctx, |_| true, false);
        assert!(restricted.contains("<goat_skill name=\"genui\">"));

        // Disabling `genui` withholds it from both listing and turn resolution.
        let disabled = vec!["genui".to_owned()];
        let disabled_ctx = TurnSkillContext {
            disabled_built_in_skills: &disabled,
            ..Default::default()
        };
        assert!(
            skills
                .read_for_turn_with_roots(&["genui".into()], &disabled_ctx, |_| true)
                .is_empty()
        );
        assert!(
            skills
                .read_for_turn_with_policy(&["genui".into()], &disabled_ctx, |_| true, false)
                .is_empty()
        );
    }
}
