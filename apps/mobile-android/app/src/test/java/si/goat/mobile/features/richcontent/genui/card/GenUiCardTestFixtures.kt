package si.goat.mobile.features.richcontent.genui.card

import android.content.res.Configuration
import android.os.Looper
import android.view.View
import android.view.ViewGroup
import android.webkit.WebView
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.remember
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getAllSemanticsNodes
import androidx.compose.ui.semantics.getOrNull
import java.time.Duration
import org.robolectric.Shadows.shadowOf
import si.goat.mobile.core.media.GoatRichContentHost
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRouteName

/** Shared Robolectric semantics helpers and RN `fullCard()` fixture for GenUI card Compose tests. */
internal object GenUiCardTestFixtures {
    val stubHost: GoatRichContentHost = object : GoatRichContentHost {}

    fun makeNavigator(registerThreadFile: Boolean): GoatNavigator {
        val registry = GoatDestinationRegistry().apply {
            if (registerThreadFile) {
                register(GoatRouteName.ThreadFile) { _ -> }
            }
        }
        return GoatNavigator(GoatNavigationState(), registry)
    }

    @Composable
    fun WithWindowWidth(widthDp: Int, content: @Composable () -> Unit) {
        val base = LocalConfiguration.current
        val overridden = remember(base, widthDp) {
            Configuration(base).apply { screenWidthDp = widthDp }
        }
        CompositionLocalProvider(LocalConfiguration provides overridden, content = content)
    }

    fun findByTag(nodes: List<SemanticsNode>, tag: String): SemanticsNode? =
        nodes.firstOrNull { it.config.getOrNull(SemanticsProperties.TestTag) == tag }

    fun textOf(node: SemanticsNode): String =
        node.config.getOrNull(SemanticsProperties.Text).orEmpty().joinToString("") { it.text }

    fun clickTag(nodes: List<SemanticsNode>, tag: String) {
        val node = findByTag(nodes, tag) ?: throw AssertionError("Missing node with tag '$tag'")
        val click = node.config.getOrNull(SemanticsActions.OnClick)?.action
            ?: throw AssertionError("Node '$tag' is not clickable")
        click.invoke()
    }

    fun hasWebView(view: View): Boolean = when (view) {
        is WebView -> true
        is ViewGroup -> (0 until view.childCount).any { hasWebView(view.getChildAt(it)) }
        else -> false
    }

    @OptIn(ExperimentalComposeUiApi::class)
    fun collectSemanticsNodes(root: View): List<SemanticsNode> {
        Snapshot.sendApplyNotifications()
        val looper = shadowOf(Looper.getMainLooper())
        repeat(6) {
            looper.idleFor(Duration.ofMillis(16))
            Snapshot.sendApplyNotifications()
        }
        looper.idle()
        return findComposeRoots(root).flatMap { owner ->
            owner.measureAndLayoutForTest()
            owner.semanticsOwner.getAllSemanticsNodes(mergingEnabled = true)
        }
    }

    private fun findComposeRoots(view: View): List<ViewRootForTest> = when (view) {
        is ViewRootForTest -> listOf(view)
        is ViewGroup -> (0 until view.childCount).flatMap { findComposeRoots(view.getChildAt(it)) }
        else -> emptyList()
    }

    fun fullCardJson(
        cardId: String = "release-gate",
        openFilePath: String = "src/index.ts",
    ): String = """
        {
          "version": 1,
          "cardId": "$cardId",
          "title": "Release Gate",
          "subtitle": "Native card",
          "dismissible": true,
          "initialState": { "env": "staging", "retries": 2, "approved": true, "notes": "Ready", "activeTab": "controls" },
          "bindings": [
            { "kind": "value", "nodeId": "input", "stateKey": "notes", "defaultValue": "" },
            { "kind": "visibility", "nodeId": "callout", "stateKey": "approved", "op": "truthy" },
            { "kind": "disabled", "nodeId": "send", "stateKey": "approved", "op": "falsy" },
            { "kind": "text_template", "nodeId": "summary", "template": "Env {{env}} total={{total}}" },
            { "kind": "computed", "targetKey": "total", "op": "sum", "sourceKeys": ["retries"] }
          ],
          "intents": {
            "send": { "kind": "send_prompt", "promptTemplate": "Deploy {{env}}: {{notes}}" },
            "submit": { "kind": "submit_form", "title": "Release approval", "fields": ["env", "approved"] },
            "setProd": { "kind": "set_state", "stateKey": "env", "value": "production" },
            "reset": { "kind": "reset_state" },
            "copy": { "kind": "copy_text", "textTemplate": "ENV={{env}}" },
            "open": { "kind": "open_file", "relativePath": "$openFilePath", "line": 12 },
            "propose": { "kind": "run_command_proposal", "commandTemplate": "pnpm test {{env}}", "rationale": "Check first" },
            "dismiss": { "kind": "dismiss" }
          },
          "root": {
            "type": "stack",
            "id": "root",
            "children": [
              { "type": "heading", "id": "heading", "text": "Checks", "level": 2 },
              { "type": "text", "id": "summary", "text": "placeholder" },
              { "type": "badge", "id": "badge", "label": "Zero egress", "tone": "info" },
              {
                "type": "grid",
                "id": "grid",
                "columns": 4,
                "children": [
                  { "type": "metric", "id": "metric", "label": "Nodes", "value": "22", "unit": "types" },
                  { "type": "progress", "id": "progress", "value": 80, "max": 100, "label": "Readiness" }
                ]
              },
              { "type": "divider", "id": "divider", "label": "Details" },
              { "type": "spacer", "id": "spacer", "size": "compact" },
              {
                "type": "section",
                "id": "section",
                "title": "Inspection",
                "collapsible": true,
                "defaultCollapsed": false,
                "children": [
                  { "type": "key_value", "id": "key_value", "items": [{ "key": "Protocol", "value": "v1", "mono": true }] },
                  {
                    "type": "table",
                    "id": "table",
                    "caption": "Gate results",
                    "columns": [
                      { "key": "gate", "label": "Gate" },
                      { "key": "ms", "label": "ms", "align": "end", "numeric": true }
                    ],
                    "rows": [["contracts", "42"]]
                  },
                  { "type": "code", "id": "code", "language": "sh", "code": "pnpm test", "copyable": true },
                  { "type": "callout", "id": "callout", "title": "Safe", "body": "No remote content." },
                  { "type": "list", "id": "list", "style": "checklist", "items": [{ "text": "Checked", "checked": true }] }
                ]
              },
              {
                "type": "tabs",
                "id": "tabs",
                "stateKey": "activeTab",
                "tabs": [
                  {
                    "id": "controls",
                    "label": "Controls",
                    "children": [
                      { "type": "text_input", "id": "input", "label": "Notes", "stateKey": "notes", "submitIntentId": "send" },
                      {
                        "type": "select",
                        "id": "select",
                        "label": "Environment",
                        "stateKey": "env",
                        "options": [
                          { "value": "staging", "label": "Staging" },
                          { "value": "production", "label": "Production" }
                        ]
                      },
                      { "type": "toggle", "id": "toggle", "label": "Approved", "stateKey": "approved" },
                      { "type": "slider", "id": "slider", "label": "Retries", "stateKey": "retries", "min": 0, "max": 5, "step": 1 },
                      {
                        "type": "radio_group",
                        "id": "radio_group",
                        "label": "Track",
                        "stateKey": "env",
                        "options": [{ "value": "staging", "label": "Staging" }]
                      },
                      { "type": "button", "id": "send", "label": "Send", "intentId": "send", "variant": "primary" }
                    ]
                  },
                  { "id": "other", "label": "Other", "children": [{ "type": "text", "id": "other-text", "text": "Other" }] }
                ]
              },
              { "type": "button", "id": "submit", "label": "Submit", "intentId": "submit" },
              { "type": "button", "id": "set-prod", "label": "Set production", "intentId": "setProd" },
              { "type": "button", "id": "reset", "label": "Reset", "intentId": "reset" },
              { "type": "button", "id": "copy", "label": "Copy", "intentId": "copy" },
              { "type": "button", "id": "open", "label": "Open", "intentId": "open" },
              { "type": "button", "id": "propose", "label": "Draft command", "intentId": "propose" },
              { "type": "button", "id": "dismiss-intent", "label": "Dismiss card", "intentId": "dismiss" }
            ]
          }
        }
    """.trimIndent()
}
