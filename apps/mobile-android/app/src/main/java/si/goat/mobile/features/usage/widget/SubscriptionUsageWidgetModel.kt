package si.goat.mobile.features.usage.widget

import si.goat.mobile.features.usage.UsageEnvironmentSummary
import si.goat.mobile.features.usage.UsageLimitAccount
import si.goat.mobile.features.usage.UsageLimitAccountStatus
import si.goat.mobile.features.usage.UsageLimitWindow
import si.goat.mobile.features.usage.UsageLimitWindowKind
import si.goat.mobile.features.usage.UsageProviderKind
import java.time.Instant
import java.time.ZoneId
import java.time.format.DateTimeFormatter
import java.util.Locale
import kotlin.math.roundToInt

const val SNAPSHOT_MAX_AGE_MS: Long = 15L * 60_000L
const val LOW_REMAINING_THRESHOLD: Int = 10
const val DEFAULT_MAX_WINDOWS_PER_PROVIDER: Int = 6
const val MAX_WIDGET_ROWS: Int = 9
const val DEFAULT_WIDGET_WIDTH_DP: Int = 250
const val DEFAULT_WIDGET_HEIGHT_DP: Int = 180

val TRACKED_WIDGET_PROVIDERS: List<UsageProviderKind> = listOf(UsageProviderKind.CODEX, UsageProviderKind.CLAUDE)
val DEFAULT_ALLOWED_WIDGET_SCHEMES: Set<String> =
    setOf("goat2", "goat2-dev", "goat2-preview", "goat2-native", "goat2-native-dev", "goat2-native-preview")

private const val FULL_ROW_HEIGHT_DP = 48
private const val COMPACT_ROW_HEIGHT_DP = 26
private const val OVERFLOW_ROW_HEIGHT_DP = 14
private const val CARD_INSET_DP = 16
private const val FOOTER_HEIGHT_DP = 16
private const val ACCOUNT_GAP_DP = 4
private const val MIN_ACCOUNT_WIDTH_DP = 64

private val WIDGET_TIME_FORMATTER: DateTimeFormatter = DateTimeFormatter.ofPattern("MMM d, h:mm a", Locale.US)
private val SCHEME_PREFIX_REGEX = Regex("^([A-Za-z][A-Za-z0-9+.-]*)://(.*)$")
private val TRAVERSAL_REGEX = Regex("(?i)(?:^|/)(?:\\.\\.|%2e%2e|%2e\\.|\\.%2e)(?:/|$)")
private val HEX_COLOR_REGEX = Regex("^#(?:[0-9A-Fa-f]{6}|[0-9A-Fa-f]{8})$")

data class SubscriptionUsageWidgetAccount(val name: String, val color: String? = null, val remaining: Int? = null)

data class SubscriptionUsageWidgetWindow(
    val kind: UsageLimitWindowKind = UsageLimitWindowKind.OTHER,
    val label: String,
    val remaining: Int,
    val reset: String,
    val accounts: List<SubscriptionUsageWidgetAccount> = emptyList(),
) {
    val isLowRemaining: Boolean get() = remaining <= LOW_REMAINING_THRESHOLD
}

data class SubscriptionUsageWidgetProviderState(
    val name: String,
    val detail: String,
    val windows: List<SubscriptionUsageWidgetWindow> = emptyList(),
    val expiresAt: Long = 0L,
    val totalWindows: Int = 0,
) {
    val label: String get() = name
}

data class SubscriptionUsageWidgetSnapshot(
    val url: String = "",
    val checkedAt: Long = 0L,
    val providers: List<SubscriptionUsageWidgetProviderState>? = null,
    val theme: SubscriptionUsageWidgetTheme? = null,
) {
    fun toJson(): String = WidgetSnapshotJson.encode(this)

    companion object {
        fun fromJson(raw: String): SubscriptionUsageWidgetSnapshot? = WidgetSnapshotJson.decode(raw)
        fun unpaired(
            deepLinkUrl: String = "",
            theme: SubscriptionUsageWidgetTheme? = null,
        ): SubscriptionUsageWidgetSnapshot =
            SubscriptionUsageWidgetSnapshot(sanitizeWidgetDeepLink(deepLinkUrl), 0L, null, theme)
    }
}

sealed interface WidgetRenderRow {
    data class WindowRow(
        val provider: String,
        val window: SubscriptionUsageWidgetWindow,
        val showResetLine: Boolean,
        val showAccountBreakdown: Boolean,
    ) : WidgetRenderRow {
        val headerText: String get() = "$provider · ${window.label} · ${window.remaining}% left"
        val isLowRemaining: Boolean get() = window.remaining <= LOW_REMAINING_THRESHOLD
        fun accountSummaryText(): String = window.accounts.joinToString(" · ") { acct ->
            "${acct.name} · ${acct.remaining?.let { "$it%" } ?: "No reading"}"
        }
    }

    data class MessageRow(val provider: String, val detail: String) : WidgetRenderRow {
        val text: String get() = "$provider · $detail"
    }
}

data class WidgetRenderPlan(
    val rows: List<WidgetRenderRow>,
    val hiddenCount: Int,
    val isFullMode: Boolean,
    val rowHeightDp: Int,
    val footerText: String,
    val deepLinkUrl: String,
) {
    val overflowText: String? get() = if (hiddenCount > 0) "$hiddenCount more in GOAT" else null
    val totalItemCount: Int get() = rows.size + if (hiddenCount > 0) 1 else 0
}

fun buildWidgetSnapshot(
    environments: List<UsageEnvironmentSummary>,
    nowEpochMs: Long,
    deepLinkUrl: String = "",
    zoneId: ZoneId = ZoneId.systemDefault(),
    maxWindowsPerProvider: Int = DEFAULT_MAX_WINDOWS_PER_PROVIDER,
    includeAccountBreakdown: Boolean = true,
    theme: SubscriptionUsageWidgetTheme? = null,
): SubscriptionUsageWidgetSnapshot {
    val sanitizedUrl = sanitizeWidgetDeepLink(deepLinkUrl)
    if (environments.isEmpty()) {
        return SubscriptionUsageWidgetSnapshot(url = sanitizedUrl, checkedAt = 0L, providers = null, theme = theme)
    }

    val configured = LinkedHashSet<UsageProviderKind>()
    val mergedAccounts = LinkedHashMap<String, UsageLimitAccount>()
    for (env in environments) {
        env.configuredWidgetProviders.filterTo(configured) { it in TRACKED_WIDGET_PROVIDERS }
        for (group in env.limitGroups) {
            for (account in group.accounts) {
                if (account.provider !in TRACKED_WIDGET_PROVIDERS) continue
                val key = "${account.provider.id}:${account.key.trim().lowercase(Locale.US)}"
                val existing = mergedAccounts[key]
                mergedAccounts[key] = if (existing == null) {
                    account
                } else {
                    val winner = if (account.observedAtEpochMs > existing.observedAtEpochMs) account else existing
                    winner.copy(
                        displayName = existing.displayName.ifBlank { account.displayName },
                        email = existing.email ?: account.email,
                        accentHex = existing.accentHex ?: account.accentHex,
                        aggregated = existing.isCountedForWidget() || account.isCountedForWidget(),
                    )
                }
            }
        }
    }

    val trackedAccounts = mergedAccounts.values.toList()
    if (environments.none { it.connected } && trackedAccounts.isEmpty() && configured.isEmpty()) {
        return SubscriptionUsageWidgetSnapshot(sanitizedUrl, 0L, null, theme)
    }

    val countedObserved = trackedAccounts.filter { it.isCountedForWidget() }.map { it.observedAtEpochMs }
    val globalCheckedAt = if (countedObserved.isNotEmpty() && countedObserved.all { it > 0L }) countedObserved.min() else 0L
    val providers = TRACKED_WIDGET_PROVIDERS
        .filter { p -> p in configured || trackedAccounts.any { it.provider == p } }
        .map { p ->
            buildProviderState(p, trackedAccounts.filter { it.provider == p }, nowEpochMs, zoneId, maxWindowsPerProvider, includeAccountBreakdown)
        }
    return SubscriptionUsageWidgetSnapshot(sanitizedUrl, globalCheckedAt, providers, theme)
}

fun planWidgetRender(
    snapshot: SubscriptionUsageWidgetSnapshot,
    widthDp: Int = DEFAULT_WIDGET_WIDTH_DP,
    heightDp: Int = DEFAULT_WIDGET_HEIGHT_DP,
    nowEpochMs: Long,
    zoneId: ZoneId = ZoneId.systemDefault(),
): WidgetRenderPlan {
    val effectiveProviders = snapshot.providers ?: listOf(
        SubscriptionUsageWidgetProviderState(UsageProviderKind.CODEX.widgetLabel, "Open GOAT to connect"),
        SubscriptionUsageWidgetProviderState(UsageProviderKind.CLAUDE.widgetLabel, "Open GOAT to connect"),
    )

    var omitted = 0
    val positioned = mutableListOf<PositionedLine>()
    for (provider in effectiveProviders) {
        val stale = provider.windows.isNotEmpty() && provider.expiresAt > 0L && nowEpochMs >= provider.expiresAt
        if (stale || provider.windows.isEmpty()) {
            positioned.add(PositionedLine(0, provider.name, null, if (stale) "Expired · Open GOAT to refresh" else provider.detail))
        } else {
            omitted += (provider.totalWindows - provider.windows.size).coerceAtLeast(0)
            provider.windows
                .sortedWith(compareBy<SubscriptionUsageWidgetWindow> { windowKindOrder(it.kind) }.thenBy { it.remaining })
                .forEachIndexed { pos, window -> positioned.add(PositionedLine(pos, provider.name, window, null)) }
        }
    }

    val lines = positioned.sortedBy { it.position }
    val contentHeightDp = (heightDp - CARD_INSET_DP * 2 - FOOTER_HEIGHT_DP).coerceAtLeast(0)
    val contentWidthDp = (widthDp - CARD_INSET_DP * 2).coerceAtLeast(0)
    val isFullMode = lines.size <= MAX_WIDGET_ROWS &&
        lines.size * FULL_ROW_HEIGHT_DP + (if (omitted > 0) OVERFLOW_ROW_HEIGHT_DP else 0) <= contentHeightDp
    val rowHeightDp = if (isFullMode) FULL_ROW_HEIGHT_DP else COMPACT_ROW_HEIGHT_DP
    val hasOverflow = omitted > 0 || lines.size > MAX_WIDGET_ROWS || lines.size * rowHeightDp > contentHeightDp
    val availableHeightDp = (contentHeightDp - if (hasOverflow) OVERFLOW_ROW_HEIGHT_DP else 0).coerceAtLeast(0)
    val shown = lines.take((availableHeightDp / rowHeightDp).coerceIn(0, MAX_WIDGET_ROWS))
    val hidden = (omitted + lines.size - shown.size).coerceAtLeast(0)

    val rows = shown.map { line ->
        val window = line.window
        if (window == null) {
            WidgetRenderRow.MessageRow(line.provider, line.detail.orEmpty())
        } else {
            val accts = window.accounts
            val acctWidthDp = if (accts.size > 1) (contentWidthDp - ACCOUNT_GAP_DP * (accts.size - 1)) / accts.size else 0
            WidgetRenderRow.WindowRow(
                provider = line.provider,
                window = window,
                showResetLine = isFullMode,
                showAccountBreakdown = isFullMode && accts.size in 2..5 && acctWidthDp >= MIN_ACCOUNT_WIDTH_DP,
            )
        }
    }
    val footer = if (snapshot.checkedAt > 0L) "As of ${formatWidgetTimestamp(snapshot.checkedAt, zoneId)}" else "Tap to connect in GOAT"
    return WidgetRenderPlan(rows, hidden, isFullMode, rowHeightDp, footer, sanitizeWidgetDeepLink(snapshot.url))
}

fun sanitizeWidgetDeepLink(
    url: String?,
    allowedSchemes: Set<String> = DEFAULT_ALLOWED_WIDGET_SCHEMES,
): String {
    if (url.isNullOrEmpty() || url.trim() != url || url.contains('#')) return ""
    if (url.any { it.code <= 0x1F || it.code == 0x7F || it.isWhitespace() }) return ""
    val match = SCHEME_PREFIX_REGEX.matchEntire(url) ?: return ""
    val scheme = match.groupValues[1].lowercase(Locale.US)
    if (allowedSchemes.none { it.equals(scheme, ignoreCase = true) }) return ""

    val afterScheme = match.groupValues[2]
    val queryIdx = afterScheme.indexOf('?')
    val routePart = if (queryIdx >= 0) afterScheme.substring(0, queryIdx) else afterScheme
    val queryPart = if (queryIdx >= 0) afterScheme.substring(queryIdx + 1) else ""
    if (routePart.any { it == '@' || it == '\\' || it == ':' } || TRAVERSAL_REGEX.containsMatchIn(routePart)) {
        return ""
    }
    if (routePart.trimStart('/') != "settings/usage") return ""
    if (queryPart.isNotEmpty() && queryPart != "tab=limits") return ""
    return url
}

fun formatWidgetTimestamp(epochMs: Long, zoneId: ZoneId = ZoneId.systemDefault()): String =
    Instant.ofEpochMilli(epochMs).atZone(zoneId).format(WIDGET_TIME_FORMATTER)

internal fun windowKindOrder(kind: UsageLimitWindowKind): Int = when (kind) {
    UsageLimitWindowKind.SESSION -> 0
    UsageLimitWindowKind.WEEKLY -> 1
    UsageLimitWindowKind.OTHER -> 2
}

private fun UsageLimitAccount.isCountedForWidget(): Boolean =
    aggregated && status != UsageLimitAccountStatus.PAUSED && status != UsageLimitAccountStatus.REAUTH

private data class PositionedLine(
    val position: Int,
    val provider: String,
    val window: SubscriptionUsageWidgetWindow?,
    val detail: String?,
)

private data class AccountWindowEntry(val account: UsageLimitAccount, val window: UsageLimitWindow)
private data class AccountColumn(val account: UsageLimitAccount, val window: UsageLimitWindow?)
private data class PooledReset(val account: UsageLimitAccount, val atEpochMs: Long) {
    val isUpcoming: Boolean get() = account.observedAtEpochMs > 0L && atEpochMs > account.observedAtEpochMs
}

private data class PooledWindow(
    val kind: UsageLimitWindowKind,
    val label: String,
    val remainingPercent: Int,
    val resets: List<PooledReset>,
    val columns: List<AccountColumn>,
)

private fun poolKey(provider: UsageProviderKind, window: UsageLimitWindow): String =
    if (provider == UsageProviderKind.CODEX) window.kind.wireName else "${window.kind.wireName}:${window.id}"

private fun buildProviderState(
    provider: UsageProviderKind,
    accounts: List<UsageLimitAccount>,
    nowEpochMs: Long,
    zoneId: ZoneId,
    maxWindowsPerProvider: Int,
    includeAccountBreakdown: Boolean,
): SubscriptionUsageWidgetProviderState {
    val name = provider.widgetLabel
    if (accounts.isEmpty()) return SubscriptionUsageWidgetProviderState(name, "No limits available")

    val orderWindow = accounts.flatMap { it.windows }
        .minWithOrNull(compareBy<UsageLimitWindow> { windowKindOrder(it.kind) }.thenBy { it.id })
    val sortedAccounts = accounts.sortedWith(
        compareBy<UsageLimitAccount> { acct ->
            orderWindow?.let { target ->
                acct.windows.firstOrNull { poolKey(provider, it) == poolKey(provider, target) }?.resetsAtEpochMs
            } ?: Long.MAX_VALUE
        }
            .thenBy { (it.displayName.ifBlank { it.email ?: it.key }).lowercase(Locale.US) }
            .thenBy { it.key },
    )

    val grouped = LinkedHashMap<String, MutableList<AccountWindowEntry>>()
    for (acct in sortedAccounts) {
        for (window in acct.windows) {
            val baseKey = poolKey(provider, window)
            val key = if (grouped[baseKey]?.any { it.account.key == acct.key } == true) {
                "${window.kind.wireName}:${window.id}"
            } else {
                baseKey
            }
            grouped.getOrPut(key) { mutableListOf() }.add(AccountWindowEntry(acct, window))
        }
    }

    val weeklySpentKeys = sortedAccounts
        .filter { acct -> acct.windows.any { it.kind == UsageLimitWindowKind.WEEKLY && it.usedPercent >= 100.0 } }
        .mapTo(HashSet()) { it.key }

    val pooledWindows = grouped.values.mapNotNull { allEntries ->
        val counted = allEntries.filter { it.account.isCountedForWidget() }
        if (counted.isEmpty()) return@mapNotNull null
        val first = counted.first().window
        val avgUsed = counted.map { entry ->
            val weeklyBlocked = entry.window.kind == UsageLimitWindowKind.SESSION && entry.account.key in weeklySpentKeys
            if (weeklyBlocked) 100.0 else entry.window.usedPercent.coerceIn(0.0, 100.0)
        }.sorted().average()
        val remaining = (100.0 - avgUsed).roundToInt().coerceIn(0, 100)
        val resets = counted.mapNotNull { e -> e.window.resetsAtEpochMs?.let { PooledReset(e.account, it) } }
            .sortedBy { it.atEpochMs }
        val byKey = allEntries.associateBy { it.account.key }
        PooledWindow(first.kind, first.label, remaining, resets, sortedAccounts.map { AccountColumn(it, byKey[it.key]?.window) })
    }
    if (pooledWindows.isEmpty()) return SubscriptionUsageWidgetProviderState(name, "No limits available")

    val countedObserved = sortedAccounts.filter { it.isCountedForWidget() }.map { it.observedAtEpochMs }
    val checkedAt = if (countedObserved.isNotEmpty() && countedObserved.all { it > 0L }) countedObserved.min() else 0L
    val earliestReset = pooledWindows.flatMap { it.resets }.filter { it.isUpcoming }.minOfOrNull { it.atEpochMs }
        ?: Long.MAX_VALUE
    val expiresAt = if (checkedAt > 0L) minOf(checkedAt + SNAPSHOT_MAX_AGE_MS, earliestReset) else 0L
    if (expiresAt <= 0L || expiresAt <= nowEpochMs) {
        return SubscriptionUsageWidgetProviderState(name, "Open GOAT to refresh")
    }

    val byTightest = pooledWindows.sortedWith(
        compareBy<PooledWindow> { it.remainingPercent }.thenBy { windowKindOrder(it.kind) }.thenBy { it.label },
    )
    val prioritized = LinkedHashSet<PooledWindow>().apply {
        byTightest.firstOrNull { it.kind == UsageLimitWindowKind.SESSION }?.let(::add)
        byTightest.firstOrNull { it.kind == UsageLimitWindowKind.WEEKLY }?.let(::add)
        addAll(byTightest)
    }
    val selected = prioritized.take(maxWindowsPerProvider.coerceAtLeast(1)).sortedWith(
        compareBy<PooledWindow> { windowKindOrder(it.kind) }.thenBy { it.remainingPercent }.thenBy { it.label },
    )

    val widgetWindows = selected.map { pooled ->
        val firstReset = pooled.resets.firstOrNull()
        val resetLine = when {
            firstReset == null -> "Reset time unavailable"
            firstReset.isUpcoming -> "Next reset ${formatWidgetTimestamp(firstReset.atEpochMs, zoneId)}"
            else -> "Reset ${formatWidgetTimestamp(firstReset.atEpochMs, zoneId)}"
        }
        SubscriptionUsageWidgetWindow(
            kind = pooled.kind,
            label = pooled.label,
            remaining = pooled.remainingPercent,
            reset = resetLine,
            accounts = if (includeAccountBreakdown && pooled.columns.size in 2..5) deriveAccountLabels(pooled.columns) else emptyList(),
        )
    }
    val detail = if (sortedAccounts.size > 1) "${sortedAccounts.size} accounts · pooled" else "Subscription remaining"
    return SubscriptionUsageWidgetProviderState(name, detail, widgetWindows, expiresAt, pooledWindows.size)
}

private fun deriveAccountLabels(columns: List<AccountColumn>): List<SubscriptionUsageWidgetAccount> {
    val usedNames = HashSet<String>()
    val slots = arrayOfNulls<SubscriptionUsageWidgetAccount>(columns.size)
    for ((displayIdx, col) in columns.mapIndexed { i, c -> i to c }.sortedByDescending { it.second.account.key }) {
        val base = baseWidgetAccountLabel(col.account.displayName, col.account.email)
        var candidate = base
        var suffix = 2
        while (!usedNames.add(candidate)) candidate = "$base${suffix++}"
        slots[displayIdx] = SubscriptionUsageWidgetAccount(
            name = candidate,
            color = col.account.accentHex?.trim()?.takeIf { HEX_COLOR_REGEX.matches(it) },
            remaining = col.window?.remainingPercent,
        )
    }
    return slots.filterNotNull()
}

private fun baseWidgetAccountLabel(displayName: String?, email: String?): String {
    val trimmed = displayName?.trim().orEmpty()
    if (trimmed.isNotEmpty() && !trimmed.contains('@')) return trimmed
    val source = email?.trim()?.takeIf { it.isNotEmpty() } ?: trimmed
    val at = source.indexOf('@')
    if (at >= 0 && at + 1 < source.length) {
        val local = source.substring(0, at).firstOrNull()?.toString().orEmpty()
        val domain = source.substring(at + 1).firstOrNull()?.toString().orEmpty()
        if (domain.isNotEmpty()) return (local + domain).uppercase(Locale.US)
    }
    return "Account"
}

private object WidgetSnapshotJson {
    fun encode(s: SubscriptionUsageWidgetSnapshot): String = buildString {
        append("{\"url\":").appendStr(s.url).append(",\"checkedAt\":").append(s.checkedAt).append(",\"providers\":")
        val providers = s.providers
        if (providers == null) {
            append("null")
        } else {
            append('[')
            providers.forEachIndexed { i, p ->
                if (i > 0) append(',')
                append("{\"name\":").appendStr(p.name).append(",\"detail\":").appendStr(p.detail)
                    .append(",\"expiresAt\":").append(p.expiresAt).append(",\"totalWindows\":").append(p.totalWindows)
                    .append(",\"windows\":[")
                p.windows.forEachIndexed { j, w ->
                    if (j > 0) append(',')
                    append("{\"kind\":").appendStr(w.kind.wireName).append(",\"label\":").appendStr(w.label)
                        .append(",\"remaining\":").append(w.remaining).append(",\"reset\":").appendStr(w.reset)
                    if (w.accounts.isNotEmpty()) {
                        append(",\"accounts\":[")
                        w.accounts.forEachIndexed { k, a ->
                            if (k > 0) append(',')
                            append("{\"name\":").appendStr(a.name)
                            a.color?.let { append(",\"color\":").appendStr(it) }
                            a.remaining?.let { append(",\"remaining\":").append(it) }
                            append('}')
                        }
                        append(']')
                    }
                    append('}')
                }
                append("]}")
            }
            append(']')
        }
        s.theme?.let { widgetTheme ->
            append(",\"theme\":")
            encodeWidgetThemeJson(this, widgetTheme) { appendStr(it) }
        }
        append('}')
    }

    @Suppress("UNCHECKED_CAST")
    fun decode(raw: String): SubscriptionUsageWidgetSnapshot? = runCatching {
        val root = Parser(raw).parseRoot()
        val providers = root["providers"]?.let { value ->
            (value as List<Map<String, Any?>>).map { p ->
                val rawWins = (p["windows"] as? List<Map<String, Any?>>).orEmpty()
                SubscriptionUsageWidgetProviderState(
                    name = p["name"] as String,
                    detail = p["detail"] as? String ?: "",
                    expiresAt = (p["expiresAt"] as? Number)?.toLong() ?: 0L,
                    totalWindows = (p["totalWindows"] as? Number)?.toInt() ?: rawWins.size,
                    windows = rawWins.map { w ->
                        val kind = when (w["kind"] as? String) {
                            "session" -> UsageLimitWindowKind.SESSION
                            "weekly" -> UsageLimitWindowKind.WEEKLY
                            else -> UsageLimitWindowKind.OTHER
                        }
                        val accts = (w["accounts"] as? List<Map<String, Any?>>).orEmpty().map { a ->
                            SubscriptionUsageWidgetAccount(a["name"] as String, a["color"] as? String, (a["remaining"] as? Number)?.toInt())
                        }
                        SubscriptionUsageWidgetWindow(kind, w["label"] as String, (w["remaining"] as Number).toInt(), w["reset"] as? String ?: "", accts)
                    },
                )
            }
        }
        val theme = decodeWidgetThemeJson(root["theme"])
        SubscriptionUsageWidgetSnapshot(
            url = root["url"] as? String ?: "",
            checkedAt = (root["checkedAt"] as? Number)?.toLong() ?: 0L,
            providers = providers,
            theme = theme,
        )
    }.getOrNull()

    private fun StringBuilder.appendStr(value: String): StringBuilder {
        append('"')
        for (ch in value) {
            when (ch) {
                '"' -> append("\\\""); '\\' -> append("\\\\"); '\b' -> append("\\b"); '\u000C' -> append("\\f")
                '\n' -> append("\\n"); '\r' -> append("\\r"); '\t' -> append("\\t")
                else -> if (ch.code < 0x20) append(String.format(Locale.US, "\\u%04x", ch.code)) else append(ch)
            }
        }
        return append('"')
    }

    private class Parser(private val src: String) {
        private var pos = 0

        fun parseRoot(): Map<String, Any?> {
            skipWs()
            return readObject().also { skipWs(); check(pos == src.length) { "Trailing tokens at $pos" } }
        }

        private fun readValue(): Any? {
            skipWs(); check(pos < src.length) { "Unexpected EOF" }
            return when (src[pos]) {
                '{' -> readObject()
                '[' -> readArray()
                '"' -> readString()
                't' -> { expect("true"); true }
                'f' -> { expect("false"); false }
                'n' -> { expect("null"); null }
                else -> readNumber()
            }
        }

        private fun readObject(): Map<String, Any?> {
            expect('{'); val map = LinkedHashMap<String, Any?>(); skipWs()
            if (pos < src.length && src[pos] == '}') { pos++; return map }
            while (true) {
                skipWs(); val key = readString(); skipWs(); expect(':'); map[key] = readValue(); skipWs()
                check(pos < src.length) { "Unterminated object" }
                when (src[pos++]) { ',' -> continue; '}' -> return map; else -> error("Expected ',' or '}'") }
            }
        }

        private fun readArray(): List<Any?> {
            expect('['); val list = mutableListOf<Any?>(); skipWs()
            if (pos < src.length && src[pos] == ']') { pos++; return list }
            while (true) {
                list.add(readValue()); skipWs(); check(pos < src.length) { "Unterminated array" }
                when (src[pos++]) { ',' -> continue; ']' -> return list; else -> error("Expected ',' or ']'") }
            }
        }

        private fun readString(): String {
            expect('"'); val sb = StringBuilder()
            while (pos < src.length) {
                when (val ch = src[pos++]) {
                    '"' -> return sb.toString()
                    '\\' -> {
                        check(pos < src.length) { "Unterminated escape" }
                        when (val esc = src[pos++]) {
                            '"', '\\', '/' -> sb.append(esc)
                            'b' -> sb.append('\b'); 'f' -> sb.append('\u000C'); 'n' -> sb.append('\n')
                            'r' -> sb.append('\r'); 't' -> sb.append('\t')
                            'u' -> {
                                check(pos + 4 <= src.length) { "Short unicode escape" }
                                sb.append(src.substring(pos, pos + 4).toInt(16).toChar()); pos += 4
                            }
                            else -> error("Invalid escape \\$esc")
                        }
                    }
                    else -> sb.append(ch)
                }
            }
            error("Unterminated string")
        }

        private fun readNumber(): Number {
            val start = pos
            while (pos < src.length && src[pos] in "-0123456789.eE+") pos++
            val token = src.substring(start, pos); check(token.isNotEmpty()) { "Invalid number" }
            return token.toLongOrNull() ?: token.toDouble()
        }

        private fun expect(c: Char) { check(pos < src.length && src[pos] == c) { "Expected '$c'" }; pos++ }
        private fun expect(s: String) { check(src.startsWith(s, pos)) { "Expected '$s'" }; pos += s.length }
        private fun skipWs() { while (pos < src.length && src[pos].isWhitespace()) pos++ }
    }
}
