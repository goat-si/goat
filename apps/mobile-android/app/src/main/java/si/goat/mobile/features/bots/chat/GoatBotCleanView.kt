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
 * - Keeps what another bot wrote into the chat, as that bot's own row (`GoatBotPeerMessages`)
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

    fun filterEntries(snapshot: GoatBotFullSnapshot?): List<GoatBotEntry> {
        if (snapshot == null) return emptyList()
        return filterEntries(snapshot.entries, showsTaskSteps = snapshot.showsTaskSteps)
    }

    fun filterEntries(entries: List<GoatBotEntry>, showsTaskSteps: Boolean): List<GoatBotEntry> {
        if (entries.isEmpty()) return emptyList()
        if (showsTaskSteps) return joinGoatBotWorkResults(entries)
        val out = ArrayList<GoatBotEntry>(entries.size)
        for (entry in entries) {
            when (entry) {
                is GoatBotEntry.WorkLog -> continue
                is GoatBotEntry.User -> {
                    if (isHiddenCleanViewUserEntry(entry.text)) continue
                    out.add(entry)
                }
                is GoatBotEntry.Bot -> {
                    val isStreaming = entry.id.startsWith("streaming-")
                    if (entry.options.isEmpty()) {
                        if (isStreaming && GoatBotReplySanitizer.couldBeSuppressedStreamingPrefix(entry.text)) {
                            continue
                        }
                        if (!isStreaming && GoatBotReplySanitizer.isSuppressedBotReply(entry.text)) {
                            continue
                        }
                    }
                    val sanitized = GoatBotReplySanitizer.sanitizeBotAssistantText(entry.text, streaming = isStreaming)
                    if (entry.options.isEmpty() && sanitized.isBlank()) {
                        continue
                    }
                    out.add(if (sanitized == entry.text) entry else entry.copy(text = sanitized))
                }
                is GoatBotEntry.Event -> {
                    val cleaned = cleanEventEntry(entry) ?: continue
                    out.add(cleaned)
                }
                is GoatBotEntry.WorkResult,
                is GoatBotEntry.Approval,
                is GoatBotEntry.Proposal,
                is GoatBotEntry.Artifact,
                is GoatBotEntry.HtmlRender,
                is GoatBotEntry.PeerMessage,
                -> out.add(entry)
            }
        }
        return GoatBotPeerMessages.group(joinGoatBotWorkResults(out))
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

    internal fun isSuppressedSilentBotReply(text: String): Boolean =
        GoatBotReplySanitizer.isSuppressedBotReply(text)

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
        if (entry.isNotice || GoatBotSessionCleared.isSessionClearedEntryId(entry.id)) return entry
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
