package si.goat.mobile.features.bots.chat

import java.util.Locale
import si.goat.mobile.features.threads.detail.ThreadInternalDeliveryClassifier
import si.goat.mobile.features.threads.detail.ThreadInternalDeliveryKind
import si.goat.mobile.features.threads.detail.ThreadRemoteReportsParser

/**
 * Enforces RN (`GoatBotScreen.activity.test.tsx:222,246`, `GoatBotScreen.tsx:417-467`) and
 * Desktop (`BotChatCleanView.test.tsx`, `botChatRows.ts`) D3 Clean View for Main & Member Bot Chat:
 * - Zero tool-call / steps work logs in Main & Member chat (`taskId == null && !isTaskView`)
 * - Zero `<remote_reports>`, cross-thread relay bubbles (`Sent from another thread`), watchdog wakes,
 *   or turn memory recall bars (`Recalled N memories`)
 * - Strips leaked `<USER_REQUEST>` / `<ADDITIONAL_METADATA>` envelopes and suppresses `NO_REPLY` / `[SILENT]`
 * - Keeps human-pasted preambles, session-cleared dividers, decision answers, approvals, proposals, and artifacts
 * - Preserves `WorkLog` entries strictly for dedicated Task / Work detail inspection (`taskId != null || isTaskView`)
 */
internal object GoatBotCleanView {
    private val MEMORY_RECALL_REGEX = Regex("""^Recalled\s+\d+\s+memor(?:y|ies)\b""", RegexOption.IGNORE_CASE)
    private val AGENT_SENDER_REGEX = Regex(
        """^\[GOAT: the agent in GOAT thread "([^"]+)"(?: on linked environment "([^"]+)")? sent this message, not the user\.\](?:\s|$)""",
    )
    private val LOCAL_PARENT_REGEX = Regex(
        """^\[GOAT: this direct local parent may ask this worker [^\]]+\](?:\s|$)""",
    )
    private val CHILD_WAKE_REGEX = Regex("""^\[child thread ([^\s\]]+)[^\]]*\]""", RegexOption.IGNORE_CASE)
    private val WATCHDOG_OR_QUEUE_REGEX = Regex(
        """^\[GOAT (?:watchdog|work ledger|work queue)(?::|\])""",
        RegexOption.IGNORE_CASE,
    )
    private val SILENT_MARKER_REGEX = Regex("""^(?:NO_REPLY|\[SILENT\])$""")
    private val INLINE_CODE_SILENT_REGEX = Regex("""^`+(?:NO_REPLY|\[SILENT\])`+$""")
    private val FENCED_SILENT_REGEX = Regex(
        """^(`{3,}|~{3,})[^\n]*\n\s*(?:NO_REPLY|\[SILENT\])\s*\n\1\s*$""",
    )

    fun filterEntries(snapshot: GoatBotFullSnapshot?): List<GoatBotEntry> {
        if (snapshot == null) return emptyList()
        return filterEntries(snapshot.entries, showsTaskSteps = snapshot.showsTaskSteps)
    }

    fun filterEntries(entries: List<GoatBotEntry>, showsTaskSteps: Boolean): List<GoatBotEntry> {
        if (entries.isEmpty()) return emptyList()
        if (showsTaskSteps) return entries
        val out = ArrayList<GoatBotEntry>(entries.size)
        for (entry in entries) {
            when (entry) {
                is GoatBotEntry.WorkLog -> continue
                is GoatBotEntry.User -> {
                    if (isHiddenCleanViewUserEntry(entry.text)) continue
                    out.add(entry)
                }
                is GoatBotEntry.Bot -> {
                    val sanitized = ThreadRemoteReportsParser.sanitizeLeakedProtocolTags(entry.text)
                    if (entry.options.isEmpty() && (sanitized.isBlank() || isSuppressedSilentBotReply(sanitized))) {
                        continue
                    }
                    out.add(if (sanitized == entry.text) entry else entry.copy(text = sanitized))
                }
                is GoatBotEntry.Event -> {
                    val cleaned = cleanEventEntry(entry) ?: continue
                    out.add(cleaned)
                }
                is GoatBotEntry.Approval,
                is GoatBotEntry.Proposal,
                is GoatBotEntry.Artifact,
                -> out.add(entry)
            }
        }
        return out
    }

    internal fun isRemoteReportsEnvelope(text: String): Boolean {
        val trimmed = text.trimStart()
        if (trimmed.isEmpty()) return false
        return trimmed.startsWith("<remote_reports>", ignoreCase = true) ||
            ThreadRemoteReportsParser.parse(text) != null
    }

    internal fun isMemoryRecallNotice(id: String, text: String): Boolean {
        val lowerId = id.lowercase(Locale.US)
        if (lowerId.contains("turn-memory") ||
            lowerId.contains("turn_memory") ||
            lowerId.contains("memory_turn_receipt") ||
            lowerId.contains("memory_search") ||
            lowerId.contains("recalled_memor")
        ) {
            return true
        }
        return MEMORY_RECALL_REGEX.containsMatchIn(text.trim())
    }

    internal fun isSuppressedSilentBotReply(text: String): Boolean {
        val trimmed = text.trim()
        if (trimmed.isEmpty()) return true
        if (SILENT_MARKER_REGEX.matches(trimmed) ||
            INLINE_CODE_SILENT_REGEX.matches(trimmed) ||
            FENCED_SILENT_REGEX.matches(trimmed)
        ) {
            return true
        }
        val lines = trimmed.split('\n').map { it.trim() }.filter { it.isNotEmpty() }
        if (lines.isEmpty()) return true
        val first = lines.first()
        val startsSilent = SILENT_MARKER_REGEX.matches(first) || INLINE_CODE_SILENT_REGEX.matches(first)
        if (!startsSilent) return false
        return lines.drop(1).all { line ->
            line.equals("user", ignoreCase = true) ||
                line.startsWith("<remote_reports>", ignoreCase = true) ||
                line.startsWith("Silent worker recap", ignoreCase = true) ||
                WATCHDOG_OR_QUEUE_REGEX.containsMatchIn(line) ||
                AGENT_SENDER_REGEX.containsMatchIn(line)
        }
    }

    private fun isHiddenCleanViewUserEntry(text: String): Boolean {
        if (isRemoteReportsEnvelope(text)) return true
        val trimmed = text.trim()
        if (trimmed.isEmpty()) return false
        if (trimmed.startsWith("Sent from another thread", ignoreCase = true) ||
            trimmed.startsWith("Update from another thread", ignoreCase = true)
        ) {
            return true
        }
        return AGENT_SENDER_REGEX.containsMatchIn(trimmed) ||
            LOCAL_PARENT_REGEX.containsMatchIn(trimmed) ||
            CHILD_WAKE_REGEX.containsMatchIn(trimmed) ||
            WATCHDOG_OR_QUEUE_REGEX.containsMatchIn(trimmed)
    }

    private fun cleanEventEntry(entry: GoatBotEntry.Event): GoatBotEntry.Event? {
        if (GoatBotSessionCleared.isSessionClearedEntryId(entry.id)) return entry
        if (isMemoryRecallNotice(entry.id, entry.text)) return null
        if (isRemoteReportsEnvelope(entry.text)) return null
        val trimmed = entry.text.trim()
        if (trimmed.isEmpty()) return null
        if (trimmed.startsWith("Sent from another thread", ignoreCase = true) ||
            trimmed.startsWith("Update from another thread", ignoreCase = true)
        ) {
            return null
        }
        val classified = ThreadInternalDeliveryClassifier.classify(entry.text, isSystemRole = true)
        if (classified != null) {
            if (classified.kind != ThreadInternalDeliveryKind.DECISION) return null
            val stripped = ThreadInternalDeliveryClassifier.stripEnvelope(entry.text).body.trim()
            if (stripped.isEmpty()) return null
            return if (stripped == entry.text) entry else entry.copy(text = stripped)
        }
        val sanitized = ThreadRemoteReportsParser.sanitizeLeakedProtocolTags(entry.text)
        if (sanitized.isBlank()) return null
        return if (sanitized == entry.text) entry else entry.copy(text = sanitized)
    }
}
