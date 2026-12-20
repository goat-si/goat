package si.goat.mobile.features.usage

import java.util.Locale
import si.goat.mobile.features.usage.widget.DEFAULT_ALLOWED_WIDGET_SCHEMES
import si.goat.mobile.navigation.CompactJson
import si.goat.mobile.navigation.RustWave2WireAndFindAdapter

data class RustUsageQueueEnvelope(val schemaVersion: Int, val kind: String, val payloadJson: String)
data class RustUsageResetCountdown(val remainingMs: Long, val formatted: String, val isExpired: Boolean)
data class RustWireFrameBuildResult(val frameType: String, val frameJson: String)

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

    @Volatile private var handleFactoryOverride: (() -> RustWave2UsageAndQueueOpsHandle)? = null
    internal fun resetForTests() { handleFactoryOverride = null }

    // BETA7_DIRECT_UNIFFI_BIND: call `expo.modules.goatpenrs.core.usageQueueSchemaVersion()`
    fun schemaVersion(): Int = 1

    // BETA7_DIRECT_UNIFFI_BIND: call `expo.modules.goatpenrs.core.UsageAndQueueOpsHandle()`
    fun createHandle(): RustWave2UsageAndQueueOpsHandle = handleFactoryOverride?.invoke() ?: InProcessUsageAndQueueOpsHandle()

    // BETA7_DIRECT_UNIFFI_BIND: call `expo.modules.goatpenrs.core.usageNormalizeProviderKind(raw)`
    fun normalizeProviderKind(raw: String): String? = when (raw.trim().lowercase(Locale.US)) {
        "codex", "openai", "openai-codex", "gpt" -> "codex"
        "claude", "claudeagent", "claude-agent", "anthropic" -> "claude"
        "gemini", "google", "antigravity" -> "gemini"
        "opencode" -> "opencode"
        "grok", "xai" -> "grok"
        else -> UsageProviderKind.fromId(raw)?.id
    }

    // BETA7_DIRECT_UNIFFI_BIND: call `expo.modules.goatpenrs.core.usageCalculateResetCountdown(...)`
    fun calculateResetCountdown(resetsAtRfc3339: String?, resetsAtEpochMs: Long?, nowEpochMs: Long, observedAtEpochMs: Long?, windowDurationMins: Int?): RustUsageResetCountdown {
        val target = resetsAtEpochMs ?: resetsAtRfc3339?.let(RustWave2WireAndFindAdapter::parseIsoMs)
            ?: throw IllegalArgumentException("Either resetsAtRfc3339 or resetsAtEpochMs is required")
        val maxMs = windowDurationMins?.takeIf { it > 0 }?.let { it.toLong() * MINUTE_MS }
        val raw = target - nowEpochMs
        val ms = if (maxMs != null && observedAtEpochMs != null && raw > maxMs) maxMs else raw
        val fmt = when {
            ms <= 0L -> "0m"
            ms < MINUTE_MS -> "<1m"
            else -> {
                val m = ms / MINUTE_MS; val d = m / MINS_PER_DAY; val h = (m % MINS_PER_DAY) / MINS_PER_HOUR; val rm = m % MINS_PER_HOUR
                when { d > 0L -> "${d}d ${h}h"; h > 0L -> "${h}h ${rm}m"; else -> "${rm}m" }
            }
        }
        return RustUsageResetCountdown(ms.coerceAtLeast(0L), fmt, ms <= 0L)
    }

    // BETA7_DIRECT_UNIFFI_BIND: call `expo.modules.goatpenrs.core.usageSanitizeWidgetDeepLink(url)`
    fun sanitizeWidgetDeepLink(url: String?, allowedSchemes: Set<String> = DEFAULT_ALLOWED_WIDGET_SCHEMES): String {
        if (url.isNullOrEmpty() || url.trim() != url || url.contains('#')) return ""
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
        val type = frameType.trim().ifEmpty { throw IllegalArgumentException("frameType must not be empty") }
        require(CompactJson.parseObject(paramsJson) != null) { "paramsJson must be a JSON object" }
        return RustWireFrameBuildResult(type, """{"type":${CompactJson.quote(type)},"params":$paramsJson}""")
    }
}
