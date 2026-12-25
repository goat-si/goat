package si.goat.mobile.features.richcontent.markdown

import si.goat.mobile.core.media.HeldThreadRef
import si.goat.mobile.core.models.CodexThreadLink
import si.goat.mobile.features.threads.board.decodeRemoteMachineThreadId
import si.goat.mobile.features.threads.board.encodeRemoteMachineThreadId
import java.io.ByteArrayOutputStream
import java.nio.ByteBuffer
import java.nio.charset.CharacterCodingException
import java.nio.charset.CodingErrorAction

/** Where the turns of a feed place a thread (RN `ThreadLinkPlacement`, mobileThreadLinks.ts:24-35). */
sealed interface ThreadLinkPlacement {
    /** The id the environment holds the thread under. */
    data class Placed(val threadId: String) : ThreadLinkPlacement

    /** The turns name a machine this app does not know, a name two machines share, or two machines. */
    data object Unresolved : ThreadLinkPlacement
}

/** Where a thread link opens (RN `MobileThreadLinkTarget`, mobileThreadLinks.ts:6-17). */
sealed interface ThreadLinkTarget {
    /** The thread, [held] when the phone holds its shell, on [machineNodeId] (null for the environment's own machine). */
    data class Thread(val ref: HeldThreadRef, val held: Boolean, val machineNodeId: String?) : ThreadLinkTarget

    /** Two other machines hold a thread with this id: neither opens (fail closed). */
    data object Ambiguous : ThreadLinkTarget

    /** The turns that started or messaged the thread name a machine this app cannot settle on. */
    data object Unplaced : ThreadLinkTarget
}

/**
 * RN `percentDecodedThreadLinkId` (packages/shared/src/threadLinks.ts:161-168): the id with its percent escapes
 * decoded as `decodeURIComponent` does, or null when it has none, they do not decode, or nothing is left.
 */
fun percentDecodedThreadLinkId(threadId: String): String? {
    if ('%' !in threadId) return null
    val bytes = ByteArrayOutputStream()
    var index = 0
    while (index < threadId.length) {
        val char = threadId[index]
        if (char == '%') {
            if (index + 2 > threadId.lastIndex) return null
            val high = Character.digit(threadId[index + 1], 16)
            val low = Character.digit(threadId[index + 2], 16)
            if (high < 0 || low < 0) return null
            bytes.write(high * 16 + low)
            index += 3
        } else {
            val end = if (char.isHighSurrogate() && index + 1 < threadId.length) index + 2 else index + 1
            bytes.write(threadId.substring(index, end).toByteArray(Charsets.UTF_8))
            index = end
        }
    }
    val decoded = try {
        Charsets.UTF_8.newDecoder()
            .onMalformedInput(CodingErrorAction.REPORT)
            .onUnmappableCharacter(CodingErrorAction.REPORT)
            .decode(ByteBuffer.wrap(bytes.toByteArray()))
            .toString()
    } catch (_: CharacterCodingException) {
        return null
    }
    return decoded.takeIf { it != threadId && it.isNotBlank() }
}

/**
 * RN `resolveMobileThreadLink` (apps/mobile/src/lib/mobileThreadLinks.ts:52-118). Agents write a thread's own id, but
 * the phone holds a thread another machine relays under a machine-scoped id, so the id resolves, seen from the thread
 * that holds the link ([contextThreadId]), in this order:
 * 1. a machine-scoped id opens that id (the held ref when there is one);
 * 2. the thread on the same other machine, when the link sits in a thread relayed from one;
 * 3. the thread of the link's environment;
 * 4. the one held thread with that id on any environment or machine (two or more are ambiguous);
 *    A Codex link names an imported thread. Without one it means the one thread that runs on that session ([codexThreads], web `codexThreadLinkKey`);
 * 5. the machine the feed's turns place it on ([placeTurnThread]; an unresolved placement opens nothing);
 * 6. else the link's machine: the relaying machine of a relayed context thread, or the environment's own.
 * Each step tries the id as written and then percent-decoded.
 */
fun resolveThreadLink(
    environmentId: String,
    threadId: String,
    contextThreadId: String?,
    refs: List<HeldThreadRef>,
    placeTurnThread: ((String) -> ThreadLinkPlacement?)?,
    codexThreads: (session: String) -> List<HeldThreadRef> = { emptyList() },
): ThreadLinkTarget {
    val ids = listOfNotNull(threadId, percentDecodedThreadLinkId(threadId))
    val contextNodeId = contextThreadId?.let { decodeRemoteMachineThreadId(it)?.nodeId }
    fun heldRef(id: String) = refs.firstOrNull { it.environmentId == environmentId && it.threadId == id }
    fun target(ref: HeldThreadRef, held: Boolean) =
        ThreadLinkTarget.Thread(ref, held, decodeRemoteMachineThreadId(ref.threadId)?.nodeId)

    for (id in ids) {
        if (decodeRemoteMachineThreadId(id) == null) continue
        val exact = refs.filter { it.threadId == id }
        val held = heldRef(id) ?: exact.singleOrNull()
        return target(held ?: HeldThreadRef(environmentId, id), held != null)
    }
    if (contextNodeId != null) {
        for (id in ids) {
            heldRef(encodeRemoteMachineThreadId(contextNodeId, id))?.let { return target(it, true) }
        }
    }
    for (id in ids) heldRef(id)?.let { return target(it, true) }
    var ambiguous = false
    for (id in ids) {
        val matches = refs.filter { it.threadId == id || decodeRemoteMachineThreadId(it.threadId)?.threadId == id }.distinct()
        if (matches.size == 1) return target(matches.single(), true)
        if (matches.size > 1) {
            ambiguous = true
            break
        }
    }
    CodexThreadLink.sessionOfThreadId(threadId)?.takeUnless { ambiguous }?.let { session ->
        val running = codexThreads(session)
        if (running.size > 1) return ThreadLinkTarget.Ambiguous
        running.singleOrNull()?.let { return target(it, true) }
    }
    var unplaced = false
    for (id in ids) {
        when (val placement = placeTurnThread?.invoke(id)) {
            null -> continue
            ThreadLinkPlacement.Unresolved -> unplaced = true
            is ThreadLinkPlacement.Placed -> {
                val held = heldRef(placement.threadId)
                return target(held ?: HeldThreadRef(environmentId, placement.threadId), held != null)
            }
        }
    }
    if (ambiguous) return ThreadLinkTarget.Ambiguous
    if (unplaced) return ThreadLinkTarget.Unplaced
    val fallback = if (contextNodeId == null) threadId else encodeRemoteMachineThreadId(contextNodeId, threadId)
    return target(HeldThreadRef(environmentId, fallback), false)
}
