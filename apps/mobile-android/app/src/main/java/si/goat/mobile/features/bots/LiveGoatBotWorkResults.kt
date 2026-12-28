package si.goat.mobile.features.bots

import si.goat.mobile.core.rpc.LoggedChildReport
import si.goat.mobile.crash.CrashRedactor
import si.goat.mobile.features.bots.chat.GoatBotWorkResult
import si.goat.mobile.features.bots.chat.GoatBotWorkResultState
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.ThreadNotifiedWork
import si.goat.mobile.features.threads.detail.ThreadRemoteReportsParser

/**
 * Recognizes the lines the computer writes when a bot does not report a result itself (`format_child_fallback` in
 * crates/goat2-host-bot/src/bot/guards/promise_and_reports.rs, and crates/goat2-host-scheduler/src/runner/watch.rs). A newer computer names
 * the work. For an older one the line has to repeat a worker's report from the same log: words alone never make a result, because hiding an
 * answer of the bot would be worse than showing a raw line.
 */
internal class LiveGoatBotWorkResults(private val reports: List<LoggedChildReport>, private val titleOf: (String) -> String?) {
    private val used = HashSet<Long>()

    /** Null for everything that is a message of the bot. Items are asked for from the oldest to the newest. */
    fun of(item: ThreadFeedItem, atMillis: Long): GoatBotWorkResult? {
        if (item.kind != ThreadMessageKind.ASSISTANT || item.isNotificationAck) return null
        item.work?.let { return named(item, it, atMillis) }
        if (item.source != "fallback") return null
        return scheduled(item, atMillis) ?: reported(item, atMillis)
    }

    private fun named(item: ThreadFeedItem, work: ThreadNotifiedWork, atMillis: Long): GoatBotWorkResult {
        val isSchedule = work.kind.equals("schedule", ignoreCase = true)
        val schedule = if (isSchedule) scheduled(item, atMillis) else null
        val head = listOf(work.title, cut(work.title, TITLE_LENGTH)).firstOrNull { it.isNotBlank() && item.body.startsWith(it) }
        // Between the title and the report the computer says the state in the language of the chat.
        val rest = head?.let { item.body.substring(it.length) }
        val colon = rest?.indexOf(": ") ?: -1
        val report = if (isSchedule) null else reports.lastOrNull { it.childThreadId == work.threadId && (work.runId == null || it.childRunId == null || it.childRunId == work.runId) && it.summary.isNotBlank() }
        val body = when {
            schedule != null -> schedule.body
            // The line no longer quotes the report: the log of the bot has it.
            report != null -> CrashRedactor.redactText(withoutEmptyAsk(report.summary))
            rest == null -> item.body
            colon in 0..STATE_LENGTH -> rest.substring(colon + 2)
            rest.length <= STATE_LENGTH -> ""
            else -> item.body
        }
        return result(item, work.title.ifBlank { schedule?.title ?: item.body.lineSequence().first() }, body, stateOf(work.state), atMillis, work.threadId, isSchedule)
    }

    private fun scheduled(item: ThreadFeedItem, atMillis: Long): GoatBotWorkResult? {
        val (title, reason) = SCHEDULE.matchEntire(item.body)?.destructured ?: return null
        val state = if (item.body.endsWith("' completed.") && reason.isEmpty()) GoatBotWorkResultState.DONE else GoatBotWorkResultState.FAILED
        return result(item, title, reason, state, atMillis, item.work?.threadId, isSchedule = true)
    }

    private fun reported(item: ThreadFeedItem, atMillis: Long): GoatBotWorkResult? {
        val seq = item.seq ?: return null
        val matches = reports.filter { it.seq < seq && it.seq !in used && isRecent(it, item) }.mapNotNull { report -> split(item.body, report)?.let { report to it } }
        val (report, parts) = matches.firstOrNull() ?: return null
        // Two workers can report the same words. Then only a title this phone knows says which of them it was.
        val named = matches.filter { (candidate, own) -> titleOf(candidate.childThreadId)?.let { cut(it, TITLE_LENGTH) == own.first } == true }
        val sure = named.singleOrNull()?.first ?: report.takeIf { matches.size == 1 }
        sure?.let { used += it.seq }
        return result(
            item, parts.first, parts.second, stateOf(report.status), atMillis, sure?.childThreadId, isSchedule = false,
            // The line is cut at 240 characters. What the worker asks stands at the end of its report.
            asks = matches.any { (candidate, _) -> asksPerson(candidate.summary) },
        )
    }

    private fun isRecent(report: LoggedChildReport, item: ThreadFeedItem): Boolean {
        val from = report.atMs ?: return true
        val to = item.createdAtEpochMs ?: return true
        return to - from in -CLOCK_SLACK_MS..REPORT_WINDOW_MS
    }

    /** Title and report, when [text] is the line the computer writes for [report]. */
    private fun split(text: String, report: LoggedChildReport): Pair<String, String>? {
        val state = when (stateOf(report.status)) {
            GoatBotWorkResultState.DONE -> "finished"
            GoatBotWorkResultState.FAILED -> "failed"
            GoatBotWorkResultState.STOPPED -> "stopped"
            GoatBotWorkResultState.ENDED -> "ended"
        }
        // The computer leaves out a closing line that asks for nothing.
        val asSent = listOf(report.summary, report.summary.trimEnd().substringBeforeLast('\n', "").trimEnd().takeIf { ASKS.containsMatchIn(report.summary.trimEnd().substringAfterLast('\n')) })
        for (summary in asSent.filterNotNull()) {
            val tail = cut(summary, REPORT_LENGTH).trimEnd()
            val end = if (tail.isEmpty()) " ${state}." else " ${state}: ${tail}"
            if (!text.endsWith(end)) continue
            val title = text.removeSuffix(end).trim()
            if (title.isNotEmpty() && title.codePointCount(0, title.length) <= TITLE_LENGTH) return title to tail.trim()
        }
        return null
    }

    private fun result(
        item: ThreadFeedItem, title: String, body: String, state: GoatBotWorkResultState, atMillis: Long, threadId: String?, isSchedule: Boolean, asks: Boolean = false,
    ) = GoatBotWorkResult(
        id = item.id, title = title.trim(), body = ThreadRemoteReportsParser.visibleAssistantReply(body, streaming = false).trim(), state = state,
        atMillis = atMillis, isSchedule = isSchedule, threadId = threadId?.takeIf(String::isNotBlank), needsAnswer = asks || asksPerson(body),
    )

    companion object {
        private const val TITLE_LENGTH = 80
        private const val REPORT_LENGTH = 240
        private const val STATE_LENGTH = 24
        private const val CLOCK_SLACK_MS = 60_000L

        /** The computer waits two minutes for the bot, and a little longer while it still writes. */
        private const val REPORT_WINDOW_MS = 30 * 60_000L

        private val SCHEDULE = Regex("Scheduled task '(.+?)' (?:completed\\.|failed: ([\\s\\S]*))")

        /** The line a worker ends with when it needs the person (crates/goat2-host-ports/src/bot/empty_prompt.rs). */
        private val ASKS = Regex("(?im)^[\\s>*\\-]*[*_`]*(?:needs[ _]input|입력 필요)[*_`]*\\s*[:：][*_`]*\\s*(.*)$")
        private val NOTHING = setOf("", "none", "no", "nothing", "n/a", "na", "-", "없음", "없습니다", "없어요")

        /** The report without a closing line that asks for nothing. */
        private fun withoutEmptyAsk(report: String): String {
            val said = report.trimEnd()
            val last = said.substringAfterLast('\n')
            return if (ASKS.containsMatchIn(last) && !asksPerson(last)) said.substringBeforeLast('\n', "").trimEnd() else said
        }

        fun asksPerson(report: String): Boolean =
            ASKS.findAll(report).any { it.groupValues[1].trim().trim('*', '_', '(', ')', '.', '\u0060', ' ').lowercase() !in NOTHING }

        /** The states of `ChildResultStatus` and of a schedule's run. */
        fun stateOf(wire: String): GoatBotWorkResultState = when (wire.trim().lowercase()) {
            "completed", "finished", "done", "succeeded" -> GoatBotWorkResultState.DONE
            "failed", "error" -> GoatBotWorkResultState.FAILED
            "interrupted", "interrupted_by_restart", "stopped", "cancelled" -> GoatBotWorkResultState.STOPPED
            else -> GoatBotWorkResultState.ENDED
        }

        /** Cut as the computer does it: by whole characters, with the last one replaced. */
        private fun cut(text: String, length: Int): String =
            if (text.codePointCount(0, text.length) <= length) text else text.substring(0, text.offsetByCodePoints(0, length - 1)) + "…"
    }
}
