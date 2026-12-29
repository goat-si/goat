package si.goat.mobile.features.threads

import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.flowOf
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.features.devtools.CoreValueResult

/** Wire binding for `ClientFrame::SendChatApproval` (`crates/goat2-contracts/src/card.rs:281-287`). */
data class ChatApprovalBinding(
    val requestId: String,
    val approvalContentHash: String,
    val cardRevision: Long,
    val expiresAtMs: Long,
)

/**
 * Optional host-backed extended thread actions (`clear_session`, `create_side_chat`,
 * `rewind_branch`, `switch_branch`, `pre_compact_fork`, `send_chat_approval`,
 * `work_stall_stop`, `work_stall_wait`, and queued-input controls `edit_queued`,
 * `reorder_queued`, `promote_to_steer`), implemented by [LiveGoatCoreClient] and
 * forwarded fail-closed by [CutoverGatedGoatCoreClientDelegates].
 */
interface ThreadExtendedActionsClient {
    suspend fun clearThreadSession(threadId: String): CoreActionResult =
        CoreActionResult.Unavailable("Session clear is not supported.")

    suspend fun createSideChat(threadId: String, prompt: String? = null): Pair<CoreActionResult, String?> =
        CoreActionResult.Unavailable("Side chat is not supported.") to null

    /** The open side chat of a main thread to go back to, null when it has none. Fails when that cannot be found out now. */
    suspend fun resumableSideChat(threadId: String): CoreValueResult<String?> = CoreValueResult.Success(null)

    /** The side chats a main thread shows, again with every change. */
    fun sideChats(threadId: String): Flow<ThreadSideChats> = flowOf(ThreadSideChats())

    /** The person picked this side chat, so "Open side chat" goes back to it. */
    fun noteOpenedSideChat(threadId: String, sideChatId: String) = Unit

    suspend fun rewindThreadBranch(
        threadId: String,
        targetRunId: String,
        newText: String? = null,
        /** The same for every try of one edit. Null makes a new one. */
        clientRequestId: String? = null,
    ): CoreActionResult = CoreActionResult.Unavailable("Branch rewind is not supported.")

    suspend fun switchThreadBranch(threadId: String, targetRunId: String): CoreActionResult =
        CoreActionResult.Unavailable("Branch switch is not supported.")

    suspend fun preCompactForkThread(threadId: String): Pair<CoreActionResult, String?> =
        CoreActionResult.Unavailable("Pre-compact fork is not supported.") to null

    suspend fun sendChatApproval(
        threadId: String,
        text: String,
        binding: ChatApprovalBinding,
    ): CoreActionResult = CoreActionResult.Unavailable("Chat approval is not supported.")

    suspend fun stopStalledWork(
        workerThreadId: String,
        runId: String,
        lastActivityAt: String,
    ): CoreActionResult = CoreActionResult.Unavailable("Stall stop is not supported.")

    suspend fun waitOnStalledWork(
        workerThreadId: String,
        runId: String,
        lastActivityAt: String,
    ): CoreActionResult = CoreActionResult.Unavailable("Stall wait is not supported.")

    suspend fun editQueuedInput(threadId: String, inputId: String, text: String): CoreActionResult =
        CoreActionResult.Unavailable("Queue edit is not supported.")

    suspend fun reorderQueuedInputs(threadId: String, inputIds: List<String>): CoreActionResult =
        CoreActionResult.Unavailable("Queue reorder is not supported.")

    suspend fun promoteQueuedToSteer(threadId: String, inputId: String): CoreActionResult =
        CoreActionResult.Unavailable("Promote to steer is not supported.")
}

/**
 * Lexicographic fractional-index key generator for pinned thread reordering (`S2-07`),
 * ensuring multiple moves produce strictly ordered distinct keys instead of collapsing to `"0"`/`"z"`.
 */
internal object FractionalOrderKey {
    private const val ALPHABET = "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz"
    private const val MIN_CHAR = '0'
    private const val MAX_CHAR = 'z'

    fun between(before: String?, after: String?): String {
        val left = before?.trim().orEmpty()
        val right = after?.trim().orEmpty()
        if (left.isEmpty() && right.isEmpty()) return "V"
        if (left.isEmpty()) return decrementKey(right)
        if (right.isEmpty()) return incrementKey(left)
        if (left >= right) return incrementKey(left)

        val sb = StringBuilder()
        var i = 0
        while (true) {
            val lIdx = if (i < left.length) indexOf(left[i]) else 0
            val rIdx = if (i < right.length) indexOf(right[i]) else ALPHABET.length
            if (lIdx == rIdx) {
                sb.append(ALPHABET[lIdx])
                i++
                continue
            }
            if (rIdx - lIdx > 1) {
                sb.append(ALPHABET[(lIdx + rIdx) / 2])
                return sb.toString()
            }
            sb.append(ALPHABET[lIdx])
            i++
            while (true) {
                val nextL = if (i < left.length) indexOf(left[i]) else 0
                if (nextL < ALPHABET.length - 1) {
                    sb.append(ALPHABET[(nextL + ALPHABET.length) / 2])
                    return sb.toString()
                }
                sb.append(MAX_CHAR)
                i++
            }
        }
    }

    private fun decrementKey(key: String): String {
        val idx = indexOf(key.first())
        if (idx > 1) return ALPHABET[idx / 2].toString()
        val firstNonMin = key.indexOfFirst { it > MIN_CHAR }
        if (firstNonMin > 0) {
            val cIdx = indexOf(key[firstNonMin])
            return if (cIdx > 1) {
                key.substring(0, firstNonMin) + ALPHABET[cIdx / 2]
            } else {
                key.substring(0, firstNonMin) + MIN_CHAR + ALPHABET[ALPHABET.length / 2]
            }
        }
        return "${MIN_CHAR}${ALPHABET[ALPHABET.length / 2]}"
    }

    private fun incrementKey(key: String): String {
        val lastIdx = indexOf(key.last())
        if (lastIdx < ALPHABET.length - 2) {
            return key.dropLast(1) + ALPHABET[(lastIdx + ALPHABET.length) / 2]
        }
        return key + ALPHABET[ALPHABET.length / 2]
    }

    private fun indexOf(c: Char): Int {
        val found = ALPHABET.indexOf(c)
        return when {
            found >= 0 -> found
            c < MIN_CHAR -> 0
            else -> ALPHABET.length - 1
        }
    }
}
