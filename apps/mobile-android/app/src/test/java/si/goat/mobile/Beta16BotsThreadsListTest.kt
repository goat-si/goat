package si.goat.mobile

import android.view.View
import android.view.ViewGroup
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getAllSemanticsNodes
import androidx.compose.ui.semantics.getOrNull
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowLooper
import java.util.concurrent.TimeUnit
import si.goat.mobile.core.push.ClientPresenceClient
import si.goat.mobile.core.transport.InMemoryFleetKeyValueStore
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.bots.BotRosterEntry
import si.goat.mobile.features.bots.BotRosterPersistence
import si.goat.mobile.features.bots.BotRosterCore
import si.goat.mobile.features.bots.chat.GoatBotAwayInterval
import si.goat.mobile.features.bots.chat.GoatBotChatScreen
import si.goat.mobile.features.bots.chat.GoatBotDelivery
import si.goat.mobile.features.bots.chat.GoatBotEntry
import si.goat.mobile.features.bots.chat.GoatBotFullSnapshot
import si.goat.mobile.features.bots.chat.GoatBotFullViewModel
import si.goat.mobile.features.bots.chat.GoatBotNewBelowAction
import si.goat.mobile.features.bots.chat.GoatBotOnScreenTracker
import si.goat.mobile.features.bots.chat.GoatBotQuestionCard
import si.goat.mobile.features.bots.chat.GoatBotVisitStore
import si.goat.mobile.features.bots.chat.PreviewGoatBotFullService
import si.goat.mobile.features.bots.chat.computeGoatBotUnreadMark
import si.goat.mobile.features.bots.chat.initialGoatBotNewBelow
import si.goat.mobile.features.bots.chat.reduceGoatBotNewBelow
import si.goat.mobile.features.bots.tab.BotsRosterContent
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatDestinationRegistry
import androidx.compose.runtime.CompositionLocalProvider

@OptIn(ExperimentalComposeUiApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class Beta16BotsThreadsListTest {

    @Before
    fun setUp() {
        GoatBotOnScreenTracker.resetForTests()
        GoatBotVisitStore.resetForTests()
    }

    @After
    fun tearDown() {
        GoatBotOnScreenTracker.resetForTests()
        GoatBotVisitStore.resetForTests()
    }

    // -------------------------------------------------------------------------
    // Part A — S1-01: On-Screen Notification/Badge Suppression & Host Presence
    // -------------------------------------------------------------------------

    @Test
    fun s1_01_onScreenTrackerSuppressesForegroundPushesAndBadgesForVisibleBotOnly() {
        assertNull(GoatBotOnScreenTracker.currentRoute())
        assertFalse(GoatBotOnScreenTracker.shouldSuppressForegroundNotification("env-1", "thr-bot"))
        assertFalse(GoatBotOnScreenTracker.shouldSuppressUnreadBadge("env-1", "thr-bot"))

        val release = GoatBotOnScreenTracker.markOnScreen("env-1", "thr-bot")
        assertEquals("/threads/env-1/thr-bot", GoatBotOnScreenTracker.currentRoute())
        assertTrue(GoatBotOnScreenTracker.isOnScreen("env-1", "thr-bot"))
        assertTrue(GoatBotOnScreenTracker.shouldSuppressForegroundNotification("env-1", "thr-bot"))
        assertTrue(GoatBotOnScreenTracker.shouldSuppressUnreadBadge("env-1", "thr-bot"))
        assertFalse(GoatBotOnScreenTracker.shouldSuppressForegroundNotification("env-1", "thr-other"))
        assertEquals("/threads/env-1/thr-bot", GoatBotOnScreenTracker.threadOnScreenWith(null))
        assertEquals("/threads/env-1/coding", GoatBotOnScreenTracker.threadOnScreenWith("/threads/env-1/coding"))

        val releaseSecond = GoatBotOnScreenTracker.markOnScreen("env-1", "thr-bot-2")
        release()
        assertEquals("/threads/env-1/thr-bot-2", GoatBotOnScreenTracker.currentRoute())
        releaseSecond()
        assertNull(GoatBotOnScreenTracker.currentRoute())
    }

    @Test
    fun s1_01_botChatScreenTracksVisibilityHostPresenceAndReleasesWhenHomeSheetCoversChat() {
        val presenceCalls = mutableListOf<String>()
        val fakePresence = object : ClientPresenceClient {
            override fun setActiveThreadPresence(environmentId: String, rawThreadId: String) {
                presenceCalls += "set:$environmentId:$rawThreadId"
            }
            override fun clearActiveThreadPresence(environmentId: String?, rawThreadId: String?) {
                presenceCalls += "clear:${environmentId.orEmpty()}:${rawThreadId.orEmpty()}"
            }
        }
        val snap = GoatBotFullSnapshot(
            botName = "GOAT Bot",
            machineName = "Mac Studio",
            isOnline = true,
            environmentId = "env-studio",
            activeThreadId = "thr-bot-main",
            entries = listOf(GoatBotEntry.Bot("b1", "Hello", 1_000L)),
            routines = emptyList(),
        )
        val vm = GoatBotFullViewModel(service = PreviewGoatBotFullService(initial = snap, clock = { 2_000L }))
        vm.load()
        ShadowLooper.idleMainLooper()

        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        try {
            controller.get().setContent {
                GoatNativeTheme {
                    GoatBotChatScreen(
                        viewModel = vm,
                        onBack = {},
                        onOpenArtifact = null,
                        presenceClient = fakePresence,
                    )
                }
            }
            settleCompose()
            assertTrue(GoatBotOnScreenTracker.shouldSuppressForegroundNotification("env-studio", "thr-bot-main"))
            assertTrue(presenceCalls.contains("set:env-studio:thr-bot-main"))

            vm.openHomeSheet()
            settleCompose()
            assertFalse(GoatBotOnScreenTracker.shouldSuppressForegroundNotification("env-studio", "thr-bot-main"))
            assertTrue(presenceCalls.contains("clear:env-studio:thr-bot-main"))

            vm.closeHomeSheet()
            settleCompose()
            assertTrue(GoatBotOnScreenTracker.shouldSuppressForegroundNotification("env-studio", "thr-bot-main"))
        } finally {
            disposeActivity(controller)
        }
        assertFalse(GoatBotOnScreenTracker.shouldSuppressForegroundNotification("env-studio", "thr-bot-main"))
    }

    // -------------------------------------------------------------------------
    // Part A — S1-02: Unread "New" Divider, New-Below Pill & visit Persistence
    // -------------------------------------------------------------------------

    @Test
    fun s1_02_unreadMarkNewBelowAndPersistentVisitStoreMatchRnParity() {
        val kv = InMemoryFleetKeyValueStore()
        GoatBotVisitStore.attachStore(kv)
        GoatBotVisitStore.recordVisit("env-kv", "thr-kv", 9_000L)
        assertEquals("9000", kv.get("goat2.bot.visit.env-kv:thr-kv"))

        val rows = listOf(
            GoatBotEntry.User("u1", "Hi", 1_000L, GoatBotDelivery.READ),
            GoatBotEntry.Bot("b1", "Old reply", 2_000L),
            GoatBotEntry.Bot("b2", "Unread 1", 3_000L),
            GoatBotEntry.Bot("b3", "Unread 2", 4_000L),
        )
        val mark = computeGoatBotUnreadMark(rows, readUpToMillis = 2_000L, newestAtOpenMillis = 4_000L)
        assertNotNull(mark)
        assertEquals("b2", mark!!.firstId)
        assertEquals(2, mark.count)
        assertEquals(listOf("b2", "b3"), mark.ids)

        val awayMark = computeGoatBotUnreadMark(
            entries = rows + GoatBotEntry.Bot("b4", "While away", 6_000L),
            readUpToMillis = null,
            newestAtOpenMillis = null,
            away = listOf(GoatBotAwayInterval(afterMillis = 4_000L, upToMillis = 6_000L)),
        )
        assertNotNull(awayMark)
        assertEquals("b4", awayMark!!.firstId)

        var nb = initialGoatBotNewBelow("env:thr", listOf("b1", "b2"))
        nb = reduceGoatBotNewBelow(nb, GoatBotNewBelowAction.Scroll(atEnd = false))
        nb = reduceGoatBotNewBelow(nb, GoatBotNewBelowAction.Messages(listOf("b0", "b1", "b2")))
        assertEquals(0, nb.unread.size)
        nb = reduceGoatBotNewBelow(nb, GoatBotNewBelowAction.Messages(listOf("b0", "b1", "b2", "b3")))
        assertEquals(listOf("b3"), nb.unread)
        nb = reduceGoatBotNewBelow(nb, GoatBotNewBelowAction.Messages(listOf("b0", "b1", "b2", "b3")))
        assertEquals(1, nb.unread.size)
        nb = reduceGoatBotNewBelow(nb, GoatBotNewBelowAction.CaughtUp)
        assertEquals(0, nb.unread.size)
    }

    @Test
    fun s1_02_botChatScreenRendersNewDividerAndPersistsVisitCursorOnlyWhenReading() {
        GoatBotVisitStore.recordVisit("env-studio", "thr-visit", 2_000L)
        val snap = GoatBotFullSnapshot(
            botName = "GOAT Bot",
            machineName = "Mac Studio",
            isOnline = true,
            environmentId = "env-studio",
            activeThreadId = "thr-visit",
            entries = listOf(
                GoatBotEntry.Bot("b1", "Read reply", 1_500L),
                GoatBotEntry.Bot("b2", "Brand new reply", 3_500L),
            ),
            routines = emptyList(),
        )
        val vm = GoatBotFullViewModel(service = PreviewGoatBotFullService(initial = snap, clock = { 4_000L }))
        vm.load()
        ShadowLooper.idleMainLooper()

        val controller = renderCompose {
            GoatBotChatScreen(viewModel = vm, onBack = {}, onOpenArtifact = null)
        }
        try {
            val nodes = collectSemantics(controller)
            assertTrue(nodes.any { it.textOrDesc().contains("New") })
            assertEquals(3_500L, GoatBotVisitStore.lastVisitedAtMillis("env-studio", "thr-visit"))
        } finally {
            disposeActivity(controller)
        }
    }

    // -------------------------------------------------------------------------
    // Part A — S1-03: Interactive Bot Question Cards (Chips + Freeform Answer)
    // -------------------------------------------------------------------------

    @Test
    fun s1_03_questionCardSupportsOptionTapAndFreeformPreservingDraftOnError() {
        var pickedIndex: Int? = null
        var submittedFreeform: String? = null
        val entry = GoatBotEntry.Bot(
            id = "q-1",
            text = "Which release track?",
            createdAtMillis = 1_000L,
            options = listOf("Beta", "Nightly"),
        )
        val controller = renderCompose {
            GoatBotQuestionCard(
                entry = entry,
                canAnswer = true,
                onAnswer = { pickedIndex = it },
                onAnswerFreeform = { submittedFreeform = it },
            )
        }
        try {
            collectSemantics(controller).first { it.textOrDesc().contains("Beta") && it.isClickable() }.click()
            settleCompose()
            assertNull("a tap only chooses", pickedIndex)
            collectSemantics(controller).first { it.textOrDesc().contains("Send answer") && it.isClickable() }.click()
            settleCompose()
            assertEquals(0, pickedIndex)

            collectSemantics(controller).first { it.textOrDesc().contains("Something else") && it.isClickable() }.click()
            settleCompose()

            val inputNode = collectSemantics(controller).first { it.config.getOrNull(SemanticsActions.SetText) != null }
            inputNode.config[SemanticsActions.SetText].action?.invoke(androidx.compose.ui.text.AnnotatedString("Canary track"))
            settleCompose()

            collectSemantics(controller).first { it.textOrDesc().contains("Send answer") && it.isClickable() }.click()
            settleCompose()
            assertEquals("Canary track", submittedFreeform)
            // P2 #8: Draft text stays preserved while question remains open (e.g. if RPC fails).
            assertTrue(collectSemantics(controller).any { it.textOrDesc().contains("Canary track") })
        } finally {
            disposeActivity(controller)
        }
    }

    // -------------------------------------------------------------------------
    // Addendum F4: Bots Roster Hidden Bots Fold + Persistence + Unread Rendering
    // -------------------------------------------------------------------------

    @Test
    fun f4_botsRosterHiddenBotsFoldPersistenceAndUnreadRendering() {
        val entries = listOf(
            BotRosterEntry(id = "goat", name = "GOAT Bot", isMain = true),
            BotRosterEntry(id = "b-visible", name = "Reviewer", unread = true),
            BotRosterEntry(id = "b-hidden-1", name = "Archive Bot", hidden = true),
            BotRosterEntry(id = "b-hidden-2", name = "Silent Helper", hidden = true),
        )
        // P2 #10: BotRosterPersistence round-trips hidden flag cleanly.
        val encoded = BotRosterPersistence.encode(
            BotRosterPersistence.CachedRoster("env-1", "Mac Studio", entries, savedAtMs = 1_000L),
        )
        val decoded = BotRosterPersistence.decode("env-1", encoded)
        assertNotNull(decoded)
        assertTrue(decoded!!.entries.first { it.id == "b-hidden-1" }.hidden)
        assertFalse(decoded.entries.first { it.id == "b-visible" }.hidden)

        val sections = BotRosterCore.sections(entries, pinnedIds = null, showAll = false)
        assertEquals(2, sections.hidden.size)
        assertFalse(sections.pinned.any { it.hidden })
        assertFalse(sections.unpinned.any { it.hidden })

        var hiddenOpen = false
        val controller = renderCompose {
            BotsRosterContent(
                sections = sections,
                computer = "Mac Studio",
                nowMs = 1_000L,
                showAll = false,
                hiddenOpen = hiddenOpen,
                onToggleHidden = { hiddenOpen = !hiddenOpen },
                onOpen = {},
                onPin = {},
                onUnpin = {},
                onToggleShowAll = {},
            )
        }
        try {
            val initialNodes = collectSemantics(controller)
            assertTrue(initialNodes.any { it.textOrDesc().contains("Hidden bots (2)") })
            assertTrue(initialNodes.any { it.textOrDesc().contains("Unread") })
            assertFalse(initialNodes.any { it.textOrDesc().contains("Archive Bot") })

            initialNodes.first { it.textOrDesc().contains("Hidden bots (2)") && it.isClickable() }.click()
            assertTrue(hiddenOpen)
        } finally {
            disposeActivity(controller)
        }
    }

    // -------------------------------------------------------------------------
    // Robolectric Compose Semantics Helpers
    // -------------------------------------------------------------------------

    private fun settleCompose(frames: Int = 6) {
        Snapshot.sendApplyNotifications()
        repeat(frames) { ShadowLooper.idleMainLooper(16, TimeUnit.MILLISECONDS) }
    }

    private fun disposeActivity(controller: org.robolectric.android.controller.ActivityController<ComponentActivity>) {
        controller.pause().stop().destroy()
        ShadowLooper.idleMainLooper()
    }

    private fun renderCompose(content: @androidx.compose.runtime.Composable () -> Unit): org.robolectric.android.controller.ActivityController<ComponentActivity> {
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        val navigator = GoatNavigator(GoatNavigationState(), GoatDestinationRegistry(), onUnregisteredRoute = {})
        controller.get().setContent {
            GoatNativeTheme { CompositionLocalProvider(LocalGoatNavigator provides navigator, content = content) }
        }
        settleCompose()
        return controller
    }

    private fun collectSemantics(controller: org.robolectric.android.controller.ActivityController<ComponentActivity>): List<SemanticsNode> {
        val decor = controller.get().window.decorView
        val roots = ArrayList<ViewRootForTest>()
        fun walk(v: View) {
            if (v is ViewRootForTest) roots.add(v)
            if (v is ViewGroup) {
                for (i in 0 until v.childCount) walk(v.getChildAt(i))
            }
        }
        walk(decor)
        return roots.flatMap {
            it.semanticsOwner.getAllSemanticsNodes(mergingEnabled = true) +
                it.semanticsOwner.getAllSemanticsNodes(mergingEnabled = false)
        }
    }

    private fun SemanticsNode.textOrDesc(): String {
        val text = config.getOrNull(SemanticsProperties.Text)?.joinToString(" ") { it.text }.orEmpty()
        val editable = config.getOrNull(SemanticsProperties.EditableText)?.text.orEmpty()
        val desc = config.getOrNull(SemanticsProperties.ContentDescription)?.joinToString(" ").orEmpty()
        return listOf(text, editable, desc).filter { it.isNotBlank() }.joinToString(" ")
    }

    private fun SemanticsNode.isClickable(): Boolean = config.getOrNull(SemanticsActions.OnClick) != null

    private fun SemanticsNode.click() {
        config.getOrNull(SemanticsActions.OnClick)?.action?.invoke()
    }
}
