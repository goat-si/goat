package si.goat.mobile

import android.app.Application
import android.content.Intent
import android.net.Uri
import android.os.Looper
import androidx.compose.material3.Text
import androidx.compose.runtime.CompositionLocalProvider
import androidx.test.core.app.ApplicationProvider
import java.io.File
import kotlinx.coroutines.flow.MutableStateFlow
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.app.GoatNativeApplication
import si.goat.mobile.app.MainActivity
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.demo.DemoModeHost
import si.goat.mobile.features.demo.DemoModeSession
import si.goat.mobile.features.demo.LocalDemoModeEntry
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.pairing.flow.FirstConnectionDemoAction
import si.goat.mobile.features.pairing.flow.PairingRouteParams
import si.goat.mobile.features.pairing.flow.PairingRouteScreen
import si.goat.mobile.features.pairing.flow.PairingRouteUiState
import si.goat.mobile.features.pairing.pairing.AccountSessionSnapshot
import si.goat.mobile.features.pairing.pairing.AccountSessionStatus
import si.goat.mobile.features.pairing.pairing.PairingConnectionsSnapshot
import si.goat.mobile.features.pairing.pairing.PairingHost
import si.goat.mobile.features.pairing.pairing.PenMachinesSnapshot
import si.goat.mobile.navigation.WorkspaceTab

/** AND-B33-L5: someone without a computer, such as a reviewer of the store, looks around in samples and leaves no trace. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], application = Application::class, qualifiers = "w411dp-h891dp-mdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class Beta33DemoModeTest {
    private fun saved(): Map<String, String> {
        val root = File(ApplicationProvider.getApplicationContext<Application>().applicationInfo.dataDir)
        return root.walkTopDown().filter { it.isFile }.associate { it.path to it.readBytes().toList().hashCode().toString() }
    }

    private fun page(isFirst: Boolean? = true) = PairingRouteUiState(isFirstConnection = isFirst)

    @Test fun enterBrowseAndLeave() {
        val session = DemoModeSession()
        val screen = Beta25TestScreen { GoatNativeTheme { DemoModeHost(session) { FirstConnectionDemoAction(page()) } } }
        try {
            with(screen) {
                val before = saved()
                click("Explore demo")
                assertTrue("${texts()}", has("Demo mode · Pair your computer") && has("GOAT") && has("Release bot"))
                assertFalse("the app is not drawn behind it", has("Explore demo"))
                save("demo-bots")

                click("GOAT")
                assertTrue("${texts()}", has("What should I look at first today?"))
                type("Hello there")
                click("Send")
                assertTrue("${texts()}", has("Hello there") && texts().any { "No AI runs in this demo" in it })
                assertFalse("nothing to send", isEnabled("Send"))
                save("demo-chat")
                click("Back")

                click("Threads")
                click("Fix sign-in on small screens")
                assertTrue("${texts()}", has("npm test") && has("Allow once"))
                save("demo-thread")
                click("Allow once")
                assertTrue("${texts()}", has("All 36 tests passed.") && !has("Allow once"))
                click("Back")

                click("Inbox, 1 waiting")
                assertFalse("the test run was answered in its thread", has("Allow once"))
                assertFalse("a question needs an answer first", isEnabled("Submit answers"))
                save("demo-inbox")
                click("Account menu")
                click("Tell me when a bot needs me")
                click("Back")
                assertFalse("the switch hides the dot", has("Inbox, 1 waiting"))
                click("White")
                click("Submit answers")
                assertTrue("${texts()}", has("All done"))

                click("Library")
                click("How I like to work")
                assertTrue("${texts()}", texts().any { "Short answers first" in it })
                click("Back")
                save("demo-library")

                click("Account menu")
                assertTrue("${texts()}", has("Sample computer") && has("Claude"))
                save("demo-settings")

                click("Exit demo")
                assertNull(session.state.value)
                assertTrue("back where it began: ${texts()}", has("Explore demo") && !has("Demo mode · Pair your computer"))
                assertEquals("nothing was saved", before, saved())

                click("Explore demo")
                assertTrue("a new demo starts over", has("Release bot"))
                assertEquals(2, session.state.value?.waitingCount)
                click("Demo mode · Pair your computer")
                assertNull(session.state.value)
            }
        } finally { screen.close() }
    }

    private class NoComputer : PairingHost {
        override val connections = MutableStateFlow(PairingConnectionsSnapshot(loaded = true))
        override suspend fun listPenMachines() = CoreValueResult.Success(PenMachinesSnapshot(emptyList()))
    }

    /** The page a store reviewer lands on: the offer stands below the ways to connect, and leaving the demo leads back to it. */
    private fun offeredOnTheRealPage(look: String) {
        val session = DemoModeSession()
        val screen = Beta25TestScreen {
            GoatNativeTheme { DemoModeHost(session) { PairingRouteScreen(NoComputer(), PenChannel.RELEASE, PairingRouteParams(), isFormSheet = false, onClose = {}) } }
        }
        try {
            with(screen) {
                assertTrue("${texts()}", settleUntil { has("Explore demo") })
                assertTrue("the ways to connect come first", boundsOf("Explore demo").top > boundsOf("Paste pairing link").bottom)
                scrollBy(2000f)
                save("demo-entry-$look")
                click("Explore demo")
                save("demo-bots-$look")
                click("Threads")
                save("demo-threads-$look")
                click("Inbox, 2 waiting")
                save("demo-inbox-$look")
                click("Exit demo")
                assertTrue("${texts()}", settleUntil { has("Paste pairing link") && has("Explore demo") })
            }
        } finally { screen.close() }
    }

    @Test fun thePairingPageOffersTheDemo() = offeredOnTheRealPage("light")
    @Test @Config(qualifiers = "w411dp-h891dp-night-mdpi") fun thePairingPageOffersTheDemoInTheDark() = offeredOnTheRealPage("dark")

    @Test @Config(qualifiers = "ko-rKR-w411dp-h891dp-mdpi") fun theWholeDemoSpeaksKorean() {
        val session = DemoModeSession()
        val screen = Beta25TestScreen { GoatNativeTheme { DemoModeHost(session) { FirstConnectionDemoAction(page()) } } }
        try {
            with(screen) {
                click("데모 둘러보기")
                assertTrue("${texts()}", has("데모 모드 · 컴퓨터 연결하기") && has("데모 종료"))
                val names = setOf("GOAT", "G", "npm test", "Claude", "Codex", "recipe-app", "photo-search", "~/recipe-app", "~/photo-search")
                fun check() = assertEquals(emptyList<String>(), texts().filterNot { text -> text in names || text.any { it in '가'..'힣' } || text.none(Char::isLetter) })
                check()
                for (tab in listOf("스레드", "받은함, 2건 대기 중", "라이브러리")) {
                    click(tab)
                    check()
                }
                click("계정 메뉴")
                check()
                save("demo-settings-ko")
            }
        } finally { screen.close() }
    }

    /** Only the page of a first connection at rest offers it. */
    @Test fun theOfferIsOnlyForAPhoneWithoutAComputer() {
        fun offers(state: PairingRouteUiState, entry: (() -> Unit)? = {}, account: AccountSessionSnapshot = AccountSessionSnapshot()): Boolean {
            val screen = Beta25TestScreen { GoatNativeTheme { Text("page"); CompositionLocalProvider(LocalDemoModeEntry provides entry) { FirstConnectionDemoAction(state, account) } } }
            return try { screen.has("Explore demo") } finally { screen.close() }
        }
        assertTrue("signed in without a computer", offers(page(), account = AccountSessionSnapshot(status = AccountSessionStatus.SIGNED_IN)))
        assertFalse("leaving would end the connection", offers(page(), account = AccountSessionSnapshot(status = AccountSessionStatus.SIGNED_IN, busyMachineId = "n")))
        assertFalse("leaving would end the sign-in", offers(page(), account = AccountSessionSnapshot(status = AccountSessionStatus.SIGNING_IN)))
        assertTrue(offers(page()))
        assertFalse("a computer is paired", offers(page(isFirst = false)))
        assertFalse("not known yet", offers(page(isFirst = null)))
        assertFalse("the phone pairs", offers(page().copy(isSubmitting = true)))
        assertFalse("no demo in this app", offers(page(), entry = null))
    }

    @Test fun backLeadsOutStepByStep() {
        val session = DemoModeSession()
        session.back()
        assertNull(session.state.value)
        session.enter()
        session.select(WorkspaceTab.LIBRARY)
        session.open(si.goat.mobile.features.demo.DemoPage.Settings)
        session.back()
        assertEquals(WorkspaceTab.LIBRARY to null, session.state.value!!.let { it.tab to it.page })
        session.back()
        assertEquals(WorkspaceTab.BOTS, session.state.value!!.tab)
        session.back()
        assertNull(session.state.value)
    }

    /** The demo cannot reach a computer, the network or a file, because nothing in it knows one. */
    @Test fun theDemoKnowsNoClientNoFileAndNoNetwork() {
        val imports = checkNotNull(File("src/main/java/si/goat/mobile/features/demo").listFiles()).flatMap { it.readLines() }.filter { it.startsWith("import ") }
        val forbidden = listOf("GoatCoreClient", ".core.", ".preview.", "android.content", "android.net", "java.io", "java.net", "Preferences", "Outbox", "rememberSaveable", "LocalContext", "LocalUriHandler")
        assertTrue(imports.isNotEmpty())
        assertEquals(emptyList<String>(), imports.filter { line -> forbidden.any { it in line } })
    }

    @Test @Config(application = GoatNativeApplication::class) fun theRealAppIsUntouchedUnderneath() {
        val controller = Robolectric.buildActivity(MainActivity::class.java).setup()
        val activity = controller.get()
        val client = activity.activeCoreClient
        val preferences = client.preferences.value
        val stack = activity.navigationState.stack.toList()
        activity.demoMode.enter()
        activity.demoMode.say("GOAT", "Hello")
        shadowOf(Looper.getMainLooper()).idle()
        assertSame("the client stays the app's own", client, activity.activeCoreClient)
        controller.recreate()
        assertNotNull("rotation keeps the demo", controller.get().demoMode.state.value)
        controller.get().demoMode.exit()
        shadowOf(Looper.getMainLooper()).idle()
        assertSame(client, controller.get().activeCoreClient)
        assertEquals(preferences, client.preferences.value)
        assertEquals("the pages are where they were", stack.map { it.route }, controller.get().navigationState.stack.map { it.route })

        // A pairing link is about the real app.
        controller.get().demoMode.enter()
        controller.newIntent(Intent(Intent.ACTION_VIEW, Uri.parse("goat2-native://pair")))
        assertNull(controller.get().demoMode.state.value)
        controller.pause().stop().destroy()
        // Drain the destroyed composition's pending frame; see DemoLaunchDebugTest.
        shadowOf(Looper.getMainLooper()).idle()
    }
}
