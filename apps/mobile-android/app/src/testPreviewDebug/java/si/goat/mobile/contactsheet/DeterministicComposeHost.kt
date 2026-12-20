package si.goat.mobile.contactsheet

import androidx.activity.ComponentActivity
import androidx.compose.runtime.BroadcastFrameClock
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Recomposer
import androidx.compose.ui.platform.ComposeView
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch

/** Drives frames explicitly for headless Compose hosts, as in the shared fleet tests. */
internal class DeterministicComposeHost(activity: ComponentActivity, content: @Composable () -> Unit) {
    val clock = BroadcastFrameClock()
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Unconfined + clock)
    private val recomposer = Recomposer(scope.coroutineContext)
    init {
        scope.launch { recomposer.runRecomposeAndApplyChanges() }
        val view = ComposeView(activity)
        view.setParentCompositionContext(recomposer)
        view.setContent(content)
        activity.setContentView(view)
    }
    fun dispose() { scope.cancel() }
}

/** Installs a driven frame clock before a real activity creates its window composition. */
@OptIn(androidx.compose.ui.InternalComposeUiApi::class)
internal class DeterministicWindowRecomposer {
    val clock = BroadcastFrameClock()
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Unconfined + clock)
    private val factory = object : androidx.compose.ui.platform.WindowRecomposerFactory {
        override fun createRecomposer(windowRootView: android.view.View): Recomposer =
            Recomposer(scope.coroutineContext).also { recomposer ->
                scope.launch { recomposer.runRecomposeAndApplyChanges() }
            }
    }
    fun <T> withFrames(block: () -> T): T = try {
        androidx.compose.ui.platform.WindowRecomposerPolicy.withFactory(factory) { block() }
    } finally { scope.cancel() }
}
