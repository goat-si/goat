package si.goat.mobile.features.usage

import java.util.Locale
import si.goat.mobile.core.ffi.Wave2DirectRichAndMediaUniFfi
import si.goat.mobile.features.usage.widget.DEFAULT_ALLOWED_WIDGET_SCHEMES
import si.goat.mobile.navigation.CompactJson
import si.goat.mobile.navigation.RustWave2WireAndFindAdapter

data class RustUsageQueueEnvelope(val schemaVersion: Int, val kind: String, val payloadJson: String)
data class RustUsageResetCountdown(
    val delayMs: Long,
    val isExpired: Boolean,
    val durationLabel: String,
    val quotaResetSuffix: String,
    val evenPaceRemainingPct: Int? = null,
)
data class RustWireFrameBuildResult(val schemaVersion: Int, val frameType: String, val frameJson: String)

/** R8-safe zero-reflection interface mirroring `origin/goat2_rust_wave2_base` `UsageAndQueueOpsHandle`. */
interface RustWave2UsageAndQueueOpsHandle : AutoCloseable {
    fun schemaVersion(): Int
    fun trackedEnvironmentCount(): Int
    fun recordEnvironmentUsageJson(environmentId: String, label: String, rawLedgerJson: String, sinceDay: String, untilDay: String, nowEpochMs: Long, fallbackLimitsJson: String?): RustUsageQueueEnvelope
    fun removeEnvironmentUsage(environmentId: String): Boolean
    fun fleetUsageSummaryJson(fleetOverviewJson: String?, nowEpochMs: Long): RustUsageQueueEnvelope
    fun widgetSummaryJson(nowEpochMs: Long, deepLinkUrl: String, maxWindowsPerProvider: Int, includeAccountBreakdown: Boolean, tzOffsetMinutes: Int?): RustUsageQueueEnvelope
    fun buildClientFrameJson(frameType: String, paramsJson: String): RustWireFrameBuildResult
    override fun close() = Unit
}

object RustWave2UsageQueueAdapter {
    private const val MINUTE_MS = 60_000L
    private const val MINS_PER_HOUR = 60L
    private const val MINS_PER_DAY = 24L * MINS_PER_HOUR
    private val SCHEME_PREFIX = Regex("^([A-Za-z][A-Za-z0-9+.-]*)://(.*)$")
    private val TRAVERSAL = Regex("(?i)(?:^|/)(?:\\.\\.|%2e%2e|%2e\\.|\\.%2e)(?:/|$)")
    private val SUPPORTED_FRAMES = setOf(
        "goal_control", "persistence_control", "merge_back", "restore_thread_workspace", "change_thread_workspace",
        "reorder_queued", "promote_to_steer", "stop_held_turn", "revert_checkpoint", "approve_worktree_script",
        "resync_item", "retry_thread", "edit_queued", "resume_queue", "stop_agents", "get_turn_item",
        "set_machine_interest", "subscribe_pull_request", "subscribe_pull_request_refreshes", "subscribe_vcs_branch",
        "subscribe_vcs_status", "subscribe_workspace", "subscribe_usage", "subscribe_fleet_usage",
        "subscribe_project_clones", "git_delete_branch", "git_prepare_pull_request_thread",
        "pull_request_diff_file_contents", "vcs_refresh_upstream", "workspace_git_status",
        "workspace_search_contents", "vcs_patch", "browse_directory", "forge_providers", "publish_repository",
        "memory_search", "memory_effective_prompt", "memory_external_sources", "memory_list_history_runs",
        "proactive_action", "read_appearance",
    )

    @Volatile private var handleFactoryOverride: (() -> RustWave2UsageAndQueueOpsHandle)? = null
    internal fun resetForTests() { handleFactoryOverride = null }

    fun schemaVersion(): Int =
        Wave2DirectRichAndMediaUniFfi.usageQueueSchemaVersion() ?: 1

    fun createHandle(): RustWave2UsageAndQueueOpsHandle =
        handleFactoryOverride?.invoke()
            ?: Wave2DirectRichAndMediaUniFfi.createUsageAndQueueOpsHandle()
            ?: InProcessUsageAndQueueOpsHandle()

    fun normalizeProviderKind(raw: String): String? {
        val (nativeAvailable, normalized) = Wave2DirectRichAndMediaUniFfi.usageNormalizeProviderKind(raw)
        if (nativeAvailable) return normalized
        return when (raw.trim().lowercase(Locale.US)) {
            "codex", "openai", "openai-codex", "gpt" -> "codex"
            "claude", "claudeagent", "claude-agent", "anthropic" -> "claude"
            "gemini", "google", "antigravity" -> "gemini"
            "opencode" -> "opencode"
            "grok", "xai" -> "grok"
            else -> UsageProviderKind.fromId(raw)?.id
        }
    }

    fun calculateResetCountdown(resetsAtRfc3339: String?, resetsAtEpochMs: Long?, nowEpochMs: Long, observedAtEpochMs: Long?, windowDurationMins: Int?): RustUsageResetCountdown {
        Wave2DirectRichAndMediaUniFfi.usageCalculateResetCountdown(
            resetsAtRfc3339, resetsAtEpochMs, nowEpochMs, observedAtEpochMs, windowDurationMins,
        )?.let { return it }
        val target = resetsAtEpochMs ?: resetsAtRfc3339?.let(RustWave2WireAndFindAdapter::parseIsoMs)
            ?: throw IllegalArgumentException("Either resetsAtRfc3339 or resetsAtEpochMs is required")
        val effectiveNow = observedAtEpochMs?.let { maxOf(it, nowEpochMs) } ?: nowEpochMs
        val delay = (target - effectiveNow).coerceAtLeast(0L)
        val totalMins = delay / MINUTE_MS
        val d = totalMins / MINS_PER_DAY; val h = (totalMins % MINS_PER_DAY) / MINS_PER_HOUR; val rm = totalMins % MINS_PER_HOUR
        val label = when { d > 0L -> "${d}d ${h}h"; h > 0L -> "${h}h ${rm}m"; else -> "${rm}m" }
        val evenPct = windowDurationMins?.takeIf { it > 0 }?.let { mins ->
            val windowMs = mins.toLong() * MINUTE_MS
            ((delay.toDouble() / windowMs.toDouble()) * 100.0).toInt().coerceIn(0, 100)
        }
        return RustUsageResetCountdown(delay, delay <= 0L, label, "↻ $label", evenPct)
    }

    fun sanitizeWidgetDeepLink(url: String?, allowedSchemes: Set<String> = DEFAULT_ALLOWED_WIDGET_SCHEMES): String {
        if (url.isNullOrEmpty() || url.trim() != url || url.contains('#')) return ""
        if (allowedSchemes == DEFAULT_ALLOWED_WIDGET_SCHEMES) {
            Wave2DirectRichAndMediaUniFfi.usageSanitizeWidgetDeepLink(url)?.let { return it }
        }
        if (url.any { it.code <= 0x1F || it.code == 0x7F || it.isWhitespace() }) return ""
        val match = SCHEME_PREFIX.matchEntire(url) ?: return ""
        val scheme = match.groupValues[1].lowercase(Locale.US)
        if (allowedSchemes.none { it.equals(scheme, ignoreCase = true) }) return ""
        val after = match.groupValues[2]
        val qIdx = after.indexOf('?')
        val route = if (qIdx >= 0) after.substring(0, qIdx) else after
        val query = if (qIdx >= 0) after.substring(qIdx + 1) else ""
        if (route.any { it == '@' || it == '\\' || it == ':' } || TRAVERSAL.containsMatchIn(route)) return ""
        return if (route.trimStart('/') == "settings/usage" && (query.isEmpty() || query == "tab=limits")) url else ""
    }

    internal fun isSupportedFrameType(frameType: String): Boolean = frameType in SUPPORTED_FRAMES
}

private class InProcessUsageAndQueueOpsHandle : RustWave2UsageAndQueueOpsHandle {
    private data class EnvEntry(val totalTokens: Long, val costUsd: Double)
    private val lock = Any()
    private val envs = LinkedHashMap<String, EnvEntry>()

    override fun schemaVersion() = 1
    override fun trackedEnvironmentCount() = synchronized(lock) { envs.size }

    override fun recordEnvironmentUsageJson(environmentId: String, label: String, rawLedgerJson: String, sinceDay: String, untilDay: String, nowEpochMs: Long, fallbackLimitsJson: String?) = synchronized(lock) {
        val root = CompactJson.parseObject(rawLedgerJson) ?: throw IllegalArgumentException("Invalid ledger JSON")
        val totals = ((root["today"] ?: root["week7d"] ?: root["all"]) as? Map<*, *>)?.get("totals") as? Map<*, *>
        val tokens = (totals?.get("totalTokens") as? Number)?.toLong() ?: 0L
        val cost = (totals?.get("effectiveCostUsd") as? Number)?.toDouble() ?: 0.0
        envs[environmentId] = EnvEntry(tokens, cost)
        RustUsageQueueEnvelope(1, "usage_environment_summary", """{"environmentId":${CompactJson.quote(environmentId)},"label":${CompactJson.quote(label)},"totalTokens":$tokens,"costUsd":$cost}""")
    }

    override fun removeEnvironmentUsage(environmentId: String) = synchronized(lock) { envs.remove(environmentId) != null }
    override fun fleetUsageSummaryJson(fleetOverviewJson: String?, nowEpochMs: Long) = synchronized(lock) {
        RustUsageQueueEnvelope(1, "fleet_usage_summary", """{"environmentCount":${envs.size},"totalTokens":${envs.values.sumOf { it.totalTokens }},"costUsd":${envs.values.sumOf { it.costUsd }},"nowEpochMs":$nowEpochMs}""")
    }
    override fun widgetSummaryJson(nowEpochMs: Long, deepLinkUrl: String, maxWindowsPerProvider: Int, includeAccountBreakdown: Boolean, tzOffsetMinutes: Int?) = synchronized(lock) {
        RustUsageQueueEnvelope(1, "widget_usage_summary", """{"url":${CompactJson.quote(RustWave2UsageQueueAdapter.sanitizeWidgetDeepLink(deepLinkUrl))},"environmentCount":${envs.size},"checkedAt":$nowEpochMs}""")
    }
    override fun buildClientFrameJson(frameType: String, paramsJson: String): RustWireFrameBuildResult {
        val type = frameType.trim()
        require(RustWave2UsageQueueAdapter.isSupportedFrameType(type)) { "Unsupported wire frame type '$type'" }
        require(CompactJson.parseObject(paramsJson) != null) { "paramsJson must be a JSON object" }
        val inner = paramsJson.trim().removePrefix("{").removeSuffix("}").trim()
        val tail = if (inner.isEmpty()) "" else ",$inner"
        return RustWireFrameBuildResult(1, type, """{"type":${CompactJson.quote(type)}$tail}""")
    }
}
