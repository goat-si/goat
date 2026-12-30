package si.goat.mobile.features.threads.detail

import android.content.res.Resources
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.remember
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.lifecycle.ViewModel
import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.viewmodel.compose.LocalViewModelStoreOwner
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.threads.attach.resolve
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.LocalGoatEntryKey

/** Replaces the background worker on which a thread screen builds its rows, for a caller that needs them at once. */
internal val LocalThreadProjectionDispatcher = staticCompositionLocalOf<CoroutineDispatcher?> { null }

@OptIn(ExperimentalCoroutinesApi::class)
private fun threadProjectionWorker(): CoroutineDispatcher = Dispatchers.Default.limitedParallelism(1)

/** What one open thread keeps while another page covers it: its state, its open folds and where it was scrolled to. */
internal class ThreadScreenSession(
    val coreClient: GoatCoreClient,
    val threadKey: String,
    draftStore: ThreadDraftStore?,
    @Volatile var resources: Resources,
    val projectionDispatcher: CoroutineDispatcher = threadProjectionWorker(),
) {
    val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    val viewModel = ThreadViewModel(
        threadId = threadKey,
        coreClient = coreClient,
        scope = scope,
        draftStore = draftStore,
        resolveComposerText = { it.resolve(resources) },
        includeLegacyPresentationRows = false,
        projectionDispatcher = projectionDispatcher,
    )
    val feedController = ThreadFeedController(
        threadId = threadKey,
        coreClient = coreClient,
        scope = scope,
        resolveComposerText = { it.resolve(resources) },
        projectionDispatcher = projectionDispatcher,
    )
    val feedAnchor = ThreadFeedAnchor()
    private var scrollIndex = 0
    private var scrollOffset = 0

    private var linkedPromptRoute: GoatRoute? = null

    /** True the first time for each opened link. The route stays on the stack after its prompt was used. */
    fun takeLinkedPrompt(route: GoatRoute.Thread): Boolean = (route !== linkedPromptRoute).also { linkedPromptRoute = route }

    fun newListState() = LazyListState(scrollIndex, scrollOffset)

    fun saveScroll(state: LazyListState) {
        feedAnchor.leave(state)
        scrollIndex = state.firstVisibleItemIndex
        scrollOffset = state.firstVisibleItemScrollOffset
    }

    fun close() = scope.cancel()
}

/** Lives as long as the thread's entry on the navigation stack, longer than its composition. */
internal class ThreadScreenSessionHolder : ViewModel() {
    private var session: ThreadScreenSession? = null

    fun session(client: GoatCoreClient, threadKey: String, create: () -> ThreadScreenSession): ThreadScreenSession {
        session?.takeIf { it.coreClient === client && it.threadKey == threadKey }?.let { return it }
        session?.close()
        return create().also { session = it }
    }

    override fun onCleared() {
        session?.close()
        session = null
    }
}

/**
 * The thread's session. On the navigation stack it survives a page pushed on top (review, files, an artifact); in the
 * workspace pane the thread stays composed under other pages, so it lives and ends with the composition.
 */
@Composable
internal fun rememberThreadScreenSession(
    coreClient: GoatCoreClient,
    threadKey: String,
    draftStore: ThreadDraftStore?,
    resources: Resources,
): ThreadScreenSession {
    val owner = LocalViewModelStoreOwner.current.takeIf { LocalGoatEntryKey.current != null }
    val projection = LocalThreadProjectionDispatcher.current
    val session = remember(owner, coreClient, threadKey, draftStore) {
        val create = { ThreadScreenSession(coreClient, threadKey, draftStore, resources, projection ?: threadProjectionWorker()) }
        if (owner == null) create()
        else ViewModelProvider(owner, ViewModelProvider.NewInstanceFactory())[ThreadScreenSessionHolder::class.java]
            .session(coreClient, threadKey, create)
    }
    SideEffect { session.resources = resources }
    DisposableEffect(session, owner) {
        onDispose { if (owner == null) session.close() }
    }
    return session
}

/** The feed's scroll state, back where the person left it. */
@Composable
internal fun rememberThreadListState(session: ThreadScreenSession): LazyListState {
    val state = remember(session) { session.newListState() }
    DisposableEffect(session, state) { onDispose { session.saveScroll(state) } }
    return state
}
