package si.goat.mobile.features.notes

import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.remember
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.runningFold
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.features.devtools.CoreValueResult

/**
 * Environments whose saved drafts can be delivered now, sorted so shell updates compare equal. The workspace's own
 * offline flag is left out: it describes the active host, and drafts of the other hosts still go out.
 */
internal fun notesFlushTargets(workspace: WorkspaceSnapshot): List<String> =
    workspace.hosts.filter { it.isOnline && !it.authExpired }.map { it.id }.distinct().sorted()

/**
 * Delivers saved note drafts without a manual Refresh. Port of RN `useNotesOutboxWorker` (`notes-state.ts:99`):
 * flushes every connected environment when it starts, when the set of connected environments changes, and each time
 * the app resumes.
 *
 * Android learns write access by asking the host, so a draft can still be pending right after a reconnect. Such a
 * draft is tried again after each of [retryDelaysMs], then waits for the next reconnect or resume.
 */
class NotesOutboxWorker(
    private val coreClient: GoatCoreClient,
    private val retryDelaysMs: List<Long> = DEFAULT_RETRY_DELAYS_MS,
    private val errorReporter: (Throwable) -> Unit = { error ->
        System.err.println("NotesOutboxWorker: outbox unavailable: ${error.javaClass.simpleName}")
    },
) {
    private val controller = NotesOutboxRegistry.controllerFor(coreClient)

    /** Runs until cancelled. [lifecycleStates] is the state of the screen or app that mounts the worker. */
    suspend fun run(lifecycleStates: Flow<Lifecycle.State>): Unit = coroutineScope {
        val worker = this
        val jobs = mutableMapOf<String, Job>()
        val foreground = lifecycleStates.runningFold(Foreground()) { previous, state -> previous.next(state) }
        val connected = coreClient.workspace.map(::notesFlushTargets).distinctUntilChanged()
        var generation = 0
        combine(connected, foreground) { ids, app -> (if (app.visible) ids else emptyList()) to app.resumes }
            .distinctUntilChanged()
            .collect { (ids, _) ->
                generation += 1
                val flushGeneration = generation
                jobs.values.forEach(Job::cancel)
                jobs.clear()
                ids.forEach { id -> jobs[id] = launch { flushUntilDelivered(worker, id, flushGeneration) } }
            }
    }

    private suspend fun flushUntilDelivered(worker: CoroutineScope, environmentId: String, generation: Int) {
        for (attempt in 0..retryDelaysMs.size) {
            try {
                controller.restore()
                if (!hasPendingDraft(environmentId)) return
                flushOnce(worker, environmentId, generation)
                if (!hasPendingDraft(environmentId)) return
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (error: Throwable) {
                errorReporter(error)
            }
            delay(retryDelaysMs.getOrNull(attempt) ?: return)
        }
    }

    private suspend fun flushOnce(worker: CoroutineScope, environmentId: String, generation: Int) {
        val access = coreClient.loadNotesEnvironmentAccess(environmentId)
        if ((access as? CoreValueResult.Success)?.value?.let { it.canWrite && it.connected && it.isServed } != true) return
        // Cancelling a write that already reached the hub would send it again on the old revision and report a
        // conflict with the phone's own text, so a started write finishes and only the next one is held back.
        withContext(NonCancellable) {
            flushNotesOutbox(coreClient, environmentId, generation) {
                worker.isActive && environmentId in notesFlushTargets(coreClient.workspace.value)
            }
        }
    }

    private fun hasPendingDraft(environmentId: String): Boolean = controller.getSnapshot().any {
        it.environmentId == environmentId && it.state == NoteOutboxState.PENDING
    }

    private data class Foreground(val visible: Boolean = false, val resumes: Int = 0, val resumed: Boolean = false) {
        fun next(state: Lifecycle.State): Foreground {
            val nowResumed = state.isAtLeast(Lifecycle.State.RESUMED)
            return Foreground(
                visible = state.isAtLeast(Lifecycle.State.STARTED),
                resumes = if (nowResumed && !resumed) resumes + 1 else resumes,
                resumed = nowResumed,
            )
        }
    }

    companion object {
        val DEFAULT_RETRY_DELAYS_MS: List<Long> = listOf(2_000L, 8_000L, 30_000L)
    }
}

/**
 * Runs a [NotesOutboxWorker] while this composable is on screen. The note screen mounts it; mounting it once at the
 * app root as well delivers drafts from every screen. Several mounts are safe because [NotesOutboxController.flush]
 * joins the running flush of an environment.
 */
@Composable
fun NotesOutboxWorkerEffect(coreClient: GoatCoreClient) {
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    val worker = remember(coreClient) { NotesOutboxWorker(coreClient) }
    LaunchedEffect(worker, lifecycle) { worker.run(lifecycle.currentStateFlow) }
}
