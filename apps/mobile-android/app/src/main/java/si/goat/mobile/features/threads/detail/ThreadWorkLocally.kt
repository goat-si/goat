package si.goat.mobile.features.threads.detail

import si.goat.mobile.features.threads.newtask.NewTaskStartJournal
import kotlinx.coroutines.NonCancellable
import android.content.res.Resources
import android.net.Uri
import java.io.File
import java.util.UUID
import java.util.concurrent.ConcurrentHashMap
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import si.goat.mobile.R
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.media.GoatRichContentHost
import si.goat.mobile.core.media.HostCallResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.models.NewTaskStartRequest
import si.goat.mobile.core.models.NewTaskWorkspaceMode
import si.goat.mobile.core.rpc.RPC_OUTCOME_UNKNOWN
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.ServerQueueAndHoldStore
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.ThreadsListClient

/** The sentences for what can go wrong, in the person's language. */
internal class ThreadWorkLocallyTexts(val fileUnreadable: (String) -> String, val failed: String, val alreadyStarted: String) {
    companion object {
        fun of(resources: Resources) =
            ThreadWorkLocallyTexts(
                { resources.getString(R.string.b25_work_locally_file, it) }, resources.getString(R.string.b25_work_locally_failed),
                resources.getString(R.string.b25_work_locally_started),
            )
    }
}

/** What waits for the worktree, in the order it would run. */
internal data class ThreadWaitingMessages(val text: String, val attachments: List<ComposerAttachment>, val projectId: String, val projectRoot: String)

/**
 * "Work locally" for a thread whose worktree is being made or failed. The computer cannot move such a thread: until its
 * worktree is ready it has no folder. So the setup is cancelled, and the waiting messages start a new thread in the
 * project folder (iOS `ThreadDetailViewModel+WorkLocally.swift`, RN `handleWorkLocally`).
 */
internal class ThreadWorkLocally(
    private val threadKey: String,
    private val coreClient: GoatCoreClient,
    private val scope: CoroutineScope,
    private val onProblem: (CoreActionResult) -> Unit,
    private val cancelSetup: suspend () -> CoreActionResult = {
        cancelWorktreeSetupRpc(coreClient, HostScopedThreadId.parse(threadKey).environmentId.ifBlank { null }, threadKey)
    },
) {
    private val _isRunning = MutableStateFlow(false)
    val isRunning: StateFlow<Boolean> = _isRunning.asStateFlow()

    /** Null once the thread has work of its own, or while its start is not loaded. */
    fun waiting(snapshot: ThreadDetailSnapshot?): ThreadWaitingMessages? {
        if (snapshot == null || snapshot.hasMoreHistory || threadKey in moved) return null
        if (snapshot.runBoundaries.isNotEmpty() || snapshot.items.any { it.kind == ThreadMessageKind.ASSISTANT }) return null
        val metadata = (coreClient as? ThreadsListClient)?.threadsListMetadata?.value?.get(threadKey)
        if (metadata?.hasActiveRun == true) return null
        val root = metadata?.projectWorkspaceRoot?.trim().orEmpty()
        val projectId = metadata?.projectId?.trim().orEmpty()
        if (root.isEmpty() && projectId.isEmpty()) return null
        // The queue holds the messages as they were edited and ordered last. The feed keeps the first text.
        val queued = ServerQueueAndHoldStore.serverQueuedFor(threadKey).filterNot { it.isInternalDelivery }
        val queuedIds = queued.mapTo(HashSet()) { it.id }
        val sent = snapshot.items.asReversed().filter { it.kind == ThreadMessageKind.USER && it.id !in queuedIds }
        val texts = sent.map { it.body } + queued.map { it.text }
        val text = texts.map { ComposerContextDisplay.forDraft(StandingInstructionsParser.split(it).text).trim() }
            .filter { it.isNotEmpty() }.joinToString("\n\n")
        val attachments = (sent.flatMap { it.attachments } + queued.flatMap { it.attachments }).distinctBy { it.id }
        if (text.isEmpty() && attachments.isEmpty()) return null
        return ThreadWaitingMessages(text, attachments, projectId, root)
    }

    /** One start of a new thread. [sent] is the exact request that left the phone. */
    private class Attempt(val request: NewTaskStartRequest, @Volatile var sent: String? = null)

    /** Ends a start before its request leaves the phone. */
    private class NotStarted(val problem: CoreActionResult) : Exception()

    /**
     * The files are read and uploaded before the setup is cancelled, so a file that fails leaves the setup running. What
     * waits is looked at again right before the request goes out: the setup may have finished meanwhile, or been tried again
     * from another device, and then the thread runs its own messages. [folder] holds the copies until they are sent.
     */
    fun start(folder: File, texts: ThreadWorkLocallyTexts, onOpenThread: (String) -> Unit) {
        val snapshot = coreClient.observeThread(threadKey).value
        val waiting = waiting(snapshot) ?: return
        if (!_isRunning.compareAndSet(expect = false, update = true)) return
        scope.launch {
            val copies = File(folder, "$FOLDER_PREFIX${UUID.randomUUID()}")
            withContext(Dispatchers.IO) { deleteOldCopies(folder) }
            try {
                val attempt = unanswered[threadKey] ?: when (val prepared = prepare(waiting, snapshot!!, copies)) {
                    is CoreValueResult.Failure -> return@launch onProblem(CoreActionResult.Rejected(texts.fileUnreadable(prepared.message)))
                    is CoreValueResult.Success -> Attempt(prepared.value)
                }
                val wasSentBefore = attempt.sent != null
                // A start whose answer got lost is sent again word for word. The computer starts nothing twice.
                val journal = NewTaskStartJournal(attempt.sent) { request ->
                    endSetup(texts)
                    attempt.sent = request
                    unanswered[threadKey] = attempt
                }
                when (val started = withContext(journal) { coreClient.startNewTask(attempt.request) }) {
                    is CoreValueResult.Success -> {
                        moved += threadKey
                        unanswered.remove(threadKey)
                        onOpenThread(HostScopedThreadId.format(started.value.environmentId, started.value.threadId))
                    }
                    is CoreValueResult.Failure -> {
                        if (!mayHaveStarted(started, wasSentBefore)) unanswered.remove(threadKey)
                        onProblem(CoreActionResult.Rejected(started.message.ifBlank { texts.failed }))
                    }
                }
            } catch (stopped: NotStarted) {
                onProblem(stopped.problem)
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (_: Exception) {
                onProblem(CoreActionResult.Rejected(texts.failed))
            } finally {
                withContext(NonCancellable + Dispatchers.IO) { copies.deleteRecursively() }
                _isRunning.value = false
            }
        }
    }

    /**
     * Holds the thread's queue on the computer. That is done every time, whatever the card says: a setup tried again from
     * another device can be ready with its turn still waiting for a free slot, and nothing on the phone shows it. The
     * computer accepts a stop for a thread that does nothing.
     */
    private suspend fun endSetup(texts: ThreadWorkLocallyTexts) {
        fun checkStillWaiting() {
            if (waiting(coreClient.observeThread(threadKey).value) == null) throw NotStarted(CoreActionResult.Rejected(texts.alreadyStarted))
        }
        checkStillWaiting()
        val cancelled = cancelSetup()
        if (cancelled != CoreActionResult.Accepted) throw NotStarted(cancelled)
        checkStillWaiting()
    }

    /** Whether [failure] leaves open that the computer started the thread, now or at a try before this one. */
    private fun mayHaveStarted(failure: CoreValueResult.Failure, wasSentBefore: Boolean): Boolean =
        failure.errorCode in NO_ANSWER || (wasSentBefore && (failure.isUnavailable || failure.errorCode in NOT_REACHED))

    private suspend fun prepare(waiting: ThreadWaitingMessages, snapshot: ThreadDetailSnapshot, copies: File): CoreValueResult<NewTaskStartRequest> {
        val scoped = HostScopedThreadId.parse(threadKey)
        val files = waiting.attachments.map { attachment ->
            if (attachment.uriString != null) attachment
            else copyOf(scoped, attachment, copies) ?: return CoreValueResult.Failure(attachment.name, errorCode = FILE_UNREADABLE)
        }
        return CoreValueResult.Success(
            NewTaskStartRequest(
                requestId = "crq-${UUID.randomUUID()}", environmentId = scoped.environmentId, projectId = waiting.projectId,
                workspaceRoot = waiting.projectRoot, workspaceMode = NewTaskWorkspaceMode.LOCAL, branch = null, worktreePath = null,
                startFromOrigin = false, selection = snapshot.composerSelection, text = waiting.text, attachments = files,
            ),
        )
    }

    /** A file of a sent message belongs to its thread on the computer, so the new thread needs its own copy. */
    private suspend fun copyOf(scoped: HostScopedThreadId, attachment: ComposerAttachment, copies: File): ComposerAttachment? {
        val media = coreClient as? GoatRichContentHost ?: return null
        val read = media.loadThreadAttachment(scoped.environmentId, scoped.threadId, attachment.id)
        val payload = (read as? HostCallResult.Success)?.value ?: return null
        val mimeType = payload.mimeType
        val file = withContext(Dispatchers.IO) {
            copies.mkdirs()
            File(copies, UUID.randomUUID().toString()).apply { writeBytes(payload.bytes) }
        }
        return attachment.copy(
            id = "local-${UUID.randomUUID()}", uriString = Uri.fromFile(file).toString(),
            mimeType = attachment.mimeType ?: mimeType, sizeBytes = file.length(),
        )
    }

    companion object {
        const val FILE_UNREADABLE = "file_unreadable"
        private val NO_ANSWER = setOf(RPC_OUTCOME_UNKNOWN, "unknown_outcome")
        private val NOT_REACHED = setOf("remote_unreachable", "peer_unreachable")
        private const val FOLDER_PREFIX = "work-locally-"
        private const val OLD_COPY_MS = 24L * 60 * 60 * 1000

        /** An app that was stopped in between leaves its copies behind. */
        private fun deleteOldCopies(folder: File) = folder.listFiles().orEmpty()
            .filter { it.name.startsWith(FOLDER_PREFIX) && System.currentTimeMillis() - it.lastModified() > OLD_COPY_MS }
            .forEach { it.deleteRecursively() }

        /** Threads whose messages went on elsewhere, so that opening one again does not offer to start them twice. */
        private val moved: MutableSet<String> = ConcurrentHashMap.newKeySet()
        private val unanswered = ConcurrentHashMap<String, Attempt>()

        internal fun clearForTests() {
            moved.clear()
            unanswered.clear()
        }
    }
}
