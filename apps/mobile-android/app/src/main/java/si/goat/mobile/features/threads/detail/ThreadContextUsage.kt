package si.goat.mobile.features.threads.detail

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.semantics.ProgressBarRangeInfo
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.progressBarRangeInfo
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import java.text.SimpleDateFormat
import java.util.Locale
import java.util.TimeZone
import kotlin.math.roundToInt
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.flowOf
import kotlinx.coroutines.flow.map
import org.json.JSONObject
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.threads.resolveLiveThreadRuntime

/** The host's ThreadTokenUsageSnapshot (crates/goat2-contracts/src/usage.rs), reduced to what the meter needs. */
internal data class ThreadContextUsage(
    val usedTokens: Long,
    val maxTokens: Long? = null,
    val lastUsedTokens: Long? = null,
    val lastInputTokens: Long? = null,
    val autoCompactThreshold: Long? = null,
) {
    /** 0..1 for the meter, or null when the model's window size is unknown. */
    val fraction: Float?
        get() = maxTokens?.let { (usedTokens.toFloat() / it.toFloat()).coerceIn(0f, 1f) }

    /** Same fallbacks as isPreCompactionRecommended (packages/goat2-client/src/preCompaction.ts). */
    val preCompactForkRecommended: Boolean
        get() {
            val limit = maxTokens ?: autoCompactThreshold ?: return false
            val used = lastUsedTokens ?: lastInputTokens ?: usedTokens
            return used.toDouble() / limit.toDouble() >= PRE_COMPACT_RATIO
        }

    /** RN formatMobileContextUsageSummary (ComposerStatusSheet.tsx). Null when there is nothing to report. */
    fun summary(ko: Boolean = ComposerCopy.isKorean()): String? {
        val max = maxTokens
        if (max == null) {
            if (usedTokens <= 0L) return null
            val used = formatCompactStatusTokens(usedTokens)
            return if (ko) "토큰 ${used}개 사용" else "$used tokens used"
        }
        val percent = (usedTokens.toDouble() / max.toDouble() * 100.0).coerceIn(0.0, 100.0)
        val percentText = if (percent < 10.0) {
            String.format(Locale.US, "%.1f", percent).removeSuffix(".0")
        } else {
            percent.roundToInt().toString()
        }
        val amount = "${formatCompactStatusTokens(usedTokens)} / ${formatCompactStatusTokens(max)}"
        return if (ko) "$percentText% 사용 (토큰 $amount)" else "$percentText% used ($amount tokens)"
    }

    companion object {
        const val PRE_COMPACT_RATIO = 0.65

        fun parse(json: JSONObject?): ThreadContextUsage? {
            if (json == null) return null
            fun count(key: String): Long? =
                if (json.has(key) && !json.isNull(key)) json.optLong(key, -1L).takeIf { it >= 0L } else null
            return ThreadContextUsage(
                usedTokens = count("usedTokens") ?: return null,
                maxTokens = count("maxTokens")?.takeIf { it > 0L },
                lastUsedTokens = count("lastUsedTokens"),
                lastInputTokens = count("lastInputTokens"),
                autoCompactThreshold = count("autoCompactThreshold")?.takeIf { it > 0L },
            )
        }
    }
}

/** One observation of the context: when it was made, and the usage, or null after a clear or branch switch. */
internal data class ThreadContextUsageReading(val atMs: Long?, val usage: ThreadContextUsage?)

/**
 * The context usage of one thread. Live thread_usage frames only arrive during a run, so [loadStored] reads the last
 * finished run from the log for a thread that is idle. The newer of the two wins.
 */
internal class ThreadContextUsageSource(
    private val coreClient: GoatCoreClient,
    private val threadKey: String,
) {
    private val stored = MutableStateFlow<ThreadContextUsageReading?>(null)

    fun observe(): Flow<ThreadContextUsage?> = observeReading().map { it?.usage }.distinctUntilChanged()

    fun observeReading(): Flow<ThreadContextUsageReading?> {
        val live: Flow<ThreadContextUsageReading?> = resolveLiveThreadRuntime(coreClient)
            ?.frames
            ?.threadUsageByScopedId
            ?.map { events ->
                events[threadKey]?.let { event ->
                    ThreadContextUsageReading(parseInstantMs(event.updatedAt), ThreadContextUsage.parse(event.usageJson))
                }
            }
            ?: flowOf(null)
        return combine(live, stored) { a, b -> newerReading(a, b) }.distinctUntilChanged()
    }

    suspend fun loadStored() {
        ThreadSyncStore.awaitFirstPage(threadKey, coreClient)
        val rpc = coreClient as? LiveViewHostRpc ?: return
        val scoped = HostScopedThreadId.parse(threadKey)
        if (scoped.threadId.isBlank()) return
        val (transportEnv, machine) =
            DeferredWorkPageHelper.resolveTransportAndMachine(coreClient, scoped.environmentId.ifBlank { null })
        // The host requires a bound: the largest one asks for the newest page.
        var before = MAX_SAFE_WIRE_INTEGER
        repeat(MAX_PAGES) {
            val params = JSONObject().put("threadId", scoped.threadId).put("before", before).put("limit", PAGE_LIMIT)
            machine?.let { params.put("machine", it) }
            val result = rpc.performLiveViewRpc(transportEnv, "read_page", params, null)
            if (result !is CoreValueResult.Success) return
            val page = parseStoredUsagePage(result.value) ?: return
            if (page.reading != null) {
                stored.value = page.reading
                return
            }
            val oldest = page.oldestSeq
            if (!page.hasMore || oldest == null || oldest <= 1L || oldest >= before) return
            before = oldest
        }
    }

    private companion object {
        const val PAGE_LIMIT = 200
        const val MAX_PAGES = 3
    }
}

internal fun newerReading(live: ThreadContextUsageReading?, stored: ThreadContextUsageReading?): ThreadContextUsageReading? {
    if (live == null || stored == null) return live ?: stored
    val liveAt = live.atMs ?: return live
    val storedAt = stored.atMs ?: return live
    return if (storedAt > liveAt) stored else live
}

internal data class StoredUsagePage(val reading: ThreadContextUsageReading?, val oldestSeq: Long?, val hasMore: Boolean)

/** Finds the newest line of a read_page answer that says something about the context. */
internal fun parseStoredUsagePage(rawJson: String): StoredUsagePage? {
    val root = runCatching { JSONObject(rawJson) }.getOrNull() ?: return null
    val page = root.optJSONObject("page") ?: root
    val lines = page.optJSONArray("lines") ?: return null
    var newestSeq = -1L
    var oldestSeq: Long? = null
    var reading: ThreadContextUsageReading? = null
    for (i in 0 until lines.length()) {
        val line = lines.optJSONObject(i) ?: continue
        val seq = line.optLong("seq", -1L)
        if (seq > 0L) oldestSeq = minOf(oldestSeq ?: seq, seq)
        val usage = when (line.optString("type")) {
            "run.finished" -> ThreadContextUsage.parse(line.optJSONObject("tokenUsage")) ?: continue
            "session.cleared", "branch.switched" -> null
            else -> continue
        }
        if (seq > newestSeq) {
            newestSeq = seq
            reading = ThreadContextUsageReading(parseInstantMs(line.optString("at")), usage)
        }
    }
    return StoredUsagePage(reading, oldestSeq, page.optBoolean("hasMore", root.optBoolean("hasMore", false)))
}

private val HOST_TIMESTAMP = Regex("""(\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2})(?:\.(\d{1,9}))?Z""")

/** Host log times are UTC. java.time is missing on Android 7 (API 24 and 25), which the app still supports. */
private fun parseInstantMs(raw: String): Long? {
    val match = HOST_TIMESTAMP.matchEntire(raw.trim()) ?: return null
    val format = SimpleDateFormat("yyyy-MM-dd'T'HH:mm:ss", Locale.US).apply { timeZone = TimeZone.getTimeZone("UTC") }
    val seconds = runCatching { format.parse(match.groupValues[1]) }.getOrNull() ?: return null
    return seconds.time + match.groupValues[2].padEnd(3, '0').take(3).toLong()
}

internal object ThreadContextUsageCopy {
    fun meter(ko: Boolean = ComposerCopy.isKorean()): String = if (ko) "컨텍스트 사용량" else "Context usage"
    fun fork(ko: Boolean = ComposerCopy.isKorean()): String = if (ko) "압축 전 분기" else "Pre-compact fork"
    fun forkHint(ko: Boolean = ComposerCopy.isKorean()): String =
        if (ko) "압축되기 전에 전체 컨텍스트로 새 스레드를 시작합니다."
        else "Start a new thread with the full context before it is compacted."

    fun usage(ko: Boolean = ComposerCopy.isKorean()): String = if (ko) "사용량" else "Usage"
    fun usageLoading(ko: Boolean = ComposerCopy.isKorean()): String = if (ko) "불러오는 중…" else "Loading…"
    fun usageUnavailable(ko: Boolean = ComposerCopy.isKorean()): String =
        if (ko) "사용량을 불러올 수 없습니다." else "Usage is not available."

    fun boardUnavailable(ko: Boolean = ComposerCopy.isKorean()): String =
        if (ko) "여기에서는 스레드 보드를 열 수 없습니다." else "The thread board cannot be opened here."
}

@Composable
internal fun ThreadContextMeter(fraction: Float, modifier: Modifier = Modifier) {
    val colors = GoatTheme.colors
    val label = ThreadContextUsageCopy.meter()
    Box(
        modifier = modifier
            .fillMaxWidth()
            .height(4.dp)
            .clip(CircleShape)
            .background(colors.border)
            .semantics {
                contentDescription = label
                progressBarRangeInfo = ProgressBarRangeInfo(fraction, 0f..1f)
            },
    ) {
        Box(Modifier.fillMaxHeight().fillMaxWidth(fraction).clip(CircleShape).background(colors.foreground))
    }
}
