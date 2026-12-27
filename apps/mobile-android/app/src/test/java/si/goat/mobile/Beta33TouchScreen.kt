package si.goat.mobile

import android.content.ClipboardManager
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.view.ActionMode
import android.view.InputDevice
import android.view.MotionEvent
import android.view.View
import android.view.ViewGroup
import android.view.Window
import android.view.inspector.WindowInspector
import android.widget.Magnifier
import androidx.activity.ComponentActivity
import androidx.compose.runtime.BroadcastFrameClock
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.Recomposer
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.platform.ComposeView
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getAllSemanticsNodes
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.text.TextLayoutResult
import androidx.test.platform.app.InstrumentationRegistry
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Job
import kotlinx.coroutines.android.asCoroutineDispatcher
import kotlinx.coroutines.launch
import org.robolectric.Robolectric
import org.robolectric.annotation.Implementation
import org.robolectric.annotation.Implements
import org.robolectric.shadows.ShadowLooper
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.richcontent.ProvideRichContent
import si.goat.mobile.features.richcontent.RichContentScope
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.preview.PreviewGoatCoreClient

/**
 * A screen under a real finger: touches go through the window as motion events, time passes only here, and what the system shows for
 * selected words (its two handles and its floating toolbar) can be read.
 */
@OptIn(ExperimentalComposeUiApi::class)
internal class Beta33TouchScreen(onOpenWebLink: (String) -> Boolean = { true }, content: @Composable () -> Unit) {
    init { InstrumentationRegistry.getInstrumentation().setInTouchMode(true) }

    private val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
    val activity: ComponentActivity = controller.get()
    private val clock = BroadcastFrameClock()
    private val job = Job()
    private val scope = CoroutineScope(job + Handler(Looper.getMainLooper()).asCoroutineDispatcher() + clock)
    private val recomposer = Recomposer(scope.coroutineContext)
    private var nanos = 0L
    private var toolbar: ActionMode? = null
    private var downAt = 0L
    private var finger = Offset.Zero
    val density: Float get() = activity.resources.displayMetrics.density

    init {
        val window = activity.window
        val own = window.callback
        window.callback = object : Window.Callback by own {
            override fun onActionModeStarted(mode: ActionMode?) { toolbar = mode; own.onActionModeStarted(mode) }
            override fun onActionModeFinished(mode: ActionMode?) { if (toolbar === mode) toolbar = null; own.onActionModeFinished(mode) }
        }
        scope.launch(start = CoroutineStart.UNDISPATCHED) { recomposer.runRecomposeAndApplyChanges() }
        val navigator = GoatNavigator(GoatNavigationState(), GoatDestinationRegistry())
        activity.setContentView(
            ComposeView(activity).apply {
                setParentCompositionContext(recomposer)
                setContent {
                    GoatNativeTheme(darkTheme = false) {
                        CompositionLocalProvider(LocalGoatNavigator provides navigator) {
                            ProvideRichContent(RichContentScope(PreviewGoatCoreClient(), "env", "thread", "Mac", onOpenWebLink = onOpenWebLink)) { content() }
                        }
                    }
                }
            },
        )
        settle()
    }

    fun settle(frames: Int = 8) = repeat(frames) {
        Snapshot.sendApplyNotifications()
        nanos += 16_000_000L
        clock.sendFrame(nanos)
        ShadowLooper.idleMainLooper(16, TimeUnit.MILLISECONDS)
        nodes()
    }

    /**
     * The toolbar and the menus fade in the system's own frames. A frame that is still waited for when the test ends never comes, and then
     * no later screen in this process gets one either. So everything is closed and played to its end first.
     */
    fun close() {
        toolbar?.finish()
        settle()
        recomposer.cancel()
        job.cancel()
        controller.pause().stop().destroy()
        ShadowLooper.idleMainLooper(2, TimeUnit.SECONDS)
    }

    // ---- What is on screen ----

    private fun nodes(): List<SemanticsNode> {
        val owners = mutableListOf<ViewRootForTest>()
        fun walk(view: View) {
            if (view is ViewRootForTest) owners += view
            if (view is ViewGroup) for (i in 0 until view.childCount) walk(view.getChildAt(i))
        }
        WindowInspector.getGlobalWindowViews().forEach(::walk)
        return owners.flatMap { it.measureAndLayoutForTest(); it.semanticsOwner.getAllSemanticsNodes(mergingEnabled = false) }
    }

    private fun SemanticsNode.words() = config.getOrNull(SemanticsProperties.Text).orEmpty().map { it.text }
    private fun SemanticsNode.shows(label: String) = label in words() || label in config.getOrNull(SemanticsProperties.ContentDescription).orEmpty()

    fun texts(): List<String> = nodes().flatMap { it.words() }
    fun descriptions(): List<String> = nodes().flatMap { it.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty() }
    fun has(label: String) = nodes().any { it.shows(label) }
    fun count(label: String) = nodes().count { it.shows(label) }

    /** The handles the system draws at both ends of a selection. */
    fun handles(): Int = nodes().count { node -> node.config.any { (key, _) -> key.name == "SelectionHandleInfo" } }

    private fun control(label: String): SemanticsNode = nodes().filter { it.shows(label) }.firstNotNullOfOrNull { node ->
        generateSequence(node) { it.parent }.firstOrNull { it.config.getOrNull(SemanticsActions.OnClick) != null }
    } ?: error("nothing to tap for $label in ${texts()}")

    fun click(label: String) {
        control(label).config[SemanticsActions.OnClick].action!!.invoke()
        settle()
    }

    /** The actions TalkBack offers on the node that holds the words [text]: its own or those of the nearest node above it that has some. */
    fun spokenActions(text: String): List<String> = spokenActionsOf(text).map { it.label }

    fun speakAction(text: String, label: String) {
        checkNotNull(spokenActionsOf(text).firstOrNull { it.label == label }) { "no $label on $text" }.action()
        settle()
    }

    private fun spokenActionsOf(text: String) = nodes().first { node -> node.words().any { text in it } }.let { node ->
        generateSequence(node) { it.parent }.firstNotNullOfOrNull { it.config.getOrNull(SemanticsActions.CustomActions) }.orEmpty()
    }

    /** What a finger can hit around the control [label], in dp. */
    fun touchSizeOf(label: String): Pair<Float, Float> = control(label).touchBoundsInRoot.let { it.width / density to it.height / density }

    fun boundsOf(label: String): Rect = nodes().first { it.shows(label) }.boundsInWindow.let {
        Rect(it.left / density, it.top / density, it.right / density, it.bottom / density)
    }

    /** The letters of [text] that are drawn before its ellipsis. */
    fun drawnLetters(text: String): Int {
        val node = nodes().first { text in it.words() && it.layoutInfo.isPlaced }
        val layout = mutableListOf<TextLayoutResult>().also { node.config[SemanticsActions.GetTextLayoutResult].action!!.invoke(it) }.single()
        return layout.getLineEnd(0, visibleEnd = true)
    }

    /** The middle of [word] in the text that has it, in pixels of the window. */
    fun placeOf(word: String): Offset {
        val node = nodes().first { node -> node.words().any { word in it } && node.config.getOrNull(SemanticsActions.GetTextLayoutResult) != null }
        val layout = mutableListOf<TextLayoutResult>().also { node.config[SemanticsActions.GetTextLayoutResult].action!!.invoke(it) }.single()
        val start = layout.layoutInput.text.text.indexOf(word)
        return node.positionInWindow + layout.getBoundingBox(start + word.length / 2).center
    }

    // ---- The finger ----

    private fun send(action: Int, at: Offset) {
        val now = SystemClock.uptimeMillis()
        if (action == MotionEvent.ACTION_DOWN) downAt = now
        val event = MotionEvent.obtain(downAt, now, action, at.x, at.y, 0).apply { source = InputDevice.SOURCE_TOUCHSCREEN }
        activity.window.decorView.dispatchTouchEvent(event)
        event.recycle()
        finger = at
        settle(1)
    }

    fun down(at: Offset) = send(MotionEvent.ACTION_DOWN, at)
    fun up() { send(MotionEvent.ACTION_UP, finger); settle() }

    /** Moves in steps, as a finger does. */
    fun moveTo(to: Offset, steps: Int = 8) {
        val from = finger
        for (step in 1..steps) send(MotionEvent.ACTION_MOVE, from + (to - from) * (step / steps.toFloat()))
    }

    fun tap(at: Offset) { down(at); settle(2); up() }

    /** Longer than the system waits for a long press. */
    fun hold() { settle(45) }

    fun longPress(at: Offset) { down(at); hold(); up() }

    // ---- The system's toolbar over selected words ----

    fun toolbarItems(): List<String> = toolbar?.menu?.let { menu -> (0 until menu.size()).map { menu.getItem(it).title.toString() } }.orEmpty()

    fun toolbarClick(title: String) {
        val menu = checkNotNull(toolbar) { "no toolbar over the selection, on screen: ${texts()}" }.menu
        val item = (0 until menu.size()).map(menu::getItem).firstOrNull { it.title.toString() == title } ?: error("no $title in ${toolbarItems()}")
        check(menu.performIdentifierAction(item.itemId, 0)) { "$title did nothing" }
        settle()
    }

    fun clipboard(): String? = activity.getSystemService(ClipboardManager::class.java).primaryClip?.getItemAt(0)?.text?.toString()
}

/** The loupe over a selection draws on a surface, which the JVM does not have. */
@Implements(Magnifier::class)
internal class Beta33NoMagnifier {
    @Implementation
    fun show(sourceCenterX: Float, sourceCenterY: Float) = Unit

    @Implementation
    fun show(sourceCenterX: Float, sourceCenterY: Float, magnifierCenterX: Float, magnifierCenterY: Float) = Unit

    @Implementation
    fun update() = Unit

    @Implementation
    fun dismiss() = Unit
}
