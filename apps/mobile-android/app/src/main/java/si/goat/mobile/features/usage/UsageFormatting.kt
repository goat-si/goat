package si.goat.mobile.features.usage

import java.time.Instant
import java.time.LocalDate
import java.time.ZoneId
import java.time.format.DateTimeFormatter
import java.time.format.DecimalStyle
import java.util.Locale
import java.util.concurrent.ConcurrentHashMap

/** Deterministic tabular-numeral and status formatters mirroring `@goat2/shared/usageFormat` and RN Usage. */
object UsageFormatting {

    private const val FORMATTER_CACHE_LIMIT = 32
    private val formatterCache = ConcurrentHashMap<Pair<String, Locale>, DateTimeFormatter>()

    private val EMAIL_REGEX = Regex("""^([^@\s])[^@\s]*@([^@\s]+)$""")

    private fun activeLocale(locale: Locale?): Locale = locale ?: Locale.getDefault()

    private fun isKorean(locale: Locale): Boolean =
        locale.language.equals(Locale.KOREAN.language, ignoreCase = true)

    private fun cachedFormatter(pattern: String, locale: Locale, standardDigits: Boolean = false): DateTimeFormatter {
        val key = (if (standardDigits) "std:$pattern" else pattern) to locale
        formatterCache[key]?.let { return it }
        if (formatterCache.size >= FORMATTER_CACHE_LIMIT) {
            formatterCache.clear()
        }
        val base = DateTimeFormatter.ofPattern(pattern, locale)
        val formatter = if (standardDigits) base.withDecimalStyle(DecimalStyle.STANDARD) else base
        formatterCache[key] = formatter
        return formatter
    }

    fun formatTokens(tokens: Long, locale: Locale = Locale.getDefault()): String {
        val safe = tokens.coerceAtLeast(0L)
        val loc = activeLocale(locale)
        return when {
            safe >= 1_000_000_000L -> String.format(loc, "%.2fB", safe / 1_000_000_000.0)
            safe >= 1_000_000L -> String.format(loc, "%.2fM", safe / 1_000_000.0)
            safe >= 10_000L -> String.format(loc, "%.1fK", safe / 1_000.0)
            safe >= 1_000L -> String.format(loc, "%.2fK", safe / 1_000.0)
            else -> safe.toString()
        }
    }

    fun formatUsd(usd: Double, locale: Locale = Locale.getDefault()): String {
        val safe = if (usd.isFinite() && usd > 0.0) usd else 0.0
        val loc = activeLocale(locale)
        return when {
            safe >= 1_000.0 -> String.format(loc, "$%,.0f", safe)
            else -> String.format(loc, "$%.2f", safe)
        }
    }

    fun formatPercent(share: Double, locale: Locale = Locale.getDefault()): String {
        val clamped = if (share.isFinite()) share.coerceIn(0.0, 1.0) else 0.0
        val pct = clamped * 100.0
        val loc = activeLocale(locale)
        return when {
            pct <= 0.0 -> "0%"
            pct < 1.0 -> "<1%"
            else -> String.format(loc, "%.0f%%", pct)
        }
    }

    fun formatCount(count: Int, locale: Locale = Locale.getDefault()): String =
        String.format(activeLocale(locale), "%,d", count.coerceAtLeast(0))

    /** Cache-savings multiple against raw cost (`"1.6x"`), or `null` when either input is non-positive. */
    fun formatRatio(savingsUsd: Double, rawCostUsd: Double, locale: Locale = Locale.getDefault()): String? {
        if (!savingsUsd.isFinite() || !rawCostUsd.isFinite()) return null
        if (rawCostUsd <= 0.0 || savingsUsd <= 0.0) return null
        return String.format(activeLocale(locale), "%.1fx", savingsUsd / rawCostUsd)
    }

    fun formatDuration(millis: Long): String {
        if (millis <= 0L) return "0m"
        if (millis < 60_000L) return "<1m"
        return RustWave2UsageQueueAdapter.calculateResetCountdown(null, millis, 0L, null, null).durationLabel
    }

    fun formatResetCountdown(resetsAtEpochMs: Long?, nowEpochMs: Long): String? {
        val resetsAt = resetsAtEpochMs ?: return null
        val delay = resetsAt - nowEpochMs
        if (delay in 1L until 60_000L) return "↻ <1m"
        return RustWave2UsageQueueAdapter.calculateResetCountdown(null, resetsAt, nowEpochMs, null, null).quotaResetSuffix
    }

    fun formatDayShort(dayIso: String, locale: Locale = Locale.getDefault()): String {
        val loc = activeLocale(locale)
        val pattern = if (isKorean(loc)) "M월 d일" else "MMM d"
        return runCatching { LocalDate.parse(dayIso).format(cachedFormatter(pattern, loc)) }.getOrDefault(dayIso)
    }

    fun formatDayLong(dayIso: String, locale: Locale = Locale.getDefault()): String {
        val loc = activeLocale(locale)
        val pattern = if (isKorean(loc)) "yyyy년 M월 d일 (E)" else "EEE, MMM d, yyyy"
        return runCatching { LocalDate.parse(dayIso).format(cachedFormatter(pattern, loc)) }.getOrDefault(dayIso)
    }

    fun formatHourLabel(hourIso: String, zoneId: ZoneId, locale: Locale = Locale.getDefault()): String {
        val loc = activeLocale(locale)
        return runCatching {
            Instant.parse(hourIso).atZone(zoneId).format(cachedFormatter("HH:00", loc, standardDigits = true))
        }.getOrDefault(hourIso)
    }

    fun formatResetDateTime(epochMs: Long, zoneId: ZoneId, locale: Locale = Locale.getDefault()): String {
        val loc = activeLocale(locale)
        val pattern = if (isKorean(loc)) "yyyy년 M월 d일 a h:mm" else "MMM d, yyyy, h:mm a"
        return Instant.ofEpochMilli(epochMs).atZone(zoneId).format(cachedFormatter(pattern, loc))
    }

    /** Notice for fleet machines omitted by the host's `omittedMachines` cap (iOS Build 19 `seq 847` parity). */
    fun omittedMachinesNotice(count: Int, locale: Locale = Locale.getDefault()): String {
        val loc = activeLocale(locale)
        val formatted = formatCount(count.coerceAtLeast(0), loc)
        return if (isKorean(loc)) "조회하지 않은 머신: ${formatted}대" else "Machines not asked: $formatted"
    }

    /** Localized `"No reading"` label for empty online peer limit rows. */
    fun noReadingLabel(locale: Locale = Locale.getDefault()): String =
        if (isKorean(activeLocale(locale))) "측정값 없음" else "No reading"

    /** Compact summary title collapsing empty/offline fleet peer cards (iOS Build 19 `seq 847` parity). */
    fun emptyLimitPeersSummary(peers: List<UsagePeerMachine>, locale: Locale = Locale.getDefault()): String {
        val loc = activeLocale(locale)
        val count = peers.size
        val formatted = formatCount(count, loc)
        return if (isKorean(loc)) {
            "한도 정보 없는 머신 ${formatted}대"
        } else if (count == 1) {
            "1 machine without limit readings"
        } else {
            "$formatted machines without limit readings"
        }
    }

    /** Compact online/offline breakdown for collapsed empty limit peers. */
    fun emptyLimitPeersDetail(peers: List<UsagePeerMachine>, locale: Locale = Locale.getDefault()): String {
        val loc = activeLocale(locale)
        val isKo = isKorean(loc)
        val online = peers.count { it.online }
        val offline = peers.size - online
        return when {
            online > 0 && offline > 0 -> if (isKo) {
                "온라인 ${formatCount(online, loc)}대 · 오프라인 ${formatCount(offline, loc)}대"
            } else {
                "${formatCount(online, loc)} online · ${formatCount(offline, loc)} offline"
            }
            online > 0 -> noReadingLabel(loc)
            else -> if (isKo) "오프라인" else "Offline"
        }
    }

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
