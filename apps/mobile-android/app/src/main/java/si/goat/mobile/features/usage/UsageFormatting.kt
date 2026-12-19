package si.goat.mobile.features.usage

import java.time.Instant
import java.time.LocalDate
import java.time.ZoneId
import java.time.format.DateTimeFormatter
import java.util.Locale
import si.goat.mobile.core.UsageContractMismatchDirection
import si.goat.mobile.core.UsageEnvProgressKind
import si.goat.mobile.core.UsageEnvironmentSummary
import si.goat.mobile.core.UsageProviderKind

/** Deterministic tabular-numeral and status formatters mirroring `@goat2/shared/usageFormat` and RN Usage. */
object UsageFormatting {

    private const val MINUTE_MS = 60_000L
    private const val MINUTES_PER_HOUR = 60L
    private const val MINUTES_PER_DAY = 24L * MINUTES_PER_HOUR

    private val DAY_SHORT_FORMATTER: DateTimeFormatter =
        DateTimeFormatter.ofPattern("MMM d", Locale.US)

    private val DAY_LONG_FORMATTER: DateTimeFormatter =
        DateTimeFormatter.ofPattern("EEE, MMM d, yyyy", Locale.US)

    private val HOUR_LABEL_FORMATTER: DateTimeFormatter =
        DateTimeFormatter.ofPattern("HH:00", Locale.US)

    private val RESET_DATE_TIME_FORMATTER: DateTimeFormatter =
        DateTimeFormatter.ofPattern("MMM d, yyyy, h:mm a", Locale.US)

    private val EMAIL_REGEX = Regex("""^([^@\s])[^@\s]*@([^@\s]+)$""")

    fun formatTokens(tokens: Long): String {
        val safe = tokens.coerceAtLeast(0L)
        return when {
            safe >= 1_000_000_000L -> String.format(Locale.US, "%.2fB", safe / 1_000_000_000.0)
            safe >= 1_000_000L -> String.format(Locale.US, "%.2fM", safe / 1_000_000.0)
            safe >= 10_000L -> String.format(Locale.US, "%.1fK", safe / 1_000.0)
            safe >= 1_000L -> String.format(Locale.US, "%.2fK", safe / 1_000.0)
            else -> safe.toString()
        }
    }

    fun formatUsd(usd: Double): String {
        val safe = if (usd.isFinite() && usd > 0.0) usd else 0.0
        return when {
            safe >= 1_000.0 -> String.format(Locale.US, "$%,.0f", safe)
            else -> String.format(Locale.US, "$%.2f", safe)
        }
    }

    fun formatPercent(share: Double): String {
        val clamped = if (share.isFinite()) share.coerceIn(0.0, 1.0) else 0.0
        val pct = clamped * 100.0
        return when {
            pct <= 0.0 -> "0%"
            pct < 1.0 -> "<1%"
            else -> String.format(Locale.US, "%.0f%%", pct)
        }
    }

    fun formatCount(count: Int): String =
        String.format(Locale.US, "%,d", count.coerceAtLeast(0))

    /** Cache-savings multiple against raw cost (`"1.6x"`), or `null` when either input is non-positive. */
    fun formatRatio(savingsUsd: Double, rawCostUsd: Double): String? {
        if (!savingsUsd.isFinite() || !rawCostUsd.isFinite()) return null
        if (rawCostUsd <= 0.0 || savingsUsd <= 0.0) return null
        return String.format(Locale.US, "%.1fx", savingsUsd / rawCostUsd)
    }

    fun formatDuration(millis: Long): String {
        if (millis <= 0L) return "0m"
        if (millis < MINUTE_MS) return "<1m"
        val totalMinutes = millis / MINUTE_MS
        val days = totalMinutes / MINUTES_PER_DAY
        val hours = (totalMinutes % MINUTES_PER_DAY) / MINUTES_PER_HOUR
        val minutes = totalMinutes % MINUTES_PER_HOUR
        return when {
            days > 0L -> "${days}d ${hours}h"
            hours > 0L -> "${hours}h ${minutes}m"
            else -> "${minutes}m"
        }
    }

    fun formatResetCountdown(resetsAtEpochMs: Long?, nowEpochMs: Long): String? {
        val resetsAt = resetsAtEpochMs ?: return null
        val delay = resetsAt - nowEpochMs
        return "↻ ${formatDuration(delay)}"
    }

    fun formatDayShort(dayIso: String): String =
        runCatching { LocalDate.parse(dayIso).format(DAY_SHORT_FORMATTER) }.getOrDefault(dayIso)

    fun formatDayLong(dayIso: String): String =
        runCatching { LocalDate.parse(dayIso).format(DAY_LONG_FORMATTER) }.getOrDefault(dayIso)

    fun formatHourLabel(hourIso: String, zoneId: ZoneId): String =
        runCatching {
            Instant.parse(hourIso).atZone(zoneId).format(HOUR_LABEL_FORMATTER)
        }.getOrDefault(hourIso)

    fun formatResetDateTime(epochMs: Long, zoneId: ZoneId): String =
        Instant.ofEpochMilli(epochMs).atZone(zoneId).format(RESET_DATE_TIME_FORMATTER)

    /** Masks email addresses to `"a•••@domain"` while leaving non-email display names untouched. */
    fun maskAccountEmail(raw: String): String {
        val match = EMAIL_REGEX.matchEntire(raw.trim()) ?: return raw
        return "${match.groupValues[1]}•••@${match.groupValues[2]}"
    }

    /** Exact RN copy from `packages/shared/src/usageFormat.ts:99-106`. */
    fun formatContractMismatch(
        label: String,
        direction: UsageContractMismatchDirection,
    ): String = when (direction) {
        UsageContractMismatchDirection.SERVER_OLDER ->
            "$label runs an older server version and is excluded from totals."
        UsageContractMismatchDirection.CLIENT_OLDER ->
            "This client is older than the server on $label; its usage is excluded from totals."
    }

    /** Exact RN copy from `apps/mobile/src/features/usage/UsageRouteScreen.tsx:798-828`. */
    fun usageEnvironmentStatus(
        env: UsageEnvironmentSummary,
        refreshing: Boolean = false,
    ): String {
        val mismatch = env.contractMismatch
        if (mismatch != null) {
            return formatContractMismatch(env.label, mismatch)
        }
        val error = env.errorMessage?.takeIf { it.isNotBlank() }
        if (error != null) {
            return if (env.hasSummary) "$error Showing saved totals." else error
        }
        if (!env.connected) {
            return if (env.hasSummary) {
                "Disconnected · showing saved usage"
            } else {
                "Waiting for connection…"
            }
        }
        return when (env.progress.kind) {
            UsageEnvProgressKind.LOADING -> "Loading usage…"
            UsageEnvProgressKind.STALE -> "Updating usage…"
            UsageEnvProgressKind.PARTWAY -> {
                val providers = env.progress.updatingProviders
                    .map { raw -> UsageProviderKind.fromId(raw)?.label ?: raw }
                    .distinct()
                when (providers.size) {
                    0 -> "Updating usage…"
                    1 -> "Updating ${providers.first()}…"
                    else -> "Updating ${providers.size} providers…"
                }
            }
            UsageEnvProgressKind.READY -> if (refreshing) "Updating usage…" else "Usage up to date"
        }
    }
}
