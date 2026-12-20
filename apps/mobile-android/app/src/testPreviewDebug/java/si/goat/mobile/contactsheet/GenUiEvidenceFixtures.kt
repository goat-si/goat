package si.goat.mobile.contactsheet

/**
 * Deterministic GenUI interactive card fixtures for [RichContentEvidenceTest] Light/Dark contact
 * sheet shots (`a12-genui-*`).
 */
internal object GenUiEvidenceFixtures {

    val LAYOUT_MARKDOWN: String = wrapGenUi(
        """
        {
          "version": 1,
          "cardId": "ev-layout",
          "title": "Release layout",
          "subtitle": "Stack, grid, section, divider, spacer, tabs",
          "dismissible": true,
          "initialState": { "activeTab": "plan" },
          "root": {
            "type": "stack",
            "id": "root",
            "gap": "default",
            "children": [
              {
                "type": "grid",
                "id": "g",
                "columns": 2,
                "children": [
                  { "type": "metric", "id": "m1", "label": "Shards", "value": "8", "unit": "green" },
                  { "type": "metric", "id": "m2", "label": "Duration", "value": "42", "unit": "sec" }
                ]
              },
              { "type": "divider", "id": "div", "label": "Sections" },
              { "type": "spacer", "id": "sp", "size": "compact" },
              {
                "type": "section",
                "id": "sec",
                "title": "Deployment stages",
                "collapsible": true,
                "defaultCollapsed": false,
                "children": [
                  { "type": "text", "id": "sec-t", "text": "Canary rollout at 10% traffic." }
                ]
              },
              {
                "type": "tabs",
                "id": "tabs",
                "stateKey": "activeTab",
                "tabs": [
                  {
                    "id": "plan",
                    "label": "Plan",
                    "children": [
                      { "type": "text", "id": "p-t", "text": "Build, sign, and verify APK checksums." }
                    ]
                  },
                  {
                    "id": "rollback",
                    "label": "Rollback",
                    "children": [
                      { "type": "text", "id": "r-t", "text": "Revert to previous tagged release." }
                    ]
                  }
                ]
              }
            ]
          }
        }
        """.trimIndent(),
    )

    val DISPLAY_MARKDOWN: String = wrapGenUi(
        """
        {
          "version": 1,
          "cardId": "ev-display",
          "title": "Gate telemetry",
          "subtitle": "All 10 display node types",
          "root": {
            "type": "stack",
            "id": "root",
            "gap": "compact",
            "children": [
              { "type": "heading", "id": "h1", "text": "Build verification", "level": 2 },
              { "type": "text", "id": "t1", "text": "Zero-egress native card rendered in Compose.", "style": "muted" },
              { "type": "badge", "id": "b1", "label": "Verified v1", "tone": "info" },
              { "type": "metric", "id": "m1", "label": "Pass rate", "value": "99.4", "unit": "%", "delta": "+0.3%" },
              {
                "type": "key_value",
                "id": "kv",
                "items": [
                  { "key": "Commit", "value": "99436a44", "mono": true },
                  { "key": "Target", "value": "API 34" }
                ]
              },
              {
                "type": "table",
                "id": "tbl",
                "caption": "Suite timings",
                "columns": [
                  { "key": "suite", "label": "Suite" },
                  { "key": "ms", "label": "Time (ms)", "align": "end", "numeric": true }
                ],
                "rows": [
                  ["Validator", "18"],
                  ["Runtime", "12"]
                ]
              },
              { "type": "code", "id": "code", "language": "sh", "code": "./gradlew testPreviewDebugUnitTest", "copyable": true },
              { "type": "progress", "id": "prog", "value": 84, "max": 100, "label": "Rollout readiness" },
              { "type": "callout", "id": "call", "title": "Heads up", "body": "Staging keys expire in 2 hours.", "tone": "danger" },
              {
                "type": "list",
                "id": "lst",
                "style": "checklist",
                "items": [
                  { "text": "Core validator green", "checked": true },
                  { "text": "Remote build gate", "checked": false }
                ]
              }
            ]
          }
        }
        """.trimIndent(),
    )

    /** Includes enabled buttons (follow-up, copy) AND an `open_file` button disabled for lack of a handler. */
    val INPUTS_MARKDOWN: String = wrapGenUi(
        """
        {
          "version": 1,
          "cardId": "ev-inputs",
          "title": "Release controls",
          "subtitle": "Interactive nodes and capability gating",
          "dismissible": true,
          "initialState": { "notes": "Green across 9 locales", "env": "staging", "approved": true, "retries": 3, "track": "beta" },
          "intents": {
            "send": { "kind": "send_prompt", "promptTemplate": "Deploy {{env}}: {{notes}}" },
            "propose": { "kind": "run_command_proposal", "commandTemplate": "scripts/release.sh {{env}}" },
            "open": { "kind": "open_file", "relativePath": "docs/release.md", "line": 10 },
            "copy": { "kind": "copy_text", "textTemplate": "ENV={{env}} RETRIES={{retries}}" },
            "reset": { "kind": "reset_state" }
          },
          "root": {
            "type": "stack",
            "id": "root",
            "gap": "compact",
            "children": [
              { "type": "text_input", "id": "ti", "label": "Release note", "stateKey": "notes", "placeholder": "Add note", "submitIntentId": "send" },
              {
                "type": "select",
                "id": "sel",
                "label": "Environment",
                "stateKey": "env",
                "options": [
                  { "value": "staging", "label": "Staging", "description": "Internal QA" },
                  { "value": "production", "label": "Production", "description": "Public rollout" }
                ]
              },
              { "type": "toggle", "id": "tog", "label": "Approve release", "stateKey": "approved", "description": "Required before send" },
              { "type": "slider", "id": "sld", "label": "Retries", "stateKey": "retries", "min": 0, "max": 5, "step": 1, "unit": "x" },
              {
                "type": "radio_group",
                "id": "rad",
                "label": "Track",
                "stateKey": "track",
                "options": [
                  { "value": "beta", "label": "Beta", "description": "Early testers" },
                  { "value": "stable", "label": "Stable", "description": "All users" }
                ]
              },
              {
                "type": "stack",
                "id": "actions",
                "direction": "horizontal",
                "wrap": true,
                "gap": "compact",
                "children": [
                  { "type": "button", "id": "btn-send", "label": "Send", "intentId": "send", "variant": "primary" },
                  { "type": "button", "id": "btn-open", "label": "Open file", "intentId": "open", "variant": "secondary" },
                  { "type": "button", "id": "btn-copy", "label": "Copy", "intentId": "copy", "variant": "ghost" },
                  { "type": "button", "id": "btn-reset", "label": "Reset", "intentId": "reset", "variant": "danger" }
                ]
              }
            ]
          }
        }
        """.trimIndent(),
    )

    val STREAMING_SKELETON_MARKDOWN: String =
        "```genui title=\"Deploy plan\"\n{\"version\":1,\"cardId\":\"ev-stream\",\"root\":{\"type\":\"stack\""

    val STREAMING_PREVIEW_MARKDOWN: String =
        "```genui title=\"Deploy plan\"\n" +
            """{"version":1,"cardId":"ev-preview","title":"Deploy plan","subtitle":"Streaming preview (non-interactive)","dismissible":true,"intents":{"copy":{"kind":"copy_text","textTemplate":"ok"}},"root":{"type":"stack","id":"r","children":[{"type":"progress","id":"p","value":60,"max":100,"label":"Generating checklist"},{"type":"button","id":"b","label":"Copy summary","intentId":"copy","variant":"primary"}]}}"""

    val INVALID_FALLBACK_MARKDOWN: String =
        "```genui\n{\"version\":99,\"cardId\":\"broken\",\"root\":{\"type\":\"unknown_widget\"}}\n```"

    /**
     * 8 cards inside a collapsed `<details>` fold spend the entire 8-card message budget while
     * staying compact on screen, so the 9th card immediately below renders visibly as a code block.
     */
    val OVER_BUDGET_MARKDOWN: String = buildString {
        append("<details>\n<summary>Earlier cards (8 of 8 budget used)</summary>\n\n")
        for (i in 1..8) {
            append("```genui\n")
            append("""{"version":1,"cardId":"b$i","root":{"type":"text","id":"t","text":"Card $i"}}""")
            append("\n```\n\n")
        }
        append("</details>\n\n")
        append("Ninth card exceeds the 8-card budget and stays a read-only code block:\n\n")
        append("```genui\n")
        append("""{"version":1,"cardId":"card-9","title":"Over budget","root":{"type":"text","id":"t","text":"Rendered as code"}}""")
        append("\n```")
    }

    private fun wrapGenUi(json: String): String = "```genui\n$json\n```"
}
