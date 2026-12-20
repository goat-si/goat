package si.goat.mobile.contactsheet

import android.content.Intent
import android.view.View
import androidx.activity.compose.setContent
import androidx.compose.material3.Text
import androidx.lifecycle.ViewModelProvider
import androidx.test.core.app.ApplicationProvider
import org.robolectric.Robolectric
import si.goat.mobile.DemoLaunch
import si.goat.mobile.app.MainActivity
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.threads.newtask.NewTaskDraftState
import si.goat.mobile.features.threads.newtask.NewTaskFlowHolder
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationHost
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatThreadDraft
import si.goat.mobile.navigation.GoatThreadTarget
import si.goat.mobile.features.threads.detail.ThreadDraftStore
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.navigation.registerWorkspaceDestinations

/** The running app's registered destinations over [client], for lane A9's pass-6 UI checks. */
internal class NewTaskUiSession(val ui: ComposeWindowDriver, client: GoatCoreClient, dark: Boolean = false) {
    private val controller = Robolectric.buildActivity(
        MainActivity::class.java,
        Intent(ApplicationProvider.getApplicationContext(), MainActivity::class.java).putExtra(DemoLaunch.EXTRA_DEMO, true),
    ).setup()
    val activity: MainActivity = controller.get()
    val threadDrafts = ThreadDraftStore()
    val nav = GoatNavigator(
        GoatNavigationState(),
        GoatDestinationRegistry().apply { registerWorkspaceDestinations(client, threadDrafts, isPreviewDemoActive = true) { null } },
    )

    init {
        activity.setContent {
            GoatNativeTheme(darkTheme = dark, dynamicColor = false) { GoatNavigationHost(nav) { Text("Workspace body") } }
        }
        ui.settle()
    }

    val store get() = ViewModelProvider(activity)[NewTaskFlowHolder::class.java].store

    /** The draft route on top, or the nearest one below it. */
    fun draft(): GoatThreadDraft = nav.stack.asReversed().firstNotNullOf { ((it.route as? GoatRoute.Thread)?.target as? GoatThreadTarget.Draft)?.draft }

    fun draftState(): NewTaskDraftState = store.get(draft().requestId)

    fun edit(transform: (NewTaskDraftState) -> NewTaskDraftState) {
        store.update(draft().requestId, transform)
        ui.settle()
    }

    fun back() {
        activity.onBackPressedDispatcher.onBackPressed()
        ui.settle()
    }

    fun close() {
        controller.pause().stop().destroy()
        removeAllWindows(ui)
    }
}

internal fun removeAllWindows(ui: ComposeWindowDriver) {
    val globalClass = Class.forName("android.view.WindowManagerGlobal")
    val global = globalClass.getMethod("getInstance").invoke(null)
    val remove = globalClass.getMethod("removeView", View::class.java, Boolean::class.javaPrimitiveType)
    ui.rootViews().forEach { remove.invoke(global, it, true) }
}
