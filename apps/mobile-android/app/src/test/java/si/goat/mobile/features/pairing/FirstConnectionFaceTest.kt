package si.goat.mobile.features.pairing

import android.Manifest
import android.app.Application
import android.content.ClipData
import android.content.ClipboardManager
import android.content.pm.PackageManager
import android.content.res.Configuration
import android.graphics.Bitmap
import android.graphics.Canvas
import android.os.Looper
import android.view.View
import android.view.ViewGroup
import android.widget.FrameLayout
import androidx.activity.ComponentActivity
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.runtime.BroadcastFrameClock
import androidx.compose.runtime.Recomposer
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.ComposeView
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getAllSemanticsNodes
import androidx.compose.ui.semantics.getOrNull
import androidx.core.graphics.Insets
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.launch
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.bots.face.BotFaceState
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.pairing.flow.PairingRouteParams
import si.goat.mobile.features.pairing.flow.PairingRouteScreen
import si.goat.mobile.features.pairing.flow.PairingRouteUiState
import si.goat.mobile.features.pairing.flow.greeting
import si.goat.mobile.features.pairing.flow.isReachingComputer
import si.goat.mobile.features.pairing.pairing.ConnectionPhase
import si.goat.mobile.features.pairing.pairing.PairingConnectionsSnapshot
import si.goat.mobile.features.pairing.pairing.PairingHost
import si.goat.mobile.features.pairing.pairing.PenMachine
import si.goat.mobile.features.pairing.pairing.PenMachinesSnapshot
import si.goat.mobile.features.pairing.pairing.PenPairingOutcome
import si.goat.mobile.features.pairing.pairing.PenPairingRequest
import si.goat.mobile.features.pairing.pairing.PenPairingView
import si.goat.mobile.features.pairing.pairing.SavedEnvironment

/** When GOAT's face greets the person on the pairing page, and that sign in and the scan card stay on the screen. */
@OptIn(ExperimentalComposeUiApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = PHONE)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class FirstConnectionFaceTest {
    private class Host(
        environments: List<SavedEnvironment> = emptyList(),
        private val machines: CompletableDeferred<CoreValueResult<PenMachinesSnapshot>> = CompletableDeferred(found()),
    ) : PairingHost {
        override val connections = MutableStateFlow(PairingConnectionsSnapshot(loaded = true, environments = environments))
        override suspend fun listPenMachines() = machines.await()
        override suspend fun inspectPenInvite(payload: String) = "192.168.1.24:47021"
        override suspend fun runPenPairing(request: PenPairingRequest, onView: (PenPairingView) -> Unit): PenPairingOutcome {
            onView(PenPairingView.Code("482913"))
            awaitCancellation()
        }
    }

    private val clock = BroadcastFrameClock()
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Unconfined + clock)
    private val recomposer = Recomposer(scope.coroutineContext)
    private val controller = Robolectric.buildActivity(ComponentActivity::class.java)
    private lateinit var view: ComposeView
    private var nanos = 0L

    private var params by mutableStateOf(PairingRouteParams())

    /** [statusBar] and [navigationBar] are in dp, which is px here. */
    private fun open(host: PairingHost, heightFraction: Float = 1f, statusBar: Int = 0, navigationBar: Int = 0, camera: Boolean = true) {
        controller.setup()
        shadowOf(controller.get().packageManager).setSystemFeature(PackageManager.FEATURE_CAMERA_ANY, camera)
        scope.launch { recomposer.runRecomposeAndApplyChanges() }
        view = ComposeView(controller.get()).apply {
            setParentCompositionContext(recomposer)
            setContent {
                GoatNativeTheme {
                    // The app's navigation host keeps the page below the status bar.
                    Box(Modifier.fillMaxSize().windowInsetsPadding(WindowInsets.statusBars)) {
                        PairingRouteScreen(host, PenChannel.RELEASE, params, isFormSheet = heightFraction < 1f, onClose = {}, Modifier.fillMaxHeight(heightFraction))
                    }
                }
            }
        }
        controller.get().setContentView(view)
        settle()
        if (statusBar + navigationBar == 0) return
        cover(statusBar, navigationBar)
        bottomBar = navigationBar
    }

    private fun cover(statusBar: Int, navigationBar: Int, keyboard: Int = 0, eachFrame: () -> Unit = {}) {
        val insets = WindowInsetsCompat.Builder()
            .setInsets(WindowInsetsCompat.Type.statusBars(), Insets.of(0, statusBar, 0, 0))
            .setInsets(WindowInsetsCompat.Type.navigationBars(), Insets.of(0, 0, 0, navigationBar))
            .setInsets(WindowInsetsCompat.Type.ime(), Insets.of(0, 0, 0, keyboard))
            .build()
        roots(view).forEach { ViewCompat.dispatchApplyWindowInsets(it as View, insets) }
        settle(eachFrame)
    }

    private var bottomBar = 0

    private fun settle(eachFrame: () -> Unit = {}) = repeat(6) {
        nanos += 16_666_667
        Snapshot.sendApplyNotifications()
        shadowOf(Looper.getMainLooper()).idle()
        clock.sendFrame(nanos)
        shadowOf(Looper.getMainLooper()).idle()
        // A camera picture cannot be drawn into a bitmap.
        if (text("Cancel scan").isEmpty()) view.draw(Canvas(Bitmap.createBitmap(view.width, view.height, Bitmap.Config.ARGB_8888)))
        else roots(view).forEach { it.measureAndLayoutForTest() }
        eachFrame()
    }

    @After fun close() {
        if (::view.isInitialized) view.disposeComposition()
        scope.cancel()
        controller.pause().stop().destroy()
    }

    private fun roots(view: View): List<ViewRootForTest> = when (view) {
        is ViewRootForTest -> listOf(view)
        is ViewGroup -> (0 until view.childCount).flatMap { roots(view.getChildAt(it)) }
        else -> emptyList()
    }

    private fun nodes(): List<SemanticsNode> = roots(view).flatMap { it.semanticsOwner.getAllSemanticsNodes(mergingEnabled = false) }
    private fun face() = nodes().firstOrNull { it.config.getOrNull(SemanticsProperties.TestTag) == "first-connection-face" }
    private fun text(text: String) = nodes().filter { node -> node.config.getOrNull(SemanticsProperties.Text).orEmpty().any { it.text == text } }

    private fun button(label: String) =
        generateSequence(text(label).single()) { it.parent }.first { SemanticsActions.OnClick in it.config }

    private fun click(label: String) {
        checkNotNull(button(label).config[SemanticsActions.OnClick].action).invoke()
        settle()
    }

    private val SemanticsNode.end get() = positionInRoot.y + size.height

    /** A greeting of [size] dp above the title, with room to jump. Sign in and the scan card are above the bars, and the page goes on. */
    private fun assertGreets(size: Int, statusBar: Int, navigationBar: Int) {
        open(Host(), statusBar = statusBar, navigationBar = navigationBar)
        val face = checkNotNull(face()) { "no face" }
        assertEquals(size, face.size.height)
        val title = text("Pair a machine").single()
        assertTrue(face.boundsInRoot.bottom < title.boundsInRoot.top)
        val page = statusBar + 56
        assertTrue("room to jump", face.boundsInRoot.top - page >= size * .15f)
        assertTrue("the title is clear of the next card", text("Connect with Google").single().boundsInRoot.top - title.boundsInRoot.bottom >= 12)
        val fold = view.height - bottomBar
        assertTrue("sign in", button("Continue with Google").end <= fold)
        assertTrue("the whole scan card", button("Tap to scan").end <= fold)
        assertTrue("the paste button starts above the fold", button("Paste pairing link").positionInRoot.y + 12 <= fold)
        assertTrue("the page goes on", nodes().maxOf { it.end } > fold)
    }

    private fun assertKeepsTodaysPage(statusBar: Int = 0, navigationBar: Int = 0) {
        open(Host(), statusBar = statusBar, navigationBar = navigationBar)
        assertEquals(null, face())
        assertEquals(1, text("Pair a machine").size)
    }

    @Test fun aPhoneWithoutAMachineIsGreetedAboveTheTitle() = assertGreets(96, statusBar = 0, navigationBar = 0)

    // Common phones, with low bars and with a high status bar and navigation buttons. The size does not depend on the bars.
    @Test @Config(qualifiers = "w360dp-h640dp-mdpi") fun a360x640PhoneWithLowBars() = assertKeepsTodaysPage(24, 24)
    @Test @Config(qualifiers = "w360dp-h640dp-mdpi") fun a360x640PhoneWithHighBars() = assertKeepsTodaysPage(40, 48)
    @Test @Config(qualifiers = "w360dp-h780dp-mdpi") fun a360x780PhoneWithLowBars() = assertGreets(72, 24, 24)
    @Test @Config(qualifiers = "w360dp-h780dp-mdpi") fun a360x780PhoneWithHighBars() = assertGreets(72, 40, 48)
    @Test @Config(qualifiers = "w360dp-h800dp-mdpi") fun a360x800PhoneWithLowBars() = assertGreets(72, 24, 24)
    @Test @Config(qualifiers = "w360dp-h800dp-mdpi") fun a360x800PhoneWithHighBars() = assertGreets(72, 40, 48)
    @Test @Config(qualifiers = "w393dp-h851dp-mdpi") fun a393x851PhoneWithLowBars() = assertGreets(96, 24, 24)
    @Test @Config(qualifiers = "w393dp-h851dp-mdpi") fun a393x851PhoneWithHighBars() = assertGreets(96, 40, 48)
    @Test @Config(qualifiers = "w411dp-h891dp-mdpi") fun a411x891PhoneWithLowBars() = assertGreets(96, 24, 24)
    @Test @Config(qualifiers = "w411dp-h891dp-mdpi") fun a411x891PhoneWithHighBars() = assertGreets(96, 40, 48)
    @Test @Config(qualifiers = "w412dp-h915dp-mdpi") fun a412x915PhoneWithLowBars() = assertGreets(96, 24, 24)
    @Test @Config(qualifiers = "w412dp-h915dp-mdpi") fun a412x915PhoneWithHighBars() = assertGreets(96, 40, 48)

    /** Where the parts of the page are that must not move. */
    private fun places(vararg labels: String) = listOf(checkNotNull(face()).positionInRoot) + labels.map { text(it).single().positionInRoot }

    @Test @Config(qualifiers = "w360dp-h800dp-mdpi") fun theKeyboardMovesNothing() {
        open(Host(), statusBar = 24, navigationBar = 24)
        val before = places("Pair a machine", "Continue with Google", "Tap to scan")
        cover(statusBar = 24, navigationBar = 24, keyboard = 320)
        assertEquals(before, places("Pair a machine", "Continue with Google", "Tap to scan"))
    }

    @Test @Config(qualifiers = "w360dp-h800dp-mdpi") fun pairingMovesNeitherTheFaceNorTheTitle() {
        open(Host(), statusBar = 24, navigationBar = 24)
        val before = places("Pair a machine")
        controller.get().getSystemService(ClipboardManager::class.java).setPrimaryClip(ClipData.newPlainText("link", PEN_LINK))
        click("Paste pairing link")
        assertTrue("the code shows", text("Tap to scan").isEmpty() || nodes().any { "482913" in it.config.toString().filter(Char::isDigit) })
        assertEquals(before, places("Pair a machine"))
    }

    @Test @Config(qualifiers = "w360dp-h800dp-mdpi") fun aChangeOfTheNavigationBarKeepsTheFace() {
        open(Host(), statusBar = 24, navigationBar = 24)
        val before = places("Pair a machine")
        cover(statusBar = 24, navigationBar = 48) { assertEquals(before, places("Pair a machine")) }
    }

    @Test @Config(qualifiers = "w393dp-h851dp-mdpi") fun aBarThatTakesTheRoomMakesTheFaceSmaller() {
        open(Host(), statusBar = 24, navigationBar = 24)
        assertEquals(96, checkNotNull(face()).size.height)
        cover(statusBar = 24, navigationBar = 130)
        assertEquals(72, checkNotNull(face()).size.height)
        cover(statusBar = 24, navigationBar = 24)
        assertEquals(96, checkNotNull(face()).size.height)
    }

    @Test fun aCameraThatIsAlreadyAllowedDoesNotKeepTheFaceAway() {
        shadowOf(RuntimeEnvironment.getApplication() as Application).grantPermissions(Manifest.permission.CAMERA)
        open(Host(), statusBar = 24, navigationBar = 24)
        assertTrue("the camera is on", text("Cancel scan").isNotEmpty())
        val before = places("Pair a machine", "Continue with Google")
        assertEquals(96, checkNotNull(face()).size.height)
        click("Cancel scan")
        assertEquals(before, places("Pair a machine", "Continue with Google"))
        assertTrue("the whole scan card", button("Tap to scan").end <= view.height - bottomBar)
    }

    private fun pair() {
        controller.get().getSystemService(ClipboardManager::class.java).setPrimaryClip(ClipData.newPlainText("link", PEN_LINK))
        click("Paste pairing link")
    }

    /** The card counts with its height at rest. With the camera's height there would be no face here. */
    @Test @Config(qualifiers = "w393dp-h851dp-mdpi") fun theCameraDoesNotTakeTheRoomOfTheFace() {
        shadowOf(RuntimeEnvironment.getApplication() as Application).grantPermissions(Manifest.permission.CAMERA)
        open(Host(), statusBar = 40, navigationBar = 48)
        assertTrue("the camera is on", text("Cancel scan").isNotEmpty())
        assertEquals(96, checkNotNull(face()).size.height)
    }

    @Test @Config(qualifiers = "w411dp-h1200dp-mdpi") fun aPageThatOpensWithALinkGreetsThroughThePairing() {
        params = PairingRouteParams(pen = PEN_LINK)
        open(Host(), statusBar = 24, navigationBar = 24)
        val before = places("Pair a machine")
        click("Continue pairing")
        assertTrue("pairing is on", text("Continue pairing").isEmpty() && text("Cancel").isNotEmpty())
        assertEquals(before, places("Pair a machine"))
    }

    @Test @Config(qualifiers = "w393dp-h851dp-mdpi") fun aLinkThatTakesTheRoomGivesItBackWhenItIsCancelled() {
        params = PairingRouteParams(pen = PEN_LINK)
        open(Host(), statusBar = 24, navigationBar = 24)
        assertEquals(1, text("Continue pairing").size)
        assertEquals(null, face())
        click("Cancel")
        assertEquals(96, checkNotNull(face()).size.height)
    }

    @Test @Config(qualifiers = "w393dp-h851dp-mdpi") fun aLinkThatComesLaterDoesNotMoveTheFace() {
        open(Host(), statusBar = 24, navigationBar = 24)
        val before = places("Pair a machine")
        params = PairingRouteParams(pen = PEN_LINK)
        settle()
        assertEquals(1, text("Continue pairing").size)
        assertEquals(before, places("Pair a machine"))
    }

    /** Turns the window, whose size is in dp and px. */
    private fun turn(width: Int, height: Int) {
        val turned = Configuration(view.resources.configuration).apply {
            screenWidthDp = width
            screenHeightDp = height
            orientation = if (width > height) Configuration.ORIENTATION_LANDSCAPE else Configuration.ORIENTATION_PORTRAIT
        }
        view.layoutParams = FrameLayout.LayoutParams(width, height)
        view.dispatchConfigurationChanged(turned)
        settle()
        assertEquals(width to height, view.width to view.height)
    }

    private fun page() = nodes().first { SemanticsProperties.VerticalScrollAxisRange in it.config }
    private fun scrolled() = page().config[SemanticsProperties.VerticalScrollAxisRange].value()
    private fun scrollBy(px: Float) {
        checkNotNull(page().config[SemanticsActions.ScrollBy].action).invoke(0f, px)
        repeat(10) { settle() }
    }

    @Test fun aTurnedScreenStartsAtTheTopWithAWholeFace() {
        open(Host(), statusBar = 24, navigationBar = 24)
        val before = places("Pair a machine", "Continue with Google")
        pair()
        turn(891, 411)
        assertEquals("nothing jumps during pairing", 96, checkNotNull(face()).size.height)
        scrollBy(400f)
        assertTrue("the page is scrolled", scrolled() > 100)
        click("Cancel")
        assertEquals("a low window has no room", null, face())
        scrollBy(400f)
        turn(411, 891)
        assertEquals(before, places("Pair a machine", "Continue with Google"))
        assertEquals(0f, scrolled())
    }

    @Test fun aTurnDoesNotTakeThePageFromSomebodyWhoTypes() {
        open(Host(), statusBar = 24, navigationBar = 24)
        click("Advanced")
        val field = nodes().first { SemanticsActions.SetText in it.config }
        checkNotNull(field.config[SemanticsActions.RequestFocus].action).invoke()
        repeat(10) { settle() }
        assertTrue("the field is focused", nodes().any { it.config.getOrNull(SemanticsProperties.Focused) == true && SemanticsActions.SetText in it.config })
        turn(891, 411)
        scrollBy(400f)
        val place = scrolled()
        assertTrue(place > 100)
        turn(880, 411)
        assertEquals(place, scrolled())
    }

    @Test @Config(qualifiers = "w393dp-h851dp-mdpi") fun theSameScreenIsNotScrolled() {
        params = PairingRouteParams(pen = PEN_LINK)
        open(Host(), statusBar = 24, navigationBar = 24)
        scrollBy(60f)
        val place = scrolled()
        assertTrue(place > 0)
        click("Cancel")
        assertEquals("the size was chosen again", 96, checkNotNull(face()).size.height)
        assertEquals(place, scrolled())
    }

    private fun assertLinkFieldIsReady(fold: Int) {
        val field = nodes().single { SemanticsActions.SetText in it.config }
        assertEquals("the field has the cursor", true, field.config.getOrNull(SemanticsProperties.Focused))
        val top = page().positionInRoot.y
        assertTrue("the field is on the screen: ${field.positionInRoot.y} to ${field.end} in $top to $fold", field.positionInRoot.y >= top && field.end <= fold)
    }

    /** Without a camera the scan card offers to enter the link. Its field is in the closed section at the end of the page. */
    @Test @Config(qualifiers = "w360dp-h640dp-mdpi") fun enteringALinkByHandShowsItsFieldWithTheCursor() {
        open(Host(), statusBar = 24, navigationBar = 24, camera = false)
        click("Enter link manually")
        repeat(10) { settle() }
        assertLinkFieldIsReady(fold = view.height - 24)
        cover(statusBar = 24, navigationBar = 24, keyboard = 280)
        repeat(10) { settle() }
        assertLinkFieldIsReady(fold = view.height - 280)
    }

    @Test @Config(qualifiers = "w360dp-h640dp-mdpi") fun enteringALinkByHandComesBackToAnOpenField() {
        open(Host(), statusBar = 24, navigationBar = 24, camera = false)
        repeat(2) {
            click("Enter link manually")
            repeat(10) { settle() }
            assertLinkFieldIsReady(fold = view.height - 24)
            scrollBy(-4000f)
            assertEquals(0f, scrolled())
        }
        click("Enter link manually")
        repeat(10) { settle() }
        assertLinkFieldIsReady(fold = view.height - 24)
    }

    @Test @Config(qualifiers = "w393dp-h851dp-mdpi") fun enteringALinkByHandWorksBelowTheFace() {
        open(Host(), statusBar = 24, navigationBar = 24, camera = false)
        val size = checkNotNull(face()) { "no face" }.size
        click("Enter link manually")
        repeat(10) { settle() }
        assertLinkFieldIsReady(fold = view.height - 24)
        assertEquals("the face keeps its size", size, checkNotNull(face()).size)
    }

    /** A link always asks to add a machine (GoatDeepLink). */
    private val link = PairingRouteParams(pen = PEN_LINK, intent = "add-server")
    private val studio = SavedEnvironment("env-1", "Mac Studio", "https://studio.example", statusText = "Connected", phase = ConnectionPhase.CONNECTED)

    @Test fun theFirstMachineIsNotCalledAnotherOne() {
        params = link
        val host = Host()
        open(host)
        assertEquals(1, text("Pair a machine").size)
        host.connections.value = PairingConnectionsSnapshot(loaded = true, environments = listOf(studio))
        settle()
        assertEquals("it is paired now", 1, text("Pair a machine").size)
        assertEquals(0, text("Pair another machine").size)
    }

    @Test fun aLinkToAnOpenPageKeepsItsTitle() {
        open(Host())
        params = link
        settle()
        assertEquals(1, text("Continue pairing").size)
        assertEquals(1, text("Pair a machine").size)
    }

    @Test fun aSecondMachineIsCalledAnotherOne() {
        params = link
        open(Host(environments = listOf(studio)))
        assertEquals(1, text("Pair another machine").size)
    }

    @Test @Config(qualifiers = "w393dp-h851dp-mdpi") fun aScreenThatLostRoomDuringPairingHasASmallerFaceAfterwards() {
        open(Host(), statusBar = 24, navigationBar = 24)
        pair()
        cover(statusBar = 24, navigationBar = 130)
        assertEquals("nothing jumps during pairing", 96, checkNotNull(face()).size.height)
        click("Cancel")
        assertEquals(72, checkNotNull(face()).size.height)
    }

    @Test @Config(qualifiers = "w393dp-h851dp-mdpi") fun aScreenThatGotRoomDuringPairingHasAFaceAfterwards() {
        open(Host(), statusBar = 24, navigationBar = 330)
        assertEquals(null, face())
        pair()
        cover(statusBar = 24, navigationBar = 24)
        assertEquals("nothing jumps during pairing", null, face())
        click("Cancel")
        assertEquals(96, checkNotNull(face()).size.height)
    }

    @Test @Config(qualifiers = "w393dp-h851dp-mdpi") fun aRefusedCameraDoesNotStopTheFaceFromFollowingTheScreen() {
        open(Host(), statusBar = 24, navigationBar = 24)
        click("Tap to scan")
        val asked = shadowOf(controller.get()).lastRequestedPermission
        controller.get().onRequestPermissionsResult(asked.requestCode, asked.requestedPermissions, IntArray(asked.requestedPermissions.size) { PackageManager.PERMISSION_DENIED })
        settle()
        assertTrue(text("Camera access is turned off").isNotEmpty())
        assertEquals(96, checkNotNull(face()).size.height)
        cover(statusBar = 24, navigationBar = 330)
        assertEquals(null, face())
    }

    @Test fun largeTextKeepsTodaysPage() {
        RuntimeEnvironment.setFontScale(1.6f)
        assertKeepsTodaysPage()
    }

    @Test @Config(qualifiers = "w411dp-h2000dp-mdpi") fun largeTextHasNoFaceHoweverMuchRoomThereIs() {
        RuntimeEnvironment.setFontScale(1.5f)
        assertKeepsTodaysPage()
    }

    @Test fun aHalfHeightSheetKeepsTodaysPage() {
        open(Host(), heightFraction = .55f)
        assertEquals(null, face())
    }

    @Test fun aPhoneWithAMachineKeepsTodaysPage() {
        open(Host(machines = CompletableDeferred(found(PenMachine("node-1", "MacBook Pro")))))
        assertEquals(null, face())
    }

    @Test fun theFaceWaitsUntilTheSavedMachinesAreKnown() {
        val machines = CompletableDeferred<CoreValueResult<PenMachinesSnapshot>>()
        open(Host(machines = machines))
        assertEquals(null, face())
        machines.complete(CoreValueResult.Failure("not now"))
        settle()
        assertEquals("a list that failed says nothing", null, face())
    }

    @Test fun theFaceComesWhenALateListIsEmpty() {
        val machines = CompletableDeferred<CoreValueResult<PenMachinesSnapshot>>()
        open(Host(machines = machines))
        machines.complete(found())
        settle()
        assertTrue(face() != null)
    }

    @Test fun noStepOfPairingFindsTheFaceAsleep() {
        fun face(state: PairingRouteUiState, isAwake: Boolean = false, hasCelebrated: Boolean = false) = state.greeting(isAwake, hasCelebrated)
        assertEquals(BotFaceState.SLEEPING, face(PairingRouteUiState()))
        assertEquals(BotFaceState.IDLE, face(PairingRouteUiState(), isAwake = true))
        // On a near network the code comes before the greeting is over.
        assertEquals(BotFaceState.CONNECTING, face(PairingRouteUiState(penView = PenPairingView.Dialling(false))))
        assertEquals(BotFaceState.IDLE, face(PairingRouteUiState(penView = PenPairingView.Code("482913"))))
        assertEquals(BotFaceState.CONNECTING, face(PairingRouteUiState(penView = PenPairingView.Checking(0))))
        assertEquals(BotFaceState.FINISHED, face(PairingRouteUiState(penView = PenPairingView.Paired("device"))))
        assertEquals(BotFaceState.IDLE, face(PairingRouteUiState(penView = PenPairingView.Paired("device")), hasCelebrated = true))
        assertEquals(BotFaceState.IDLE, face(PairingRouteUiState(penView = PenPairingView.Refused("no"))))
    }

    @Test fun onlyTheStepsThatReachTheComputerWait() {
        val waits = listOf(PenPairingView.Dialling(false), PenPairingView.Requesting, PenPairingView.Checking(0))
        val answers = listOf(null, PenPairingView.Code("482913"), PenPairingView.Paired("device"), PenPairingView.Refused("no"))
        waits.forEach { assertTrue("$it", PairingRouteUiState(penView = it).isReachingComputer) }
        answers.forEach { assertFalse("$it", PairingRouteUiState(penView = it).isReachingComputer) }
        assertTrue(PairingRouteUiState(isSubmitting = true).isReachingComputer)
    }
}

private const val PHONE = "w411dp-h891dp-mdpi"
private const val PEN_LINK = "goat2://pair?pen=AQIDBAUGBwgJCgsMDQ4PEBESExQVFhcYGRobHB0eHyAhIiMkJSYnKCkqKywtLi8w"

private fun found(vararg machines: PenMachine): CoreValueResult<PenMachinesSnapshot> = CoreValueResult.Success(PenMachinesSnapshot(machines.toList()))
