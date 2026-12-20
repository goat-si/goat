package si.goat.mobile.features.newtask

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.NewTaskBranch
import si.goat.mobile.core.models.NewTaskBranchPage
import si.goat.mobile.core.models.NewTaskCatalog
import si.goat.mobile.core.models.NewTaskModelCatalog
import si.goat.mobile.core.models.NewTaskStartRequest
import si.goat.mobile.core.models.NewTaskStarted
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.features.threads.newtask.startNewTask

/**
 * The preview client with host calls the test can hold: a held model load waits until [releaseModels], and
 * every call is counted, so a test can prove a request was or was not made.
 */
internal class DelayedNewTaskClient(
    private val base: PreviewGoatCoreClient = PreviewGoatCoreClient(),
) : GoatCoreClient by base {
    var holdModels = false
    var holdCheckout = false
    var holdStart = false
    var modelRequests = 0
    var checkoutRequests = 0
    var startRequests = mutableListOf<NewTaskStartRequest>()
    /** Set to show the screens another catalog (a machine without operate rights, a pending one). */
    var catalogOverride: MutableStateFlow<NewTaskCatalog>? = null
    /** Set to make every branch load fail with this message. */
    var branchFailure: String? = null
    private var pendingModels = CompletableDeferred<Unit>()
    private var pendingCheckout = CompletableDeferred<Unit>()
    private var pendingStart = CompletableDeferred<Unit>()

    override val newTaskCatalog: StateFlow<NewTaskCatalog> get() = catalogOverride ?: base.newTaskCatalog

    /** Starts [catalogOverride] from the preview catalog changed by [edit]. */
    fun editCatalog(edit: (NewTaskCatalog) -> NewTaskCatalog) {
        catalogOverride = MutableStateFlow(edit(base.newTaskCatalog.value))
    }

    override suspend fun loadNewTaskBranches(environmentId: String, projectId: String, query: String, cursor: String?): CoreValueResult<NewTaskBranchPage> =
        branchFailure?.let { CoreValueResult.Failure(it) } ?: base.loadNewTaskBranches(environmentId, projectId, query, cursor)

    val reconnects = mutableListOf<String>()

    override suspend fun reconnectNewTaskEnvironment(environmentId: String): si.goat.mobile.core.auth.CoreActionResult {
        reconnects += environmentId
        return si.goat.mobile.core.auth.CoreActionResult.Accepted
    }

    fun releaseModels() {
        pendingModels.complete(Unit)
        pendingModels = CompletableDeferred()
    }

    fun releaseCheckout() {
        pendingCheckout.complete(Unit)
        pendingCheckout = CompletableDeferred()
    }

    fun releaseStart() {
        pendingStart.complete(Unit)
        pendingStart = CompletableDeferred()
    }

    override suspend fun checkoutNewTaskBranch(environmentId: String, projectId: String, branch: String): CoreValueResult<NewTaskBranch> {
        checkoutRequests++
        if (holdCheckout) pendingCheckout.await()
        return base.checkoutNewTaskBranch(environmentId, projectId, branch)
    }

    override suspend fun loadNewTaskModels(environmentId: String, projectId: String): CoreValueResult<NewTaskModelCatalog> {
        modelRequests++
        if (holdModels) pendingModels.await()
        return base.loadNewTaskModels(environmentId, projectId)
    }

    override suspend fun startNewTask(request: NewTaskStartRequest): CoreValueResult<NewTaskStarted> {
        startRequests += request
        if (holdStart) pendingStart.await()
        return base.startNewTask(request)
    }
}
