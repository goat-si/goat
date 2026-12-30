package si.goat.mobile.features.threads.detail

import java.util.Locale
import java.util.UUID
import org.json.JSONObject
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.liveview.overlay.Wave11FBrowserTab
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserTabOwner
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.mapObjects
import si.goat.mobile.features.settings.optNullableString
import si.goat.mobile.features.settings.optTextList
import si.goat.mobile.features.threads.ComposerSuggestion
import si.goat.mobile.features.threads.SuggestionTrigger

/** An app of the computer and its open windows, for `@app:` and `@window:`. */
internal data class DesktopTarget(
    val bundleId: String,
    val name: String,
    val aliases: List<String> = emptyList(),
    /** Window ids and titles. */
    val windows: List<Pair<String, String>> = emptyList(),
)

/** Menu rows, and the context record each one sends. */
internal data class MentionTargets(
    val suggestions: List<ComposerSuggestion> = emptyList(),
    val records: Map<String, ComposerContextWireRecord> = emptyMap(),
)

internal object ComposerDesktopTargets {
    /** What a context record can hold. A cut address would open another page. */
    private const val MAX_URL_CHARS = 2_048

    /** The apps used in this thread and the running and installed ones, or null when the computer answered neither. */
    suspend fun load(coreClient: GoatCoreClient, environmentId: String, rawThreadId: String): List<DesktopTarget>? {
        val used = coreClient.settingsSuite.listComputerUseApps(environmentId, rawThreadId) as? M4CResult.Success
        val params = JSONObject().apply { if (rawThreadId.isNotBlank()) put("threadId", rawThreadId) }
        val listed = runCatching {
            (coreClient as? LiveViewHostRpc)?.performLiveViewRpc(environmentId, "list_desktop_apps", params, "crq-${UUID.randomUUID()}")
        }.getOrNull() as? CoreValueResult.Success
        if (used == null && listed == null) return null
        val byId = LinkedHashMap<String, DesktopTarget>()
        for (app in used?.value?.apps.orEmpty()) {
            val bundleId = app.bundleId?.trim()?.ifEmpty { null } ?: app.app.trim().ifEmpty { continue }
            byId.putIfAbsent(bundleId.lowercase(Locale.ROOT), DesktopTarget(bundleId, app.app.trim().ifEmpty { bundleId }))
        }
        for (app in listed?.let { parse(it.value) }.orEmpty()) {
            // The list knows the windows and the other names of an app that was used here before.
            byId.merge(app.bundleId.lowercase(Locale.ROOT), app) { known, more -> known.copy(aliases = more.aliases + more.name, windows = more.windows) }
        }
        return byId.values.toList()
    }

    /** `list_desktop_apps` (`DesktopAppEntry` of desktop_apps.rs). */
    fun parse(rawJson: String): List<DesktopTarget> {
        val root = runCatching { JSONObject(rawJson) }.getOrNull() ?: return emptyList()
        return (root.optJSONObject("desktopApps") ?: root).optJSONArray("apps").mapObjects { app ->
            val id = app.optNullableString("id")?.trim().orEmpty()
            val name = app.optNullableString("name")?.trim()?.ifEmpty { null } ?: app.optNullableString("app")?.trim()?.ifEmpty { null } ?: id
            val bundleId = (app.optNullableString("bundleId") ?: app.optNullableString("appBundleId"))?.trim()?.ifEmpty { null } ?: id.ifEmpty { name }
            if (bundleId.isEmpty()) return@mapObjects null
            val windows = app.optJSONArray("windows").mapObjects { window ->
                val title = window.optNullableString("title")?.trim()?.ifEmpty { null } ?: return@mapObjects null
                val windowId = window.optLong("windowId", -1L).takeIf { it >= 0L } ?: return@mapObjects null
                windowId.toString() to title
            }
            DesktopTarget(bundleId, name.ifEmpty { bundleId }, app.optTextList("aliases"), windows)
        }
    }

    fun mentions(apps: List<DesktopTarget>): MentionTargets {
        val rows = ArrayList<ComposerSuggestion>()
        val records = LinkedHashMap<String, ComposerContextWireRecord>()
        fun add(id: String, title: String, subtitle: String, record: ComposerContextWireRecord, aliases: List<String> = emptyList()) {
            if (records.putIfAbsent(id, record) == null) rows += ComposerSuggestion(id, SuggestionTrigger.MENTION, ComposerContextWire.link(record), title, subtitle, aliases)
        }
        for (app in apps) {
            add(
                "app:${app.bundleId}", app.name, app.bundleId,
                ComposerContextWireRecord.App(ComposerContextWire.mentionId("app", app.bundleId), app.bundleId, app.name),
                app.aliases,
            )
            for ((windowId, title) in app.windows) {
                val target = "${app.bundleId}:$windowId"
                add(
                    "window:$target", title, app.name,
                    ComposerContextWireRecord.Window(ComposerContextWire.mentionId("window", target), app.bundleId, windowId, app.name, title),
                )
            }
        }
        return MentionTargets(rows, records)
    }

    /** The open tabs of a thread that have an address, as on the web. The host leaves it out for a tab the person opened. */
    fun tabMentions(tabs: List<Wave11FBrowserTab>): MentionTargets {
        val offered = tabs.mapNotNull { tab ->
            if (tab.owner != RemoteBrowserTabOwner.AGENT) return@mapNotNull null
            val url = tab.url?.trim()?.takeIf { it.length in 1..MAX_URL_CHARS } ?: return@mapNotNull null
            val title = tab.title?.trim()?.ifEmpty { null } ?: url
            val record = ComposerContextWireRecord.Tab(ComposerContextWire.mentionId("tab", tab.tabId), tab.tabId, title, url)
            ComposerSuggestion("tab:${tab.tabId}", SuggestionTrigger.MENTION, ComposerContextWire.link(record), title, url) to record
        }
        return MentionTargets(offered.map { it.first }, offered.associate { (row, record) -> row.id to record })
    }
}
