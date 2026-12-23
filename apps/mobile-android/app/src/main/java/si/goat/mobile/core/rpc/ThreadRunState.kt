package si.goat.mobile.core.rpc

import org.json.JSONObject
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.ThreadRunBoundary

/**
 * Whether a thread works right now. The lines of its log decide. What the computer says about the thread as a whole, in a fold or on
 * its card, fills in what the phone has not received: the start of a long turn, or an end while it was away.
 */
internal object ThreadRunState {
    /** [runId] is null when the computer says that nothing runs. */
    class Report(val runId: String?, val startedAtMs: Long?)

    private val ENDED_STATUS = setOf("idle", "queued", "failed")

    fun ofFold(fold: JSONObject): Report = report(fold)

    /**
     * Null when the card leaves it open. Every current computer names the active run on its own card. One behind a hub may be older and
     * never name it, so there only the status can say that nothing runs (goat2-contracts card.rs, activeRunId).
     */
    fun ofCard(card: JSONObject, isRelayed: Boolean): Report? {
        val named = report(card)
        if (named.runId != null || !isRelayed) return named
        return named.takeIf { card.optNonNullString("status").trim().lowercase() in ENDED_STATUS }
    }

    private fun report(from: JSONObject) = Report(
        runId = from.optNonNullString("activeRunId").trim().ifEmpty { null },
        startedAtMs = LiveGoatCoreClientProjections.parseRfc3339Ms(from.optNonNullString("activeRunStartedAt")),
    )

    fun apply(report: Report, current: ThreadDetailSnapshot, nowMs: Long): ThreadDetailSnapshot {
        val runId = report.runId ?: return ended(current) { run -> lastSignOf(run, current) ?: nowMs }
        val known = current.runBoundaries.lastOrNull { it.runId == runId }
        // The log has its end already, so the report is the older one.
        if (known?.finishedAtEpochMs != null && !known.isEndGuessed) return current
        val open = ThreadRunBoundary(runId, known?.startedAtEpochMs ?: report.startedAtMs)
        if (known == open && current.isStreaming && current.runBoundaries.last() === known) return current
        val others = current.runBoundaries.filter { it.runId != runId }.map { it.endedAt(open.startedAtEpochMs ?: nowMs) }
        return current.copy(isStreaming = true, runBoundaries = others + open)
    }

    /** Nothing runs any more. The log has not said when that happened, so [endOf] guesses it. */
    fun ended(current: ThreadDetailSnapshot, endOf: (ThreadRunBoundary) -> Long): ThreadDetailSnapshot {
        val rows = current.items.withoutLiveText()
        val isSettled = !current.isStreaming && rows.size == current.items.size && current.runBoundaries.openRun() == null &&
            rows.none { it.isStreaming || it.id.startsWith("stream-") }
        if (isSettled) return current
        return current.copy(
            isStreaming = false,
            runBoundaries = current.runBoundaries.map { if (it.finishedAtEpochMs == null) it.endedAt(endOf(it)) else it },
            items = rows.filterNot { it.id.startsWith("stream-") }.map { if (it.isStreaming) it.copy(isStreaming = false) else it },
        )
    }

    private fun ThreadRunBoundary.endedAt(ms: Long) = if (finishedAtEpochMs != null) this else copy(finishedAtEpochMs = ms, isEndGuessed = true)

    private fun lastSignOf(run: ThreadRunBoundary, current: ThreadDetailSnapshot): Long? =
        (current.items.filter { it.runId == run.runId }.mapNotNull { it.createdAtEpochMs } + listOfNotNull(run.startedAtEpochMs)).maxOrNull()
}
