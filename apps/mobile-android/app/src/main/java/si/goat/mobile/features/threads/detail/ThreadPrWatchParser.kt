package si.goat.mobile.features.threads.detail

/**
 * Pure Kotlin port of `packages/goat2-client/src/prWatchWake.ts` and
 * `apps/mobile/src/lib/threadBoardEntry.ts` (`isBoardWakeText`, `boardWakeBoardId`)
 * so PR watch updates and board wakes render as quiet compact/collapsible event cards
 * with boilerplate agent instructions stripped and PR links / human text / code fences preserved.
 */
enum class PrWatchStatus(val wireName: String) {
    MERGED("merged"),
    CLOSED("closed"),
    STOPPED("stopped"),
    CHECKS_FAILED("checks_failed"),
    CONFLICT("conflict"),
    QUEUE_REMOVED("queue_removed"),
    REBASE("rebase"),
    APPROVAL("approval"),
    COMMENT("comment"),
    CHECKS_PASSED("checks_passed"),
    NO_CHECKS("no_checks"),
    OTHER("other"),
}

enum class PrWatchEventKind(val status: PrWatchStatus) {
    CHECKS_FAILED(PrWatchStatus.CHECKS_FAILED),
    CONFLICT(PrWatchStatus.CONFLICT),
    QUEUE_REMOVED(PrWatchStatus.QUEUE_REMOVED),
    REBASE(PrWatchStatus.REBASE),
    APPROVAL(PrWatchStatus.APPROVAL),
    COMMENT(PrWatchStatus.COMMENT),
    CHECKS_PASSED(PrWatchStatus.CHECKS_PASSED),
    NO_CHECKS(PrWatchStatus.NO_CHECKS),
    OTHER(PrWatchStatus.OTHER),
}

data class PrWatchDetail(
    val text: String,
    val url: String? = null,
)

data class PrWatchEvent(
    val kind: PrWatchEventKind,
    val count: Int? = null,
    val required: Boolean = false,
    val commit: String? = null,
    val base: String? = null,
    val text: String? = null,
    val details: List<PrWatchDetail> = emptyList(),
    val earlier: Boolean = false,
)

data class PrWatchItem(
    val number: Int,
    val url: String,
    val status: PrWatchStatus,
    val events: List<PrWatchEvent>,
    val stoppedWatching: Boolean,
)

data class PrWatchWake(
    val items: List<PrWatchItem>,
)

data class PrWatchStatusGroup(
    val status: PrWatchStatus,
    val numbers: List<Int>,
)

sealed interface PrWatchSummary {
    data class Single(val item: PrWatchItem) : PrWatchSummary
    data class Batch(val total: Int, val groups: List<PrWatchStatusGroup>) : PrWatchSummary
}

object ThreadPrWatchParser {
    private val BATCH_HEADER = Regex("""^Updates on (\d+) pull requests GOAT is watching for you, oldest first:$""")
    private val UPDATE_HEADER = Regex("""^Update on pull request #(\d+) \((\S+)\), which GOAT is watching for you:$""")
    private val TERMINAL_HEADER = Regex("""^Pull request #(\d+) \((\S+)\) was (merged|closed), so GOAT stopped watching it\.$""")
    private val READ_FAILED = Regex(
        """^GOAT stopped watching pull request #(\d+) \((\S+)\) because it failed to read it from the host \d+ times in a row\. Check it yourself, and call goat_pull_request_watch only if it is still open\.$""",
    )
    private const val PROGRESS_NOTE =
        "Look into each item and act on it as your task requires. This PR stays linked and watched, so do not link, watch, or list it again. End your turn when you are done, and GOAT wakes you on the next change. When you hand the work back to the user, call goat_pull_request_unwatch first so the thread returns to their inbox."
    private const val BATCH_NOTE =
        "Look into each item and act on it as your task requires. These PRs stay linked and watched, so do not link, watch, or list them again. End your turn when you are done, and GOAT wakes you on the next change. When you hand the work back to the user, call goat_pull_request_unwatch for each watched PR first so the thread returns to their inbox."
    private const val EXHAUSTED =
        "GOAT stopped watching after 10 comment-only updates in a row. Call goat_pull_request_watch to watch it again."
    private const val EARLIER = "Earlier watch events retained as context:"
    private const val OMITTED = "Earlier retained watch events were omitted after reaching the limit."

    private val CHECKS_FAILED_RE = Regex("""^Checks failed(?: on ([0-9A-Za-z]+))?:$""")
    private val CHECKS_PASSED_RE = Regex("""^All (\d+) (required )?checks? passed(?: on ([0-9A-Za-z]+))?\.$""")
    private val COMMENT_RE = Regex("""^(\d+) new comments?:$""")
    private val CONFLICT_RE = Regex("""^The branch now conflicts with (.+)\.$""")
    private val REBASE_RE = Regex("""^The branch requires a rebase onto (.+)\.$""")
    private val APPROVAL_RE = Regex("""^(\d+) workflow runs? (?:is|are) awaiting approval\.$""")
    private val NO_CHECKS_RE = Regex("""^No checks have reported(?: on ([0-9A-Za-z]+))? after (\d+) minutes?\.""")
    private val QUEUE_REMOVED_RE = Regex("""^It was removed from the merge queue without merging(?:: ([\s\S]*))?\.$""")
    private val TRAILING_URL_RE = Regex("""^([\s\S]*?)\s+(https?://\S+)$""")
    private val COMMENT_START_RE = Regex("""^ {2}- [^\s:]+: """)

    private val PRIORITY = listOf(
        PrWatchEventKind.CHECKS_FAILED,
        PrWatchEventKind.CONFLICT,
        PrWatchEventKind.QUEUE_REMOVED,
        PrWatchEventKind.REBASE,
        PrWatchEventKind.APPROVAL,
        PrWatchEventKind.COMMENT,
        PrWatchEventKind.CHECKS_PASSED,
        PrWatchEventKind.NO_CHECKS,
        PrWatchEventKind.OTHER,
    )

    private class EventDraft(
        val kind: PrWatchEventKind,
        val count: Int? = null,
        val required: Boolean = false,
        val commit: String? = null,
        val base: String? = null,
        val textParts: MutableList<String>? = null,
        val details: MutableList<MutableList<String>> = mutableListOf(),
        val earlier: Boolean,
    )

    private class ItemDraft(
        val number: Int,
        val url: String,
        val terminal: PrWatchStatus?,
        val events: MutableList<EventDraft> = mutableListOf(),
        var stopped: Boolean,
        var earlier: Boolean = false,
    )

    fun parse(rawText: String): PrWatchWake? {
        if (!ThreadMessageParseCache.hasPrWatchPrefix(rawText)) return null
        return ThreadMessageParseCache.getOrParsePrWatch(rawText, ::parseUncached)
    }

    private fun parseUncached(rawText: String): PrWatchWake? {
        val normalized = rawText.replace("\r\n", "\n").replace('\r', '\n').trim()
        if (normalized.isEmpty()) return null
        val body = stripSuffix(stripSuffix(normalized, BATCH_NOTE).trimEnd(), PROGRESS_NOTE).trimEnd()
        val lines = body.split('\n')
        val first = lines.firstOrNull().orEmpty()
        val start = when {
            BATCH_HEADER.matches(first) -> 1
            UPDATE_HEADER.matches(first) || TERMINAL_HEADER.matches(first) || READ_FAILED.matches(first) -> 0
            else -> return null
        }

        val items = mutableListOf<ItemDraft>()
        for (line in lines.drop(start)) {
            val updateMatch = UPDATE_HEADER.matchEntire(line)
            if (updateMatch != null) {
                val number = updateMatch.groupValues[1].toIntOrNull() ?: return null
                items.add(ItemDraft(number = number, url = updateMatch.groupValues[2], terminal = null, stopped = false))
                continue
            }
            val terminalMatch = TERMINAL_HEADER.matchEntire(line)
            if (terminalMatch != null) {
                val number = terminalMatch.groupValues[1].toIntOrNull() ?: return null
                val term = if (terminalMatch.groupValues[3] == "merged") PrWatchStatus.MERGED else PrWatchStatus.CLOSED
                items.add(ItemDraft(number = number, url = terminalMatch.groupValues[2], terminal = term, stopped = true))
                continue
            }
            val readFailedMatch = READ_FAILED.matchEntire(line)
            if (readFailedMatch != null) {
                val number = readFailedMatch.groupValues[1].toIntOrNull() ?: return null
                val current = items.lastOrNull()
                if (current != null && current.number == number) {
                    current.stopped = true
                } else {
                    items.add(ItemDraft(number = number, url = readFailedMatch.groupValues[2], terminal = null, stopped = true))
                }
                continue
            }

            val item = items.lastOrNull()
            if (item == null) {
                if (line.isBlank()) continue
                return null
            }

            val last = item.events.lastOrNull()
            val lastDetailIndex = last?.details?.lastIndex ?: -1
            val inComment = last != null && last.kind == PrWatchEventKind.COMMENT && lastDetailIndex >= 0

            when {
                line == EXHAUSTED -> item.stopped = true
                inComment && line.startsWith("  - ") -> {
                    val expectedCount = last!!.count ?: Int.MAX_VALUE
                    if (COMMENT_START_RE.containsMatchIn(line) && last.details.size < expectedCount) {
                        last.details.add(mutableListOf(line.substring(4)))
                    } else {
                        last.details[lastDetailIndex].add("\n$line")
                    }
                }
                inComment && line.startsWith("- ") && !isHostEvent(line.substring(2).trim()) -> {
                    last!!.details[lastDetailIndex].add("\n$line")
                }
                line.startsWith("  - ") -> {
                    if (last == null) return null
                    last.details.add(mutableListOf(line.substring(4)))
                }
                line.startsWith("- ") -> {
                    val eventLine = line.substring(2).trim()
                    if (eventLine == EARLIER) {
                        item.earlier = true
                    } else {
                        item.events.add(classifyEvent(eventLine, item.earlier))
                    }
                }
                last != null && lastDetailIndex >= 0 -> {
                    last.details[lastDetailIndex].add("\n$line")
                }
                last != null && last.textParts != null -> {
                    last.textParts.add("\n$line")
                }
                line.isBlank() -> Unit
                else -> return null
            }
        }

        if (items.isEmpty()) return null
        if (items.any { it.terminal == null && it.events.isEmpty() && !it.stopped }) return null

        val built = items.map { draft ->
            val events = draft.events.map(::finishEvent)
            val status = if (draft.terminal != null) {
                draft.terminal
            } else {
                val freshKind = PRIORITY.firstOrNull { kind -> events.any { !it.earlier && it.kind == kind } }
                when {
                    freshKind != null -> freshKind.status
                    draft.stopped -> PrWatchStatus.STOPPED
                    else -> events.firstOrNull()?.kind?.status ?: PrWatchStatus.OTHER
                }
            }
            PrWatchItem(
                number = draft.number,
                url = draft.url,
                status = status,
                events = events,
                stoppedWatching = draft.stopped,
            )
        }
        return PrWatchWake(items = built)
    }

    fun summarize(wake: PrWatchWake): PrWatchSummary {
        if (wake.items.size == 1) return PrWatchSummary.Single(wake.items.first())
        val groups = mutableListOf<Pair<PrWatchStatus, MutableList<Int>>>()
        for (item in wake.items) {
            val existing = groups.firstOrNull { it.first == item.status }
            if (existing != null) {
                existing.second.add(item.number)
            } else {
                groups.add(item.status to mutableListOf(item.number))
            }
        }
        return PrWatchSummary.Batch(
            total = wake.items.size,
            groups = groups.map { (status, nums) -> PrWatchStatusGroup(status, nums.toList()) },
        )
    }

    fun freshEvents(item: PrWatchItem): List<PrWatchEvent> =
        item.events.filterNot { it.earlier }.sortedBy { PRIORITY.indexOf(it.kind) }

    private fun classifyEvent(line: String, earlier: Boolean): EventDraft {
        CHECKS_FAILED_RE.matchEntire(line)?.let { m ->
            return EventDraft(
                kind = PrWatchEventKind.CHECKS_FAILED,
                commit = m.groupValues[1].ifEmpty { null },
                earlier = earlier,
            )
        }
        CHECKS_PASSED_RE.matchEntire(line)?.let { m ->
            return EventDraft(
                kind = PrWatchEventKind.CHECKS_PASSED,
                count = m.groupValues[1].toIntOrNull(),
                required = m.groupValues[2].isNotEmpty(),
                commit = m.groupValues[3].ifEmpty { null },
                earlier = earlier,
            )
        }
        COMMENT_RE.matchEntire(line)?.let { m ->
            return EventDraft(
                kind = PrWatchEventKind.COMMENT,
                count = m.groupValues[1].toIntOrNull(),
                earlier = earlier,
            )
        }
        CONFLICT_RE.matchEntire(line)?.let { m ->
            return EventDraft(kind = PrWatchEventKind.CONFLICT, base = m.groupValues[1], earlier = earlier)
        }
        REBASE_RE.matchEntire(line)?.let { m ->
            return EventDraft(kind = PrWatchEventKind.REBASE, base = m.groupValues[1], earlier = earlier)
        }
        if (line.startsWith("It was removed from the merge queue without merging")) {
            return EventDraft(kind = PrWatchEventKind.QUEUE_REMOVED, textParts = mutableListOf(line), earlier = earlier)
        }
        APPROVAL_RE.matchEntire(line)?.let { m ->
            return EventDraft(kind = PrWatchEventKind.APPROVAL, count = m.groupValues[1].toIntOrNull(), earlier = earlier)
        }
        NO_CHECKS_RE.find(line)?.let { m ->
            return EventDraft(
                kind = PrWatchEventKind.NO_CHECKS,
                count = m.groupValues[2].toIntOrNull(),
                commit = m.groupValues[1].ifEmpty { null },
                earlier = earlier,
            )
        }
        return EventDraft(kind = PrWatchEventKind.OTHER, textParts = mutableListOf(line), earlier = earlier)
    }

    private fun isHostEvent(line: String): Boolean =
        line == EARLIER || line == OMITTED || classifyEvent(line, earlier = false).kind != PrWatchEventKind.OTHER

    private fun parseDetail(raw: String): PrWatchDetail {
        val trimmed = normalizeCommentIndent(raw).trim()
        val trailing = TRAILING_URL_RE.matchEntire(trimmed)
        return if (trailing != null) {
            PrWatchDetail(text = trailing.groupValues[1].trim(), url = trailing.groupValues[2])
        } else {
            PrWatchDetail(text = trimmed)
        }
    }

    /** Dedents continuation lines inside PR comment details so fenced code blocks render cleanly. */
    private fun normalizeCommentIndent(raw: String): String {
        val lines = raw.split('\n')
        if (lines.size <= 1) return raw
        val rest = lines.drop(1)
        val minIndent = rest
            .filter { it.isNotBlank() }
            .minOfOrNull { line -> line.takeWhile { it == ' ' }.length }
            ?: 0
        if (minIndent <= 0) return raw
        return buildString {
            append(lines.first())
            for (line in rest) {
                append('\n')
                append(if (line.length >= minIndent && line.take(minIndent).all { it == ' ' }) line.drop(minIndent) else line)
            }
        }
    }

    private fun finishEvent(draft: EventDraft): PrWatchEvent {
        var details = draft.details.map { parts -> parseDetail(parts.joinToString("")) }
        var text = draft.textParts?.joinToString("")
        if (draft.kind == PrWatchEventKind.QUEUE_REMOVED && text != null) {
            val reason = QUEUE_REMOVED_RE.matchEntire(text.trim())?.groupValues?.getOrNull(1)?.trim().orEmpty()
            details = if (reason.isNotEmpty()) listOf(PrWatchDetail(text = reason)) else emptyList()
            text = null
        }
        return PrWatchEvent(
            kind = draft.kind,
            count = if (draft.kind == PrWatchEventKind.CHECKS_FAILED) details.size else draft.count,
            required = draft.required,
            commit = draft.commit,
            base = draft.base,
            text = text,
            details = details,
            earlier = draft.earlier,
        )
    }

    private fun stripSuffix(text: String, suffix: String): String =
        if (text.endsWith(suffix)) text.dropLast(suffix.length) else text
}

/** Parsed `[board wake] ...` host notification (RN `BoardWakeEventRow.tsx` + `threadBoardEntry.ts`). */
data class ThreadBoardWake(
    val boardId: String?,
    val summary: String,
    val body: String,
)

object ThreadBoardWakeParser {
    private const val PREFIX = "[board wake] "
    private val BOARD_ID_RE = Regex(
        """^\[board wake\]\s*(?:Board (\S+) has event |Your board\.wait on board (\S+) (?:has |timed out ))""",
        RegexOption.IGNORE_CASE,
    )
    private val HEADER_LINE_RE = Regex(
        """^\[board wake\]\s*(?:Board \S+ has event (?:#\d+(?: from [^:\n]+)?:?|\S+ for you\.?(?:\s*Read it with board\.read\.?)?)|Your board\.wait on board \S+ (?:has|timed out)[^\n]*)\s*""",
        RegexOption.IGNORE_CASE,
    )
    private val FENCE_OPEN_RE = Regex("""^[ \t]{0,3}(`{3,}|~{3,})""")
    private val AGENT_BOILERPLATE_RE = Regex(
        """^(?:Call |Use )?(?:goat_)?board[._](?:read|post|ack|wait)\b.*|^Read it with board\.read\.?$|(?:End your turn when you are done|Do not poll the board).*""",
        RegexOption.IGNORE_CASE,
    )

    fun isBoardWake(text: String): Boolean =
        ThreadMessageParseCache.startsWithTrimmed(text, PREFIX)

    fun boardId(text: String): String? {
        if (!ThreadMessageParseCache.startsWithTrimmed(text, PREFIX)) return null
        val m = BOARD_ID_RE.find(text.trimStart()) ?: return null
        return m.groupValues[1].ifEmpty { m.groupValues[2].ifEmpty { null } }
    }

    fun parse(rawText: String): ThreadBoardWake? {
        if (!ThreadMessageParseCache.startsWithTrimmed(rawText, PREFIX)) return null
        return ThreadMessageParseCache.getOrParseBoardWake(rawText, ::parseUncached)
    }

    private fun parseUncached(rawText: String): ThreadBoardWake? {
        val trimmed = rawText.replace("\r\n", "\n").replace('\r', '\n').trim()
        if (!trimmed.startsWith(PREFIX)) return null
        val extractedBoardId = boardId(trimmed)
        val matchedHostHeader = HEADER_LINE_RE.containsMatchIn(trimmed)
        val withoutPrefix = if (matchedHostHeader) {
            HEADER_LINE_RE.replaceFirst(trimmed, "").trim()
        } else {
            trimmed.removePrefix(PREFIX).trim()
        }
        val stripped = stripAgentBoilerplateOutsideFences(withoutPrefix)
            .let(ThreadRemoteReportsParser::sanitizeLeakedProtocolTags)
        val cleanBody = if (matchedHostHeader) {
            stripped
        } else {
            stripped.ifBlank { trimmed.removePrefix(PREFIX).trim() }
        }
        val summary = cleanBody.lineSequence()
            .map { it.trim() }
            .firstOrNull { it.isNotEmpty() && !it.startsWith("```") && !it.startsWith("~~~") }
            .orEmpty()
        return ThreadBoardWake(
            boardId = extractedBoardId,
            summary = summary,
            body = cleanBody,
        )
    }

    private fun stripAgentBoilerplateOutsideFences(text: String): String {
        val lines = text.split('\n')
        val kept = ArrayList<String>(lines.size)
        var fenceChar: Char? = null
        var fenceLen = 0
        for (line in lines) {
            val fence = FENCE_OPEN_RE.find(line)?.groupValues?.get(1)
            if (fenceChar != null) {
                kept.add(line)
                if (fence != null && fence[0] == fenceChar && fence.length >= fenceLen &&
                    line.trim().drop(fence.length).isBlank()
                ) {
                    fenceChar = null
                    fenceLen = 0
                }
                continue
            }
            if (fence != null) {
                fenceChar = fence[0]
                fenceLen = fence.length
                kept.add(line)
                continue
            }
            if (AGENT_BOILERPLATE_RE.matches(line.trim())) continue
            kept.add(line)
        }
        return kept.joinToString("\n").trim()
    }
}
