package si.goat.mobile.features.wave11f.preview

import java.time.Instant
import java.util.concurrent.atomic.AtomicInteger
import si.goat.mobile.core.PreviewFixtures
import si.goat.mobile.core.ThreadMessageKind
import si.goat.mobile.features.conversationfind.HISTORY_HITS_PER_THREAD
import si.goat.mobile.features.conversationfind.HISTORY_PAGE_SIZE
import si.goat.mobile.features.conversationfind.HistoryHitSource
import si.goat.mobile.features.conversationfind.HistorySearchClient
import si.goat.mobile.features.conversationfind.HistorySearchHit
import si.goat.mobile.features.conversationfind.HistorySearchRequest
import si.goat.mobile.features.conversationfind.HistorySearchResult
import si.goat.mobile.features.conversationfind.HistorySearchScope
import si.goat.mobile.features.conversationfind.historyQueryMeetsMinimumLength
import si.goat.mobile.features.conversationfind.isRemoteMachineThreadId
import si.goat.mobile.features.voiceinput.VoicePermission
import si.goat.mobile.features.voiceinput.VoiceTranscriber

/**
 * Process-local [HistorySearchClient] over the deterministic [PreviewFixtures] threads and messages
 * (plus the demo board's child thread [PREVIEW_CHILD_THREAD_ID] under [PREVIEW_WAVE11F_THREAD_ID]).
 */
internal class PreviewHistorySearchClient : HistorySearchClient {

    private data class IndexedMessage(
        val id: String?,
        val source: HistoryHitSource,
        val text: String,
        val createdAtIso: String,
    )

    private data class IndexedThread(
        val threadId: String,
        val title: String,
        val hostName: String?,
        val parentThreadId: String? = null,
        val messages: List<IndexedMessage>,
    )

    private val threads: List<IndexedThread> = buildIndex()

    override suspend fun search(request: HistorySearchRequest): HistorySearchResult {
        val needle = request.query.trim()
        if (!historyQueryMeetsMinimumLength(needle)) {
            return HistorySearchResult(hits = emptyList(), localOnly = true, truncated = false, indexComplete = true)
        }
        if (request.scope != HistorySearchScope.ALL && isRemoteMachineThreadId(request.threadId)) {
            return HistorySearchResult(hits = emptyList(), localOnly = true, truncated = false, indexComplete = true)
        }

        val allowedIds: Set<String>? = when (request.scope) {
            HistorySearchScope.THREAD -> setOf(request.threadId)
            HistorySearchScope.SUBTREE -> subtreeIds(request.threadId)
            HistorySearchScope.ALL -> null
        }

        val allHits = ArrayList<HistorySearchHit>()
        for (thread in threads) {
            if (allowedIds != null && thread.threadId !in allowedIds) continue
            var perThreadCount = 0

            for (msg in thread.messages) {
                if (perThreadCount >= HISTORY_HITS_PER_THREAD) break
                val compact = msg.text.replace('\n', ' ').trim()
                val idx = compact.indexOf(needle, ignoreCase = true)
                if (idx >= 0) {
                    allHits.add(
                        HistorySearchHit(
                            threadId = thread.threadId,
                            title = thread.title,
                            source = msg.source,
                            snippet = buildSnippet(compact, idx, needle.length),
                            messageId = msg.id,
                            messageCreatedAt = msg.createdAtIso,
                            hostName = thread.hostName,
                        ),
                    )
                    perThreadCount += 1
                }
            }

            if (perThreadCount < HISTORY_HITS_PER_THREAD) {
                val titleIdx = thread.title.indexOf(needle, ignoreCase = true)
                if (titleIdx >= 0) {
                    allHits.add(
                        HistorySearchHit(
                            threadId = thread.threadId,
                            title = thread.title,
                            source = HistoryHitSource.TITLE,
                            snippet = thread.title,
                            messageId = null,
                            messageCreatedAt = thread.messages.firstOrNull()?.createdAtIso,
                            hostName = thread.hostName,
                        ),
                    )
                }
            }
        }

        val truncated = allHits.size > HISTORY_PAGE_SIZE
        val page = if (truncated) allHits.take(HISTORY_PAGE_SIZE) else allHits
        return HistorySearchResult(
            hits = page,
            localOnly = true,
            truncated = truncated,
            indexComplete = true,
        )
    }

    private fun subtreeIds(rootThreadId: String): Set<String> {
        val result = LinkedHashSet<String>()
        val queue = ArrayDeque<String>()
        result.add(rootThreadId)
        queue.add(rootThreadId)
        while (queue.isNotEmpty()) {
            val current = queue.removeFirst()
            for (thread in threads) {
                if (thread.parentThreadId == current && result.add(thread.threadId)) {
                    queue.add(thread.threadId)
                }
            }
        }
        return result
    }

    private fun buildSnippet(compact: String, matchStart: Int, matchLength: Int): String {
        if (compact.length <= SNIPPET_MAX_CHARS) return compact
        val start = (matchStart - SNIPPET_RADIUS).coerceAtLeast(0)
        val end = (matchStart + matchLength + SNIPPET_RADIUS).coerceAtMost(compact.length)
        val prefix = if (start > 0) "…" else ""
        val suffix = if (end < compact.length) "…" else ""
        return prefix + compact.substring(start, end).trim() + suffix
    }

    private fun buildIndex(): List<IndexedThread> {
        val summariesById = (PreviewFixtures.initialThreadsPageOne + PreviewFixtures.extraThreadsPageTwo)
            .associateBy { it.id }
        val detailsById = PreviewFixtures.initialThreadDetails()
        val result = ArrayList<IndexedThread>()

        for ((id, summary) in summariesById) {
            val detail = detailsById[id]
            val baseEpoch = summary.updatedEpochMs
            val messages = if (detail != null) {
                // History search returns messages only (RN conversationFindMatches.ts:98-106): tool, diff, approval
                // and ask rows are not indexed, so every hit is one the find bar can reveal.
                detail.items.mapIndexedNotNull { index, item ->
                    if (item.kind != ThreadMessageKind.USER && item.kind != ThreadMessageKind.ASSISTANT) return@mapIndexedNotNull null
                    if (item.body.isEmpty()) return@mapIndexedNotNull null
                    IndexedMessage(
                        id = item.id,
                        source = when (item.kind) {
                            ThreadMessageKind.USER -> HistoryHitSource.USER
                            else -> HistoryHitSource.ASSISTANT
                        },
                        text = item.body,
                        createdAtIso = Instant.ofEpochMilli(baseEpoch - index * 60_000L).toString(),
                    )
                }
            } else {
                listOfNotNull(
                    summary.lastMessagePreview?.takeIf { it.isNotBlank() }?.let { preview ->
                        IndexedMessage(
                            id = "$id-preview",
                            source = HistoryHitSource.ASSISTANT,
                            text = preview,
                            createdAtIso = Instant.ofEpochMilli(baseEpoch).toString(),
                        )
                    },
                )
            }
            result.add(
                IndexedThread(
                    threadId = id,
                    title = summary.title,
                    hostName = summary.environmentName,
                    messages = messages,
                ),
            )
        }

        // Demo board child thread under thread-m3b so Subtree scope exercises parent + child threads.
        result.add(
            IndexedThread(
                threadId = PREVIEW_CHILD_THREAD_ID,
                title = "Android preview verification",
                hostName = PREVIEW_DEVICE_HOST_ID,
                parentThreadId = PREVIEW_WAVE11F_THREAD_ID,
                messages = listOf(
                    IndexedMessage(
                        id = "qa-2",
                        source = HistoryHitSource.ASSISTANT,
                        text = "Verified goat-dev Android emulator frames on lidge for Preview screenshots.",
                        createdAtIso = Instant.ofEpochMilli(1_700_000_880_000L).toString(),
                    ),
                    IndexedMessage(
                        id = "qa-1",
                        source = HistoryHitSource.USER,
                        text = "Check the Wave 11F board, browser, and device preview flows on goat-dev.",
                        createdAtIso = Instant.ofEpochMilli(1_700_000_840_000L).toString(),
                    ),
                ),
            ),
        )
        return result
    }

    private companion object {
        const val SNIPPET_MAX_CHARS = 120
        const val SNIPPET_RADIUS = 48
    }
}

/**
 * Deterministic in-memory [VoiceTranscriber] for Preview mode.
 *
 * Grants microphone permission, marks recording active in [record] until [stop] returns a deterministic
 * preview URI, and transcribes that URI to a short canned sentence.
 */
internal class PreviewVoiceTranscriber : VoiceTranscriber {
    private val lock = Any()
    private val recordingSequence = AtomicInteger(0)
    private var activeUri: String? = null
    private val allocatedUris = LinkedHashSet<String>()

    override suspend fun requestPermission(): VoicePermission =
        VoicePermission(granted = true, canAskAgain = true)

    override suspend fun prepare(locale: String) = Unit

    override suspend fun record(forDurationSeconds: Int) {
        synchronized(lock) {
            val uri = "preview://voice/recording-${recordingSequence.incrementAndGet()}"
            activeUri = uri
            allocatedUris.add(uri)
        }
    }

    override suspend fun stop(): String? = synchronized(lock) {
        val uri = activeUri
        activeUri = null
        uri
    }

    override suspend fun transcribe(uri: String, locale: String): String =
        DEMO_TRANSCRIPT

    override fun release(uri: String?) {
        if (uri == null) return
        synchronized(lock) {
            allocatedUris.remove(uri)
            if (activeUri == uri) activeUri = null
        }
    }

    internal companion object {
        const val DEMO_TRANSCRIPT = "Check the Android preview build and capture screenshots."
    }
}
