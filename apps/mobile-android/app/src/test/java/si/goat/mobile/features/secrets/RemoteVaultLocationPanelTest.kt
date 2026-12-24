package si.goat.mobile.features.secrets

import android.graphics.Bitmap
import android.graphics.Canvas
import android.os.Handler
import android.os.Looper
import android.view.View
import android.view.ViewGroup
import androidx.activity.ComponentActivity
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.Surface
import androidx.compose.runtime.BroadcastFrameClock
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Recomposer
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.ComposeView
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.unit.dp
import java.io.File
import java.time.Duration
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.android.asCoroutineDispatcher
import kotlinx.coroutines.launch
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.sheet

/** The banner on a real window. REMOTE_VAULT_RENDER_DIR=<folder> writes it as PNGs. */
@OptIn(ExperimentalComposeUiApi::class)
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = [34], qualifiers = "en-rUS-w411dp-h960dp-xhdpi")
class RemoteVaultLocationPanelTest {
    private val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup().visible()
    private val activity: ComponentActivity = controller.get()

    // A recomposer of its own, as in Beta25SettingsScreensTest.
    private val frames = BroadcastFrameClock()
    private val uiContext = Handler(Looper.getMainLooper()).asCoroutineDispatcher() + frames
    private val recomposer = Recomposer(uiContext)
    private val recomposing = CoroutineScope(uiContext).launch(start = CoroutineStart.UNDISPATCHED) { recomposer.runRecomposeAndApplyChanges() }
    private var frameNanos = 0L

    private val item = RemoteVaultItem("sec_1", "npm release", "https://www.npmjs.com", "node-a", "Mac Studio")
    private val used = mutableListOf<RemoteVaultAction>()

    @After
    fun tearDown() {
        activity.setContentView(View(activity))
        recomposer.cancel()
        recomposing.cancel()
        controller.pause().stop().destroy()
        shadowOf(Looper.getMainLooper()).idle()
    }

    private fun show(dark: Boolean = false, content: @Composable () -> Unit) {
        val view = ComposeView(activity)
        view.setParentCompositionContext(recomposer)
        view.setContent {
            GoatNativeTheme(darkTheme = dark) {
                Surface(Modifier.fillMaxSize(), color = GoatTheme.colors.sheet) {
                    Column(Modifier.padding(20.dp), verticalArrangement = Arrangement.spacedBy(20.dp)) { content() }
                }
            }
        }
        activity.setContentView(view)
        idle()
    }

    private fun idle() = repeat(20) {
        Snapshot.sendApplyNotifications()
        shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(50))
        frameNanos += 50_000_000L
        frames.sendFrame(frameNanos)
        roots().forEach { it.measureAndLayoutForTest() }
        shadowOf(Looper.getMainLooper()).idle()
    }

    private fun roots(): List<ViewRootForTest> {
        val roots = mutableListOf<ViewRootForTest>()
        fun walk(view: View) {
            if (view is ViewRootForTest) roots += view
            if (view is ViewGroup) for (i in 0 until view.childCount) walk(view.getChildAt(i))
        }
        walk(activity.window.decorView)
        return roots
    }

    private fun nodes(): List<SemanticsNode> {
        fun all(node: SemanticsNode): List<SemanticsNode> = listOf(node) + node.children.flatMap(::all)
        return roots().flatMap { all(it.semanticsOwner.unmergedRootSemanticsNode) }
    }

    private fun words(node: SemanticsNode) = node.config.getOrNull(SemanticsProperties.Text).orEmpty().map { it.text }
    private fun allWords() = nodes().flatMap(::words)

    private fun click(text: String) {
        val control = nodes().filter { text in words(it) }.firstNotNullOf { found ->
            generateSequence(found) { it.parent }.firstOrNull { it.config.getOrNull(SemanticsActions.OnClick) != null }
        }
        control.config[SemanticsActions.OnClick].action?.invoke()
        idle()
    }

    private fun save(name: String) {
        val dir = System.getenv("REMOTE_VAULT_RENDER_DIR") ?: return
        val decor = activity.window.decorView
        val bitmap = Bitmap.createBitmap(decor.width, decor.height, Bitmap.Config.ARGB_8888)
        decor.draw(Canvas(bitmap))
        File(dir).mkdirs()
        File(dir, "$name.png").outputStream().use { bitmap.compress(Bitmap.CompressFormat.PNG, 100, it) }
    }

    @Composable
    private fun Panel(maySend: Boolean = true, answer: RemoteVaultFailure? = null) =
        RemoteVaultLocationPanel(listOf(item), "Linux B", maySend, enabled = true) { _, action ->
            used += action
            answer
        }

    @Test
    fun saysWhereItIsAndOffersThreeWays() {
        show { Panel() }
        val shown = allWords()
        for (text in listOf("Saved on Mac Studio. This task is running on Linux B.", "Run on Mac Studio", "Send once from Mac Studio", "Enter it here")) {
            assertTrue("'$text' is not in $shown", text in shown)
        }
        click("Enter it here")
        assertEquals(emptyList<String>(), allWords())
        assertTrue(used.isEmpty())
    }

    @Test
    fun aLoginCannotBeSent() {
        show { Panel(maySend = false) }
        assertFalse("Send once from Mac Studio" in allWords())
        click("Run on Mac Studio")
        assertEquals(listOf(RemoteVaultAction.RUN_THERE), used)
        assertEquals(listOf("The agent was told to run this step on Mac Studio."), allWords())
    }

    @Test
    fun aRefusalKeepsTheOtherWaysOpen() {
        show { Panel(answer = RemoteVaultFailure.APPROVE_THERE) }
        click("Send once from Mac Studio")
        assertEquals(listOf(RemoteVaultAction.SEND_ONCE), used)
        assertTrue(allWords().any { it.startsWith("Open this request in the GOAT window on Mac Studio") })
        assertTrue("Run on Mac Studio" in allWords())
    }

    private fun render(suffix: String) {
        for (dark in listOf(false, true)) {
            show(dark) {
                Panel()
                Panel(maySend = false)
            }
            save("remote-vault-$suffix-${if (dark) "dark" else "light"}")
        }
    }

    @Test
    fun rendersInEnglish() = render("en")

    @Test
    @Config(qualifiers = "ko-rKR-w411dp-h960dp-xhdpi")
    fun rendersInKorean() {
        render("ko")
        assertTrue("이 항목은 Mac Studio에 저장돼 있어요. 지금 작업은 Linux B에서 하고 있어요." in allWords())
    }
}
