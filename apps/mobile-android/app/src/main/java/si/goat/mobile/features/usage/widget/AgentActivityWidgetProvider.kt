package si.goat.mobile.features.usage.widget

import android.Manifest
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.appwidget.AppWidgetManager
import android.appwidget.AppWidgetProvider
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.SharedPreferences
import android.content.pm.PackageManager
import android.content.res.ColorStateList
import android.content.res.Configuration
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.view.View
import android.widget.RemoteViews
import androidx.activity.ComponentActivity
import androidx.core.content.ContextCompat
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.lifecycleScope
import androidx.lifecycle.repeatOnLifecycle
import java.net.URLEncoder
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.BuildConfig
import si.goat.mobile.R
import si.goat.mobile.app.MainActivity
import si.goat.mobile.core.auth.AppPreferences
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.InboxItemKind
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.features.threads.ThreadListStatus
import si.goat.mobile.navigation.GoatDeepLink

const val AGENT_ACTIVITY_WIDGET_PREFS_NAME: String = "si.goat.mobile.agent_activity_widget"
const val AGENT_ACTIVITY_STALE_AFTER_MS: Long = 15L * 60_000L
const val AGENT_ACTIVITY_RECENT_END_MS: Long = 10L * 60_000L
const val AGENT_ACTIVITY_MAX_ROWS: Int = 4
const val AGENT_ACTIVITY_COALESCE_DEBOUNCE_MS: Long = 350L

/**
 * Canonical agent activity phase matching RN `widgets/AgentActivity.tsx` and iOS
 * `LocalAgentActivityModels.swift` (`U-P0-9`).
 */
enum class AgentActivityPhase(
    val wireName: String,
    val priority: Int,
    val statusLabel: String,
    val isActive: Boolean,
) {
    WAITING_FOR_APPROVAL("waiting_for_approval", 0, "Approval", true),
    WAITING_FOR_INPUT("waiting_for_input", 1, "Input", true),
    FAILED("failed", 2, "Failed", false),
    RUNNING("running", 3, "Working", true),
    STARTING("starting", 4, "Connecting", true),
    COMPLETED("completed", 5, "Done", false),
    STALE("stale", 6, "Out of date", false);

    val needsAttention: Boolean
        get() = this == WAITING_FOR_APPROVAL || this == WAITING_FOR_INPUT

    companion object {
        fun fromWireName(raw: String?): AgentActivityPhase =
            entries.firstOrNull { it.wireName.equals(raw?.trim(), ignoreCase = true) } ?: STALE
    }
}

data class AgentActivityRow(
    val environmentId: String,
    val threadId: String,
    val projectTitle: String,
    val threadTitle: String,
    val phase: AgentActivityPhase,
    val status: String = phase.statusLabel,
    val updatedAtMs: Long = 0L,
    val deepLink: String = "",
)

data class AgentActivitySnapshot(
    val title: String = "GOAT",
    val subtitle: String = "Agent work in progress",
    val activeCount: Int = 0,
    val updatedAtMs: Long = 0L,
    val expiresAtMs: Long = 0L,
    val isConnected: Boolean = false,
    val activities: List<AgentActivityRow> = emptyList(),
    val deepLinkUrl: String = "",
    val theme: SubscriptionUsageWidgetTheme? = null,
) {
    fun isStaleAt(nowEpochMs: Long): Boolean =
        expiresAtMs > 0L && nowEpochMs >= expiresAtMs && activities.any { it.phase.isActive }

    /** Marks in-flight rows stale after expiry while keeping completed/failed outcomes intact. */
    fun staleProjection(nowEpochMs: Long): AgentActivitySnapshot {
        if (!isStaleAt(nowEpochMs)) return this
        val projected = activities.map { row ->
            if (row.phase == AgentActivityPhase.COMPLETED || row.phase == AgentActivityPhase.FAILED) {
                row
            } else {
                row.copy(phase = AgentActivityPhase.STALE, status = AgentActivityPhase.STALE.statusLabel)
            }
        }
        return copy(activeCount = 0, activities = projected)
    }

    fun headline(nowEpochMs: Long): String {
        val current = staleProjection(nowEpochMs)
        val attentionCount = current.activities.count { it.phase.needsAttention }
        val hasFailed = current.activities.any { it.phase == AgentActivityPhase.FAILED }
        return when {
            !current.isConnected && current.activities.isEmpty() -> "Open GOAT to connect"
            isStaleAt(nowEpochMs) -> "Agent status out of date"
            current.activeCount == 0 && hasFailed -> "Agent work failed"
            current.activeCount == 0 && current.activities.isNotEmpty() -> "Agent work completed"
            current.activeCount == 0 -> "GOAT · Idle"
            attentionCount > 0 -> {
                val base = if (current.activeCount == 1) "1 active agent" else "${current.activeCount} active agents"
                val attn = if (attentionCount == 1) "1 needs attention" else "$attentionCount need attention"
                "$base · $attn"
            }
            current.activeCount == 1 -> "1 active agent"
            else -> "${current.activeCount} active agents"
        }
    }

    fun toJson(): String {
        val root = JSONObject()
            .put("title", title)
            .put("subtitle", subtitle)
            .put("activeCount", activeCount)
            .put("updatedAtMs", updatedAtMs)
            .put("expiresAtMs", expiresAtMs)
            .put("isConnected", isConnected)
            .put("deepLinkUrl", sanitizeAgentActivityDeepLink(deepLinkUrl))
        val arr = JSONArray()
        for (row in activities) {
            arr.put(
                JSONObject()
                    .put("environmentId", row.environmentId)
                    .put("threadId", row.threadId)
                    .put("projectTitle", row.projectTitle)
                    .put("threadTitle", row.threadTitle)
                    .put("phase", row.phase.wireName)
                    .put("status", row.status)
                    .put("updatedAtMs", row.updatedAtMs)
                    .put("deepLink", sanitizeAgentActivityDeepLink(row.deepLink)),
            )
        }
        root.put("activities", arr)
        theme?.let { t ->
            root.put(
                "theme",
                JSONObject()
                    .put("mode", t.mode)
                    .put("light", encodeWidgetPalette(t.light))
                    .put("dark", encodeWidgetPalette(t.dark)),
            )
        }
        return root.toString()
    }

    companion object {
        private fun encodeWidgetPalette(p: SubscriptionUsageWidgetPalette): JSONObject = JSONObject()
            .put("background", p.background)
            .put("foreground", p.foreground)
            .put("secondary", p.secondary)
            .put("accent", p.accent)
            .put("track", p.track)
            .put("danger", p.danger)

        private fun decodeWidgetPalette(o: JSONObject?): SubscriptionUsageWidgetPalette? {
            if (o == null) return null
            val bg = o.optString("background", "").takeIf { parseWidgetHexColor(it) != null } ?: return null
            val fg = o.optString("foreground", "").takeIf { parseWidgetHexColor(it) != null } ?: return null
            val sec = o.optString("secondary", "").takeIf { parseWidgetHexColor(it) != null } ?: return null
            val acc = o.optString("accent", "").takeIf { parseWidgetHexColor(it) != null } ?: return null
            val trk = o.optString("track", "").takeIf { parseWidgetHexColor(it) != null } ?: return null
            val dng = o.optString("danger", "").takeIf { parseWidgetHexColor(it) != null } ?: return null
            return SubscriptionUsageWidgetPalette(bg, fg, sec, acc, trk, dng)
        }

        private fun decodeWidgetTheme(o: JSONObject?): SubscriptionUsageWidgetTheme? {
            if (o == null) return null
            val mode = o.optString("mode", "system").ifBlank { "system" }
            val light = decodeWidgetPalette(o.optJSONObject("light")) ?: return null
            val dark = decodeWidgetPalette(o.optJSONObject("dark")) ?: return null
            return SubscriptionUsageWidgetTheme(mode = mode, light = light, dark = dark)
        }

        fun unpaired(
            deepLinkUrl: String = AgentActivityWidgetProvider.defaultWidgetDeepLinkUrl(),
            theme: SubscriptionUsageWidgetTheme? = null,
        ): AgentActivitySnapshot = AgentActivitySnapshot(
            isConnected = false,
            deepLinkUrl = sanitizeAgentActivityDeepLink(deepLinkUrl),
            theme = theme,
        )

        fun fromJson(raw: String): AgentActivitySnapshot? = runCatching {
            val root = JSONObject(raw)
            val rowsJson = root.optJSONArray("activities") ?: JSONArray()
            val rows = buildList(rowsJson.length()) {
                for (i in 0 until rowsJson.length()) {
                    val o = rowsJson.optJSONObject(i) ?: continue
                    val phase = AgentActivityPhase.fromWireName(o.optString("phase"))
                    add(
                        AgentActivityRow(
                            environmentId = o.optString("environmentId", ""),
                            threadId = o.optString("threadId", ""),
                            projectTitle = o.optString("projectTitle", ""),
                            threadTitle = o.optString("threadTitle", ""),
                            phase = phase,
                            status = o.optString("status", phase.statusLabel).ifBlank { phase.statusLabel },
                            updatedAtMs = o.optLong("updatedAtMs", 0L),
                            deepLink = sanitizeAgentActivityDeepLink(o.optString("deepLink", "")),
                        ),
                    )
                }
            }
            AgentActivitySnapshot(
                title = root.optString("title", "GOAT").ifBlank { "GOAT" },
                subtitle = root.optString("subtitle", "Agent work in progress"),
                activeCount = root.optInt("activeCount", 0).coerceAtLeast(0),
                updatedAtMs = root.optLong("updatedAtMs", 0L),
                expiresAtMs = root.optLong("expiresAtMs", 0L),
                isConnected = root.optBoolean("isConnected", false),
                activities = rows,
                deepLinkUrl = sanitizeAgentActivityDeepLink(root.optString("deepLinkUrl", "")),
                theme = decodeWidgetTheme(root.optJSONObject("theme")),
            )
        }.getOrNull()
    }
}

/** Validates an Agent Activity widget/notification deep link via fail-closed [GoatDeepLink] rules. */
internal fun sanitizeAgentActivityDeepLink(rawUrl: String?): String {
    val trimmed = rawUrl?.trim()?.takeIf { it.isNotEmpty() } ?: return ""
    return GoatDeepLink.validateNotificationExplicitUrl(trimmed).orEmpty()
}

/** Projects [WorkspaceSnapshot] into a prioritized [AgentActivitySnapshot] (`U-P0-9`). */
fun buildAgentActivitySnapshot(
    workspace: WorkspaceSnapshot,
    nowEpochMs: Long,
    appScheme: String = BuildConfig.APP_SCHEME,
    theme: SubscriptionUsageWidgetTheme? = null,
): AgentActivitySnapshot {
    val isConnected = workspace.hosts.any { it.isOnline } ||
        workspace.connectionState is CoreConnectionState.Connected
    val approvalThreads = workspace.inboxItems
        .filter { it.requiresAction && (it.kind == InboxItemKind.APPROVAL || it.kind == InboxItemKind.DECISION) }
        .mapTo(HashSet()) { it.threadId }
    val inputThreads = workspace.inboxItems
        .filter { it.requiresAction && it.kind == InboxItemKind.QUESTION }
        .mapTo(HashSet()) { it.threadId }

    val rows = ArrayList<AgentActivityRow>()
    for (thread in workspace.threads) {
        if (thread.isArchived) continue
        val phase = classifyThreadActivityPhase(thread, approvalThreads, inputThreads, nowEpochMs) ?: continue
        val envId = thread.environmentId.trim()
        val rawTid = thread.id.substringAfter("::").ifBlank { thread.id }.trim()
        val link = if (envId.isNotEmpty() && rawTid.isNotEmpty()) {
            "$appScheme://threads/${encodeSegment(envId)}/${encodeSegment(rawTid)}"
        } else {
            "$appScheme://threads"
        }
        rows.add(
            AgentActivityRow(
                environmentId = envId,
                threadId = rawTid,
                projectTitle = thread.projectName.ifBlank { thread.environmentName },
                threadTitle = thread.title.ifBlank { "Untitled thread" },
                phase = phase,
                status = phase.statusLabel,
                updatedAtMs = thread.updatedEpochMs,
                deepLink = sanitizeAgentActivityDeepLink(link),
            ),
        )
    }

    val ranked = rows.sortedWith(
        compareBy<AgentActivityRow> { it.phase.priority }
            .thenByDescending { it.updatedAtMs }
            .thenBy { it.threadId },
    )
    val activeCount = ranked.count { it.phase.isActive }
    val hero = ranked.firstOrNull { it.phase.needsAttention }
        ?: ranked.firstOrNull { it.phase == AgentActivityPhase.FAILED }
        ?: ranked.firstOrNull()
    val fallbackUrl = if (workspace.needsYouCount > 0) "$appScheme://inbox" else "$appScheme://threads"
    val targetUrl = hero?.deepLink?.takeIf { it.isNotEmpty() } ?: fallbackUrl

    return AgentActivitySnapshot(
        title = "GOAT",
        subtitle = if (activeCount > 0) "Agent work in progress" else "All agents idle",
        activeCount = activeCount,
        updatedAtMs = nowEpochMs,
        expiresAtMs = if (activeCount > 0) nowEpochMs + AGENT_ACTIVITY_STALE_AFTER_MS else 0L,
        isConnected = isConnected,
        activities = ranked.take(AGENT_ACTIVITY_MAX_ROWS),
        deepLinkUrl = sanitizeAgentActivityDeepLink(targetUrl),
        theme = theme,
    )
}

private fun classifyThreadActivityPhase(
    thread: ThreadSummary,
    approvalThreads: Set<String>,
    inputThreads: Set<String>,
    nowEpochMs: Long,
): AgentActivityPhase? {
    val rawTid = thread.id.substringAfter("::").ifBlank { thread.id }
    return when {
        thread.id in approvalThreads || rawTid in approvalThreads -> AgentActivityPhase.WAITING_FOR_APPROVAL
        thread.id in inputThreads || rawTid in inputThreads -> AgentActivityPhase.WAITING_FOR_INPUT
        thread.threadStatus == ThreadListStatus.APPROVAL || thread.threadStatus == ThreadListStatus.REQUEST ->
            AgentActivityPhase.WAITING_FOR_APPROVAL
        thread.threadStatus == ThreadListStatus.INPUT -> AgentActivityPhase.WAITING_FOR_INPUT
        thread.needsAttention -> AgentActivityPhase.WAITING_FOR_APPROVAL
        thread.threadStatus == ThreadListStatus.FAILED ->
            if (isRecentActivity(thread.updatedEpochMs, nowEpochMs)) AgentActivityPhase.FAILED else null
        thread.isRunning || thread.threadStatus == ThreadListStatus.WORKING -> AgentActivityPhase.RUNNING
        thread.threadStatus == ThreadListStatus.WAITING -> AgentActivityPhase.STARTING
        else -> null
    }
}

private fun isRecentActivity(updatedEpochMs: Long, nowEpochMs: Long): Boolean {
    if (nowEpochMs <= 0L || updatedEpochMs <= 0L) return false
    val ageMs = nowEpochMs - updatedEpochMs
    return ageMs in 0L..AGENT_ACTIVITY_RECENT_END_MS
}

private fun encodeSegment(value: String): String =
    URLEncoder.encode(value, Charsets.UTF_8.name()).replace("+", "%20")

/** Local app-private SharedPreferences store backing [AgentActivityWidgetProvider]. */
object AgentActivityWidgetStore {
    private const val KEY_SNAPSHOT_JSON = "agent_activity_snapshot_json"

    fun loadSnapshot(context: Context): AgentActivitySnapshot? {
        val raw = prefs(context).getString(KEY_SNAPSHOT_JSON, null) ?: return null
        return AgentActivitySnapshot.fromJson(raw)
    }

    fun saveSnapshot(context: Context, snapshot: AgentActivitySnapshot) {
        prefs(context).edit()
            .putString(KEY_SNAPSHOT_JSON, snapshot.toJson())
            .apply()
    }

    fun publishSnapshot(context: Context, snapshot: AgentActivitySnapshot, nowEpochMs: Long = System.currentTimeMillis()) {
        saveSnapshot(context, snapshot)
        AgentActivityWidgetProvider.requestUpdate(context, nowEpochMs)
    }

    fun clear(context: Context) {
        prefs(context).edit().clear().apply()
        AgentActivityLiveUpdateNotifier.cancel(context)
    }

    private fun prefs(context: Context): SharedPreferences =
        context.applicationContext.getSharedPreferences(AGENT_ACTIVITY_WIDGET_PREFS_NAME, Context.MODE_PRIVATE)
}

/**
 * Android home-screen [AppWidgetProvider] rendering active agent runs, approval requests,
 * and fail-closed tap deep links targeting [MainActivity] (`U-P0-9`).
 */
class AgentActivityWidgetProvider : AppWidgetProvider() {

    override fun onUpdate(context: Context, appWidgetManager: AppWidgetManager, appWidgetIds: IntArray) {
        updateWidgets(context, appWidgetManager, appWidgetIds, System.currentTimeMillis())
    }

    override fun onAppWidgetOptionsChanged(
        context: Context,
        appWidgetManager: AppWidgetManager,
        appWidgetId: Int,
        newOptions: Bundle,
    ) {
        updateWidget(context, appWidgetManager, appWidgetId, newOptions, System.currentTimeMillis())
    }

    companion object {
        fun defaultWidgetDeepLinkUrl(channel: String = BuildConfig.GOAT_APP_CHANNEL): String =
            "${SubscriptionUsageWidgetProvider.defaultWidgetAppScheme(channel)}://threads"

        fun requestUpdate(context: Context, nowEpochMs: Long = System.currentTimeMillis()) {
            val manager = runCatching { AppWidgetManager.getInstance(context) }.getOrNull()
            val component = ComponentName(context, AgentActivityWidgetProvider::class.java)
            val widgetIds = manager?.let { runCatching { it.getAppWidgetIds(component) }.getOrNull() } ?: IntArray(0)
            if (widgetIds.isNotEmpty() && manager != null) {
                updateWidgets(context, manager, widgetIds, nowEpochMs)
            } else {
                syncLiveUpdateForStoredSnapshot(context, nowEpochMs)
            }
        }

        internal fun syncLiveUpdateForStoredSnapshot(context: Context, nowEpochMs: Long) {
            val snapshot = AgentActivityWidgetStore.loadSnapshot(context)
            if (snapshot != null) {
                AgentActivityLiveUpdateNotifier.sync(context, snapshot, nowEpochMs)
            } else {
                AgentActivityLiveUpdateNotifier.cancel(context)
            }
        }

        internal fun updateWidgets(context: Context, appWidgetManager: AppWidgetManager, appWidgetIds: IntArray, nowEpochMs: Long) {
            syncLiveUpdateForStoredSnapshot(context, nowEpochMs)
            for (appWidgetId in appWidgetIds) {
                val options = runCatching { appWidgetManager.getAppWidgetOptions(appWidgetId) }.getOrNull()
                updateWidget(context, appWidgetManager, appWidgetId, options, nowEpochMs)
            }
        }

        internal fun updateWidget(context: Context, appWidgetManager: AppWidgetManager, appWidgetId: Int, options: Bundle?, nowEpochMs: Long) {
            val snapshot = AgentActivityWidgetStore.loadSnapshot(context) ?: AgentActivitySnapshot.unpaired()
            val heightDp = options?.getInt(AppWidgetManager.OPTION_APPWIDGET_MIN_HEIGHT)?.takeIf { it > 0 } ?: DEFAULT_WIDGET_HEIGHT_DP
            val views = buildRemoteViews(context, snapshot, heightDp, nowEpochMs, appWidgetId)
            appWidgetManager.updateAppWidget(appWidgetId, views)
        }

        internal fun buildRemoteViews(
            context: Context,
            snapshot: AgentActivitySnapshot,
            heightDp: Int = DEFAULT_WIDGET_HEIGHT_DP,
            nowEpochMs: Long = System.currentTimeMillis(),
            appWidgetId: Int = 0,
        ): RemoteViews {
            val projected = snapshot.staleProjection(nowEpochMs)
            val isDarkSurface = (context.resources.configuration.uiMode and Configuration.UI_MODE_NIGHT_MASK) ==
                Configuration.UI_MODE_NIGHT_YES
            val palette = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                projected.theme?.resolvePalette(isDarkSurface)
            } else {
                null
            }
            val surfaceColor = parseWidgetHexColor(palette?.background)
                ?: context.getColor(R.color.widget_surface)
            val primaryInk = parseWidgetHexColor(palette?.foreground)
                ?: context.getColor(R.color.widget_ink_primary)
            val mutedInk = parseWidgetHexColor(palette?.secondary)
                ?: context.getColor(R.color.widget_ink_muted)
            val accentInk = parseWidgetHexColor(palette?.accent)
            val trackInk = parseWidgetHexColor(palette?.track)
            val dangerInk = parseWidgetHexColor(palette?.danger)
                ?: context.getColor(R.color.widget_ink_danger)

            val views = RemoteViews(context.packageName, R.layout.widget_subscription_usage)
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S && (palette != null || isDarkSurface)) {
                views.setColorStateList(
                    R.id.widget_root,
                    "setBackgroundTintList",
                    ColorStateList.valueOf(surfaceColor),
                )
            }
            views.removeAllViews(R.id.widget_rows_container)

            val maxVisibleRows = if (heightDp < 140) 2 else AGENT_ACTIVITY_MAX_ROWS
            val visibleRows = projected.activities.take(maxVisibleRows)
            if (visibleRows.isEmpty()) {
                val emptyRow = RemoteViews(context.packageName, R.layout.widget_subscription_usage_message_row)
                emptyRow.setTextViewText(
                    R.id.widget_message_text,
                    if (projected.isConnected) "No active agent runs" else "Open GOAT to connect",
                )
                emptyRow.setTextColor(R.id.widget_message_text, mutedInk)
                views.addView(R.id.widget_rows_container, emptyRow)
            } else {
                for (row in visibleRows) {
                    val rowViews = RemoteViews(context.packageName, R.layout.widget_subscription_usage_row)
                    val isAlert = row.phase.needsAttention || row.phase == AgentActivityPhase.FAILED
                    rowViews.setTextViewText(R.id.widget_row_header, "${row.threadTitle} · ${row.status}")
                    rowViews.setTextColor(R.id.widget_row_header, if (isAlert) dangerInk else primaryInk)
                    val progress = when (row.phase) {
                        AgentActivityPhase.COMPLETED -> 100
                        AgentActivityPhase.FAILED -> 100
                        AgentActivityPhase.WAITING_FOR_APPROVAL, AgentActivityPhase.WAITING_FOR_INPUT -> 75
                        AgentActivityPhase.RUNNING -> 50
                        AgentActivityPhase.STARTING -> 25
                        AgentActivityPhase.STALE -> 0
                    }
                    if (isAlert) {
                        rowViews.setViewVisibility(R.id.widget_row_progress_normal, View.GONE)
                        rowViews.setViewVisibility(R.id.widget_row_progress_danger, View.VISIBLE)
                        rowViews.setProgressBar(R.id.widget_row_progress_danger, 100, progress, false)
                        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S && palette != null) {
                            rowViews.setColorStateList(R.id.widget_row_progress_danger, "setProgressTintList", ColorStateList.valueOf(dangerInk))
                            trackInk?.let { rowViews.setColorStateList(R.id.widget_row_progress_danger, "setProgressBackgroundTintList", ColorStateList.valueOf(it)) }
                        }
                    } else {
                        rowViews.setViewVisibility(R.id.widget_row_progress_normal, View.VISIBLE)
                        rowViews.setViewVisibility(R.id.widget_row_progress_danger, View.GONE)
                        rowViews.setProgressBar(R.id.widget_row_progress_normal, 100, progress, false)
                        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S && palette != null) {
                            accentInk?.let { rowViews.setColorStateList(R.id.widget_row_progress_normal, "setProgressTintList", ColorStateList.valueOf(it)) }
                            trackInk?.let { rowViews.setColorStateList(R.id.widget_row_progress_normal, "setProgressBackgroundTintList", ColorStateList.valueOf(it)) }
                        }
                    }
                    rowViews.setViewVisibility(R.id.widget_row_accounts, View.GONE)
                    if (row.projectTitle.isNotBlank()) {
                        rowViews.setViewVisibility(R.id.widget_row_reset, View.VISIBLE)
                        rowViews.setTextViewText(R.id.widget_row_reset, row.projectTitle)
                        rowViews.setTextColor(R.id.widget_row_reset, mutedInk)
                    } else {
                        rowViews.setViewVisibility(R.id.widget_row_reset, View.GONE)
                    }
                    views.addView(R.id.widget_rows_container, rowViews)
                }
            }

            views.setTextViewText(R.id.widget_footer, snapshot.headline(nowEpochMs))
            views.setTextColor(R.id.widget_footer, mutedInk)

            val launchIntent = buildLaunchIntent(
                context = context,
                rawUrl = projected.deepLinkUrl.ifEmpty { defaultWidgetDeepLinkUrl() },
            )
            val clickPendingIntent = PendingIntent.getActivity(
                context,
                REQUEST_CODE_WIDGET_BASE + appWidgetId,
                launchIntent,
                PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
            )
            views.setOnClickPendingIntent(R.id.widget_root, clickPendingIntent)
            return views
        }

        internal fun buildLaunchIntent(context: Context, rawUrl: String?): Intent {
            val sanitized = sanitizeAgentActivityDeepLink(rawUrl)
            return if (sanitized.isNotEmpty()) {
                Intent(Intent.ACTION_VIEW, Uri.parse(sanitized)).apply {
                    setClass(context, MainActivity::class.java)
                    addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP)
                }
            } else {
                Intent(context, MainActivity::class.java).apply {
                    action = Intent.ACTION_MAIN
                    addCategory(Intent.CATEGORY_LAUNCHER)
                    addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP)
                }
            }
        }

        private const val REQUEST_CODE_WIDGET_BASE: Int = 0x60A7_1000
    }
}

/**
 * Android ongoing Live Update notification surface mirroring iOS Live Activity (`U-P0-9`).
 * Posts a silent, ongoing progress notification while `activeCount > 0` with lock-screen privacy
 * (`VISIBILITY_PRIVATE`) and cancels it cleanly once all agents settle.
 */
object AgentActivityLiveUpdateNotifier {
    const val CHANNEL_AGENT_LIVE_UPDATES: String = "agent_activity_live"
    const val NOTIFICATION_ID: Int = 0x60A7_0910
    private const val REQUEST_CODE_TAP: Int = 0x60A7_0911

    fun sync(
        context: Context,
        snapshot: AgentActivitySnapshot,
        nowEpochMs: Long = System.currentTimeMillis(),
    ): Boolean {
        val manager = context.getSystemService(NotificationManager::class.java) ?: return false
        val projected = snapshot.staleProjection(nowEpochMs)
        if (projected.activeCount <= 0) {
            runCatching { manager.cancel(NOTIFICATION_ID) }
            return false
        }
        if (!manager.areNotificationsEnabled()) return false
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU &&
            ContextCompat.checkSelfPermission(context, Manifest.permission.POST_NOTIFICATIONS) !=
            PackageManager.PERMISSION_GRANTED
        ) {
            return false
        }
        ensureChannel(context, manager)
        val notification = buildNotification(context, projected, nowEpochMs)
        return runCatching {
            manager.notify(NOTIFICATION_ID, notification)
            true
        }.getOrDefault(false)
    }

    fun cancel(context: Context) {
        val manager = context.getSystemService(NotificationManager::class.java) ?: return
        runCatching { manager.cancel(NOTIFICATION_ID) }
    }

    internal fun ensureChannel(context: Context, manager: NotificationManager) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O) return
        val channel = NotificationChannel(
            CHANNEL_AGENT_LIVE_UPDATES,
            context.getString(R.string.bots_activity),
            NotificationManager.IMPORTANCE_LOW,
        ).apply {
            description = "Live status of active GOAT agent runs and pending approvals."
            setShowBadge(false)
        }
        manager.createNotificationChannel(channel)
    }

    internal fun buildNotification(
        context: Context,
        snapshot: AgentActivitySnapshot,
        nowEpochMs: Long,
    ): Notification {
        val headline = snapshot.headline(nowEpochMs)
        val summary = snapshot.activities.firstOrNull()?.let { row ->
            "${row.threadTitle} · ${row.status}"
        } ?: snapshot.subtitle
        val tapIntent = AgentActivityWidgetProvider.buildLaunchIntent(
            context = context,
            rawUrl = snapshot.deepLinkUrl.ifEmpty { AgentActivityWidgetProvider.defaultWidgetDeepLinkUrl() },
        )
        val tapPending = PendingIntent.getActivity(
            context,
            REQUEST_CODE_TAP,
            tapIntent,
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )
        fun baseBuilder(): Notification.Builder =
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                Notification.Builder(context, CHANNEL_AGENT_LIVE_UPDATES)
            } else {
                @Suppress("DEPRECATION")
                Notification.Builder(context)
            }
        val publicVersion = baseBuilder()
            .setSmallIcon(R.drawable.ic_goat_bots)
            .setContentTitle("GOAT")
            .setContentText("Agent activity in progress")
            .setOngoing(true)
            .build()
        return baseBuilder()
            .setSmallIcon(R.drawable.ic_goat_bots)
            .setContentTitle(headline)
            .setContentText(summary)
            .setCategory(Notification.CATEGORY_PROGRESS)
            .setVisibility(Notification.VISIBILITY_PRIVATE)
            .setPublicVersion(publicVersion)
            .setOngoing(true)
            .setOnlyAlertOnce(true)
            .setProgress(100, 0, true)
            .setContentIntent(tapPending)
            .build()
    }
}

private data class ActivityProjectionFingerprint(
    val isConnected: Boolean,
    val activeCount: Int,
    val deepLinkUrl: String,
    val rows: List<List<String>>,
)

private fun AgentActivitySnapshot.fingerprint(): ActivityProjectionFingerprint =
    ActivityProjectionFingerprint(
        isConnected = isConnected,
        activeCount = activeCount,
        deepLinkUrl = deepLinkUrl,
        rows = activities.map { listOf(it.environmentId, it.threadId, it.projectTitle, it.threadTitle, it.phase.wireName, it.status, it.deepLink) },
    )

/**
 * Attaches an Activity-lifecycle-scoped Agent Activity widget + Live Update coordinator to
 * [activity], publishing off the main thread with coalesced `collectLatest` whenever active
 * thread/approval state or theme preferences change (`U-P0-9`).
 */
fun attachAgentActivityWidgetCoordinator(
    activity: ComponentActivity,
    coreClient: GoatCoreClient,
    clock: () -> Long = { System.currentTimeMillis() },
    ioDispatcher: CoroutineDispatcher = defaultWidgetPublishDispatcher(),
    coalesceDebounceMs: Long = AGENT_ACTIVITY_COALESCE_DEBOUNCE_MS,
): Job = activity.lifecycleScope.launch {
    var hasPublished = false
    var lastPrefs: AppPreferences? = null
    activity.lifecycle.repeatOnLifecycle(Lifecycle.State.STARTED) {
        combine(
            coreClient.workspace
                .map { ws ->
                    val snap = buildAgentActivitySnapshot(
                        workspace = ws,
                        nowEpochMs = clock(),
                        appScheme = BuildConfig.APP_SCHEME,
                    )
                    snap.fingerprint() to snap
                }
                .distinctUntilChanged { a, b -> a.first == b.first },
            coreClient.preferences
                .map {
                    AppPreferences(
                        themeMode = it.themeMode,
                        themeId = it.themeId,
                        lightThemeId = it.lightThemeId,
                        darkThemeId = it.darkThemeId,
                        dynamicColorEnabled = it.dynamicColorEnabled,
                    )
                }
                .distinctUntilChanged(),
        ) { (_, snapshot), preferences -> snapshot to preferences }
            .collectLatest { (baseSnapshot, preferences) ->
                val prefsChanged = lastPrefs != null && lastPrefs != preferences
                if (hasPublished && !prefsChanged && coalesceDebounceMs > 0L) {
                    delay(coalesceDebounceMs)
                }
                val now = clock()
                try {
                    withContext(ioDispatcher) {
                        val theme = buildWidgetTheme(
                            preferences = preferences,
                            context = activity.applicationContext,
                            sdkInt = Build.VERSION.SDK_INT,
                        )
                        val stamped = baseSnapshot.copy(
                            updatedAtMs = now,
                            expiresAtMs = if (baseSnapshot.activeCount > 0) now + AGENT_ACTIVITY_STALE_AFTER_MS else 0L,
                            theme = theme,
                        )
                        AgentActivityWidgetStore.publishSnapshot(
                            context = activity.applicationContext,
                            snapshot = stamped,
                            nowEpochMs = now,
                        )
                    }
                    hasPublished = true
                    lastPrefs = preferences
                } catch (cancelled: CancellationException) {
                    throw cancelled
                } catch (_: Throwable) {
                    // Best-effort widget update must never crash the activity lifecycle.
                }
            }
    }
}
