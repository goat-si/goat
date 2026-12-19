package si.goat.mobile.features.newtask

import android.app.Application
import android.content.Context
import android.content.ContextWrapper
import androidx.activity.ComponentActivity
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.platform.LocalContext
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.viewModelScope
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatThreadDraft
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.ui.features.thread.ThreadDraftStore

/**
 * Keeps the drafts and their host work across activity recreation (rotation, dark mode) and while a picker
 * covers the draft, like RN's flow provider above the stack: loads, checkouts and sends run in this scope,
 * not in a screen's composition.
 */
class NewTaskFlowHolder(application: Application) : AndroidViewModel(application) {
    /** Drafts are saved in app-private preferences and restored on the next launch (review finding 2). */
    val store = NewTaskFlowStore(
        SharedPreferencesNewTaskDraftPersistence(application.getSharedPreferences(DRAFTS_FILE, Context.MODE_PRIVATE)),
    )
    private val controllers = HashMap<GoatCoreClient, NewTaskDraftController>()

    fun controller(coreClient: GoatCoreClient): NewTaskDraftController =
        controllers.getOrPut(coreClient) { NewTaskDraftController(coreClient, store, viewModelScope) }

    private companion object {
        const val DRAFTS_FILE = "goat_new_task_drafts"
    }
}

/** The draft store and the controller that does its host work. */
class NewTaskFlow(val store: NewTaskFlowStore, val controller: NewTaskDraftController)

private tailrec fun Context.componentActivity(): ComponentActivity? = when (this) {
    is ComponentActivity -> this
    is ContextWrapper -> baseContext.componentActivity()
    else -> null
}

/** The activity's draft flow; a context without an activity (previews) gets one of its own for the composition. */
@Composable
fun rememberNewTaskFlow(coreClient: GoatCoreClient): NewTaskFlow {
    val activity = LocalContext.current.componentActivity()
    val scope = androidx.compose.runtime.rememberCoroutineScope()
    return remember(activity, coreClient) {
        val holder = activity?.let { ViewModelProvider(it)[NewTaskFlowHolder::class.java] }
        if (holder != null) {
            NewTaskFlow(holder.store, holder.controller(coreClient))
        } else {
            val store = NewTaskFlowStore()
            NewTaskFlow(store, NewTaskDraftController(coreClient, store, scope))
        }
    }
}

/**
 * The new-task routes lane A9 owns: NewTaskProject, NewTaskEnvironment, NewTaskBranch (Stack.tsx:825-839) and the
 * draft's NewTaskThreadSettings and NewTaskModelPicker (Stack.tsx:884-892).
 * The draft itself is the Thread route with draft params; [NewTaskDraftDestination] draws it.
 */
fun GoatDestinationRegistry.registerNewTaskDestinations(coreClient: GoatCoreClient, threadDrafts: ThreadDraftStore) {
    register(GoatRouteName.NewTaskProject) { route ->
        NewTaskProjectScreen(route as GoatRoute.NewTaskProject, coreClient, rememberNewTaskFlow(coreClient).store, threadDrafts)
    }
    register(GoatRouteName.NewTaskEnvironment) { NewTaskEnvironmentScreen(coreClient, rememberNewTaskFlow(coreClient)) }
    register(GoatRouteName.NewTaskBranch) { NewTaskBranchScreen(coreClient, rememberNewTaskFlow(coreClient)) }
    register(GoatRouteName.NewTaskThreadSettings) { NewTaskThreadSettingsScreen(rememberNewTaskFlow(coreClient)) }
    register(GoatRouteName.NewTaskModelPicker) { NewTaskModelPickerScreen(rememberNewTaskFlow(coreClient)) }
}

/**
 * RN `Thread` with `{ draft }` params (AdaptiveWorkspaceLayout.tsx:547-566). A split window's detail pane passes
 * [onThreadStarted] to show the started thread in the pane; by default it opens as the workspace detail.
 */
@Composable
fun NewTaskDraftDestination(draft: GoatThreadDraft, coreClient: GoatCoreClient, onThreadStarted: ((GoatThreadRef) -> Unit)? = null) {
    NewTaskDraftScreen(draft, coreClient, rememberNewTaskFlow(coreClient), onThreadStarted)
}
