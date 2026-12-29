package si.goat.mobile.features.bots

import java.time.DayOfWeek
import java.time.Instant
import java.util.Locale
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.ffi.Wave2DirectRichAndMediaUniFfi
import si.goat.mobile.features.bots.chat.GoatBotChatTab
import si.goat.mobile.features.bots.chat.GoatBotRoutine
import si.goat.mobile.features.bots.chat.GoatBotRoutineFormat
import si.goat.mobile.features.bots.chat.GoatBotRoutineRecentRun
import si.goat.mobile.features.bots.chat.GoatBotRoutineSchedule

data class FfiBotSessionEnvelope(val schemaVersion: Int, val payloadJson: String)

/**
 * Zero-reflection, R8-safe Wave-2 adapter mirroring Rust UniFFI `BotSessionStoreHandle`
 * (`origin/goat2_rust_wave2_base:crates/goat2-client-ffi/src/domains_parity_ffi/bot_session.rs`).
 */
interface RustWave2BotSessionAdapter : AutoCloseable {
    fun schemaVersion(): Int
    fun hydrateHotShellBotsJson(scopeKey: String, payloadJson: String, nowMs: Long): FfiBotSessionEnvelope
    fun setHostStateJson(payloadJson: String): FfiBotSessionEnvelope
    fun ingestHostFrameJson(environmentId: String, rawFrameJson: String, nowMs: Long): FfiBotSessionEnvelope
    fun applyBotChatTabResponseJson(environmentId: String, rawResponseJson: String, nowMs: Long): FfiBotSessionEnvelope
    fun ingestRoutinesJson(environmentId: String, rawJson: String): FfiBotSessionEnvelope
    fun ingestThreadPageJson(environmentId: String, threadId: String, rawPageJson: String, canOperate: Boolean): FfiBotSessionEnvelope
    fun selectChatTab(environmentId: String, botId: String, threadId: String): FfiBotSessionEnvelope
    fun isBotsSyncing(scopeKey: String): Boolean
    fun projectRoster(scopeKey: String, nowMs: Long): FfiBotSessionEnvelope
    /** [requestJson] is a BotRosterViewRequest (goat2-client-core bot_session/roster_view.rs), the answer a BotRosterView. */
    fun projectRosterView(requestJson: String, nowMs: Long): FfiBotSessionEnvelope
    fun changeRosterPin(requestJson: String, key: String, pinned: Boolean, nowMs: Long): FfiBotSessionEnvelope
    /** The boards two or more bots share. [requestJson] is a BotRoomsRequest with those boards. */
    fun listBotRooms(requestJson: String, nowMs: Long): FfiBotSessionEnvelope
    fun projectBotSession(environmentId: String, botId: String): FfiBotSessionEnvelope
    fun projectRoutines(environmentId: String, botId: String? = null): FfiBotSessionEnvelope
    fun projectApprovals(environmentId: String, threadId: String): FfiBotSessionEnvelope
    fun buildClientFrameJson(requestJson: String): FfiBotSessionEnvelope

    companion object {
        const val SCHEMA_VERSION: Int = 1
        const val ALL_ENVIRONMENTS_SCOPE: String = "__all__"

        @Volatile
        var factory: () -> RustWave2BotSessionAdapter = {
            Wave2DirectRichAndMediaUniFfi.createBotSessionStore()
        }
        fun create(): RustWave2BotSessionAdapter = factory()

        /**
         * Fast allocation-free filter that skips non-bot coding thread `card_changed` / `cards_changed`
         * frames before crossing JNI or allocating a [JSONObject], forwarding only bot lifecycle
         * frames (`bot_*`, `phone_hello`, `cards_reset`, `cards_caught_up`) and bot-related cards.
         */
        internal fun shouldForwardFrameToBotSession(rawFrameJson: String): Boolean {
            val topType = si.goat.mobile.core.ffi.UniFFIPenSocketProxy.extractTopLevelFrameType(rawFrameJson)
                ?: return true
            return when (topType) {
                "bot_roster",
                "bot_changed",
                "bot_removed",
                "bots_changed",
                "bots_reset",
                "bot_profiles",
                "list_bots_result",
                "phone_hello",
                "cards_reset",
                "cards_caught_up",
                "card_removed",
                "thread_reset",
                "thread_event",
                "thread_event_batch",
                "request.opened",
                "request_opened",
                "request.resolved",
                "request_resolved",
                "error",
                -> true
                "card_changed",
                "cards_changed",
                -> rawFrameJson.contains("\"botSession\"") ||
                    rawFrameJson.contains("\"botId\"") ||
                    rawFrameJson.contains("\"bot_id\"") ||
                    rawFrameJson.contains("\"botWorkKind\"") ||
                    rawFrameJson.contains("goat-bot-session:") ||
                    rawFrameJson.contains("channel-bot:") ||
                    rawFrameJson.contains("channel-member-bot:")
                else -> false
            }
        }

        internal fun skippedFrameEnvelope(rawFrameJson: String): FfiBotSessionEnvelope {
            val topType = si.goat.mobile.core.ffi.UniFFIPenSocketProxy.extractTopLevelFrameType(rawFrameJson)
                .orEmpty()
            return FfiBotSessionEnvelope(
                SCHEMA_VERSION,
                JSONObject()
                    .put("schemaVersion", SCHEMA_VERSION)
                    .put("type", topType)
                    .put("skipped", true)
                    .toString(),
            )
        }

        internal fun decodeRoutinesEnvelope(envelope: FfiBotSessionEnvelope): List<GoatBotRoutine> {
            val arr = runCatching { JSONObject(envelope.payloadJson).optJSONArray("routines") }.getOrNull() ?: return emptyList()
            return buildList(arr.length()) {
                for (i in 0 until arr.length()) {
                    val r = arr.optJSONObject(i) ?: continue
                    val id = r.string("scheduledTaskId") ?: r.string("id") ?: continue
                    val lastRun = r.optJSONObject("lastRun")
                    val status = (r.string("lastRunStatus") ?: lastRun?.string("status"))?.lowercase(Locale.ROOT)
                    val lastLabel = lastRun?.string("statusLabel") ?: when (status) {
                        "succeeded" -> "Completed"; "failed" -> "Failed"; "running" -> "Running"
                        "never", null, "" -> r.string("lastRunLabel")
                        else -> status.replaceFirstChar { it.uppercaseChar() }
                    }
                    val nextMs = parseIsoTimestamp(r.string("nextRunAt")) ?: r.optLong("nextRunAtMillis", -1L).takeIf { it > 0L }
                    val lastMs = parseIsoTimestamp(r.string("lastRunAt")) ?: parseIsoTimestamp(lastRun?.string("completedAt"))
                        ?: parseIsoTimestamp(lastRun?.string("requestedAt")) ?: r.optLong("lastRunAtMillis", -1L).takeIf { it > 0L }
                    val lastFailed = status == "failed" || lastRun?.optBoolean("dispatchFailed", false) == true || r.optBoolean("lastFailed", false)
                    val statusUnconfirmed = status in UNCONFIRMED_RUN_STATUSES
                    val replyText = lastRun?.string("replyText")
                    val replyAsError = replyText?.takeIf { text ->
                        lastFailed || statusUnconfirmed || GoatBotRoutineFormat.isUnconfirmedMessage(text.lowercase(Locale.ROOT))
                    }
                    val lastError = r.string("lastRunError") ?: lastRun?.string("error") ?: r.string("lastError") ?: replyAsError
                    val unconfirmed = statusUnconfirmed ||
                        GoatBotRoutineFormat.isUnconfirmedMessage(lastError?.lowercase(Locale.ROOT).orEmpty())
                    val effectiveLabel = if (unconfirmed) "Unconfirmed" else lastLabel
                    val recentRuns = decodeRecentRuns(r.optJSONArray("recentRuns"))
                    add(
                        GoatBotRoutine(
                            id = id, title = r.optString("title"), prompt = r.optString("prompt"),
                            enabled = r.optBoolean("enabled", true), schedule = decodeRoutineSchedule(r.optJSONObject("schedule")),
                            nextRunAtMillis = nextMs, lastRunAtMillis = lastMs, lastRunLabel = effectiveLabel,
                            lastFailed = lastFailed && !unconfirmed, lastError = lastError,
                            workTrigger = r.optBoolean("isWorkTrigger", false) || r.string("routineMode") == "work_trigger",
                            recentRuns = recentRuns,
                            recentRunsIncomplete = r.optBoolean("recentRunsIncomplete", false),
                        ),
                    )
                }
            }
        }

        private val UNCONFIRMED_RUN_STATUSES = setOf("unconfirmed", "interrupted", "rolled_back", "unknown")

        private fun decodeRecentRuns(arr: JSONArray?): List<GoatBotRoutineRecentRun> {
            if (arr == null || arr.length() == 0) return emptyList()
            return buildList(arr.length()) {
                for (i in 0 until arr.length()) {
                    val run = arr.optJSONObject(i) ?: continue
                    val firingId = run.string("firingId") ?: run.string("id") ?: "run-$i"
                    val status = run.string("status") ?: "unknown"
                    val lowerStatus = status.lowercase(Locale.ROOT)
                    val dispatchFailed = run.optBoolean("dispatchFailed", false)
                    val runReply = run.string("replyText")
                    val runError = run.string("error") ?: runReply?.takeIf { text ->
                        dispatchFailed ||
                            lowerStatus == "failed" ||
                            lowerStatus == "error" ||
                            lowerStatus in UNCONFIRMED_RUN_STATUSES ||
                            GoatBotRoutineFormat.isUnconfirmedMessage(text.lowercase(Locale.ROOT))
                    }
                    add(
                        GoatBotRoutineRecentRun(
                            firingId = firingId,
                            status = status,
                            quiet = run.optBoolean("quiet", false),
                            dispatchFailed = dispatchFailed,
                            requestedAtMillis = parseIsoTimestamp(run.string("requestedAt"))
                                ?: run.optLong("requestedAtMillis", -1L).takeIf { it > 0L },
                            completedAtMillis = parseIsoTimestamp(run.string("completedAt"))
                                ?: run.optLong("completedAtMillis", -1L).takeIf { it > 0L },
                            origin = run.string("origin"),
                            error = runError,
                        ),
                    )
                }
            }
        }

        private fun parseIsoTimestamp(iso: String?): Long? =
            iso?.trim()?.takeIf { it.isNotEmpty() }?.let { runCatching { Instant.parse(it).toEpochMilli() }.getOrNull() }

        internal fun decodeRoutineSchedule(obj: JSONObject?): GoatBotRoutineSchedule = when (obj?.string("type")?.lowercase(Locale.ROOT)) {
            "webhook", "app_event" -> GoatBotRoutineSchedule.Webhook
            "interval" -> GoatBotRoutineSchedule.Interval(obj.optLong("everyMs", 3_600_000L).coerceAtLeast(60_000L))
            "fixed_time" -> {
                val parts = obj.optString("timeOfDay", "09:00").split(':')
                val arr = obj.optJSONArray("weekdays")
                val days = buildSet {
                    if (arr != null) for (i in 0 until arr.length()) when (arr.optInt(i, -1)) {
                        0, 7 -> add(DayOfWeek.SUNDAY); 1 -> add(DayOfWeek.MONDAY); 2 -> add(DayOfWeek.TUESDAY)
                        3 -> add(DayOfWeek.WEDNESDAY); 4 -> add(DayOfWeek.THURSDAY); 5 -> add(DayOfWeek.FRIDAY)
                        6 -> add(DayOfWeek.SATURDAY)
                    }
                }
                GoatBotRoutineSchedule.Calendar(days, parts.getOrNull(0)?.toIntOrNull()?.coerceIn(0, 23) ?: 9, parts.getOrNull(1)?.toIntOrNull()?.coerceIn(0, 59) ?: 0)
            }
            else -> GoatBotRoutineSchedule.Calendar(emptySet(), 9, 0)
        }

        internal fun projectOpenTabs(profile: LiveBotProfile?): List<GoatBotChatTab> {
            val seen = HashSet<String>()
            val tabIds = HashSet<String>()
            val out = ArrayList<GoatBotChatTab>()
            profile?.session?.takeIf { it.isNotBlank() }?.let(LiveGoatBotFullSupport::stripRawThreadId)?.let { s ->
                seen.add(s)
                tabIds.add(s)
                out.add(GoatBotChatTab(s, "Chat 1", s, null))
            }
            profile?.chatTabs.orEmpty().forEachIndexed { idx, tab ->
                val tid = LiveGoatBotFullSupport.stripRawThreadId(tab.threadId)
                if (tab.closedAt.isNullOrBlank() && tid.isNotBlank() && seen.add(tid)) {
                    // A tab whose id another one has keeps its place under an id of its own.
                    val tabId = sequenceOf(tab.tabId, tid, "$tid#$idx").first { it.isNotBlank() && tabIds.add(it) }
                    out.add(GoatBotChatTab(tabId, tab.title.ifBlank { "Chat ${idx + 2}" }, tid, null))
                }
            }
            return out
        }
    }
}
