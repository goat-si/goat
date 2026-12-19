package si.goat.mobile.features.newtask

import android.content.Context
import android.content.ContextWrapper
import androidx.activity.ComponentActivity
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.platform.LocalContext
import androidx.lifecycle.ViewModel
import androidx.lifecycle.ViewModelProvider
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatThreadDraft

/** Keeps the drafts across activity recreation (rotation, dark mode), like RN's flow provider above the stack. */
class NewTaskFlowHolder : ViewModel() {
    val store = NewTaskFlowStore()
}

private tailrec fun Context.componentActivity(): ComponentActivity? = when (this) {
    is ComponentActivity -> this
    is ContextWrapper -> baseContext.componentActivity()
    else -> null
}

/** The activity's draft store; a context without an activity (previews) gets one of its own. */
@Composable
fun rememberNewTaskFlowStore(): NewTaskFlowStore {
    val activity = LocalContext.current.componentActivity()
    return remember(activity) {
        activity?.let { ViewModelProvider(it)[NewTaskFlowHolder::class.java].store } ?: NewTaskFlowStore()
    }
}

/**
 * The new-task routes lane A9 owns: NewTaskProject, NewTaskEnvironment and NewTaskBranch (Stack.tsx:825-839).
 * The draft itself is the Thread route with draft params; [NewTaskDraftDestination] draws it.
 */
fun GoatDestinationRegistry.registerNewTaskDestinations(coreClient: GoatCoreClient) {
    register(GoatRouteName.NewTaskProject) { route ->
        NewTaskProjectScreen(route as GoatRoute.NewTaskProject, coreClient, rememberNewTaskFlowStore())
    }
    register(GoatRouteName.NewTaskEnvironment) { NewTaskEnvironmentScreen(coreClient, rememberNewTaskFlowStore()) }
    register(GoatRouteName.NewTaskBranch) { NewTaskBranchScreen(coreClient, rememberNewTaskFlowStore()) }
}

/** RN `Thread` with `{ draft }` params (AdaptiveWorkspaceLayout.tsx:547-566). */
@Composable
fun NewTaskDraftDestination(draft: GoatThreadDraft, coreClient: GoatCoreClient, isPreviewDemoActive: Boolean) {
    NewTaskDraftScreen(draft, coreClient, rememberNewTaskFlowStore(), isPreviewDemoActive)
}
