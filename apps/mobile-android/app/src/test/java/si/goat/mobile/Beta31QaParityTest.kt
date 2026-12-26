package si.goat.mobile

import android.app.Application
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import java.time.ZoneOffset
import java.util.Locale
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.bots.BotCreationCapabilities
import si.goat.mobile.features.bots.BotCreationProfile
import si.goat.mobile.features.bots.GoatBotRosterClient
import si.goat.mobile.features.bots.chat.GoatBotAvailability
import si.goat.mobile.features.bots.chat.GoatBotChatRow
import si.goat.mobile.features.bots.chat.GoatBotDelivery
import si.goat.mobile.features.bots.chat.GoatBotEntry
import si.goat.mobile.features.bots.chat.GoatBotFullSnapshot
import si.goat.mobile.features.bots.chat.GoatBotStepsOpenState
import si.goat.mobile.features.bots.chat.GoatBotTimeline
import si.goat.mobile.features.bots.chat.GoatBotTranscript
import si.goat.mobile.features.bots.chat.GoatBotTranscriptState
import si.goat.mobile.features.bots.tab.BotsNewBotSheet
import si.goat.mobile.features.bots.work.BotQueuedSendNow
import si.goat.mobile.features.inbox.InboxQuestionAnswer
import si.goat.mobile.features.inbox.InboxQueueClient
import si.goat.mobile.features.inbox.InboxQueueItem
import si.goat.mobile.features.inbox.InboxQueueKind
import si.goat.mobile.features.inbox.InboxQueueSnapshot
import si.goat.mobile.features.inbox.InboxQueueViewModel
import si.goat.mobile.features.inbox.InboxRequestRef
import si.goat.mobile.features.inbox.InboxSecretReply
import si.goat.mobile.features.settings.PreviewSettingsSuiteService
import si.goat.mobile.features.settings.machines.SettingsEnvironmentDetailViewModel
import si.goat.mobile.features.settings.settingsActions
import si.goat.mobile.features.threads.OutboxMessageItem
import si.goat.mobile.features.threads.OutboxStatus
import si.goat.mobile.features.threads.ServerQueueAndHoldStore
import si.goat.mobile.features.threads.ThreadCardStateStore
import si.goat.mobile.features.threads.detail.ThreadFeedActions
import si.goat.mobile.features.threads.detail.ThreadFeedRow
import si.goat.mobile.features.threads.detail.ThreadQueueStrip
import si.goat.mobile.features.threads.detail.ThreadRunStopPhase
import si.goat.mobile.features.threads.detail.ThreadTurnControl
import si.goat.mobile.features.threads.detail.resolvePlainUserRowInput
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.preview.SettingsSuiteFixtures

/** AND-B31-L1: what the device test of iOS Build 30 found, on Android. */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], application = Application::class)
class Beta31QaParityTest {
    private fun shown(content: @Composable () -> Unit, check: Beta25TestScreen.() -> Unit) {
        val screen = Beta25TestScreen { GoatNativeTheme { content() } }
        try { screen.check() } finally { screen.close() }
    }

    // ---- The colour of a new bot ----

    private class Roster(private val accent: Boolean, preview: GoatBotRosterClient = PreviewGoatCoreClient()) : GoatBotRosterClient by preview {
        override fun botCreationCapabilities(environmentId: String) = BotCreationCapabilities(accent = accent)
    }

    private fun create(accent: Boolean, pick: String? = null): BotCreationProfile {
        var created: BotCreationProfile? = null
        shown({
            BotsNewBotSheet(
                initialName = "Ada", machineName = "Mac", busy = false, error = null, onClose = {}, onCreate = { _, _, _ -> },
                service = Roster(accent), environmentId = "env-1", onCreateProfile = { created = it },
            )
        }) {
            if (accent) assertTrue("the colour on screen is marked: ${chosenLabels()}", "Neutral" in chosenLabels())
            pick?.let(::click)
            click("Create")
        }
        return checkNotNull(created)
    }

    @Test
    fun aNewBotIsSavedInTheColourItsPreviewShows() {
        assertEquals("nothing was tapped", "#64748B", create(accent = true).color?.uppercase())
        assertEquals("the neutral colour was tapped", "#64748B", create(accent = true, pick = "Neutral").color?.uppercase())
        assertNull("a computer without colours is not sent one", create(accent = false).color)
    }

    // ---- Declining a secret ----

    private val secret = InboxQueueItem(
        "s", InboxQueueKind.SECRET, "m", "Machine", "Thread", "Secret", environmentId = "e", threadId = "t", requestId = "r", canOperate = true, secretCanAnswer = true,
    )

    private inner class Answers(private val answer: (Answers) -> CoreActionResult) : InboxQueueClient {
        override val inboxQueue = MutableStateFlow(InboxQueueSnapshot(listOf(secret)))
        override suspend fun respondInboxApproval(ref: InboxRequestRef, decision: String) = CoreActionResult.Accepted
        override suspend fun answerInboxQuestions(ref: InboxRequestRef, answers: Map<String, InboxQuestionAnswer>) = CoreActionResult.Accepted
        override suspend fun answerInboxSecret(ref: InboxRequestRef, answer: InboxSecretReply) = answer(this)
    }

    @Test
    fun decliningASecretThatJustEndedShowsNoError() = runTest(UnconfinedTestDispatcher()) {
        val gone = CoreActionResult.Rejected("request is not open", reason = "request_not_found")
        fun errorAfter(reply: InboxSecretReply, result: CoreActionResult): String? {
            val actions = InboxQueueViewModel(Answers { result }, backgroundScope)
            actions.secret(secret, reply)
            return actions.actions.value.errors["s"]
        }
        assertNull("it is closed, which is what the person wanted", errorAfter(InboxSecretReply.Decline(), gone))
        assertNotNull("a value that was not taken is reported", errorAfter(InboxSecretReply.Save("value"), gone))
        assertNotNull("a decline that did not arrive is reported", errorAfter(InboxSecretReply.Decline(), CoreActionResult.Unavailable("Offline")))
    }

    // ---- The way to the end of a bot chat ----

    @Composable
    private fun Transcript(transcript: GoatBotTranscriptState) = CompositionLocalProvider(LocalGoatNavigator provides navigator()) {
        GoatBotTranscript(
            transcript = transcript, streamingFlow = MutableStateFlow(null), botName = "GOAT Bot", focusedEntryId = null, onLoadOlderHistory = {},
            loadAvatarImage = null, onOpenArtifact = null, onAnswer = { _, _ -> }, onAnswerFreeform = { _, _ -> }, onAnswerForm = { _, _ -> }, onRespond = { _, _ -> },
            onResolve = { _, _ -> }, onRetryMessage = {}, onEditMessage = {}, onDiscardMessage = {}, onRecordVisit = {},
            stepsOpenState = GoatBotStepsOpenState(), conversationKey = "c",
        )
    }

    @Test
    @GraphicsMode(GraphicsMode.Mode.NATIVE)
    @Config(sdk = [34], application = Application::class, qualifiers = "w400dp-h860dp-xhdpi")
    fun aReaderOfTheBotChatGetsAButtonToTheEnd() {
        val entries = (1..40).map { GoatBotEntry.Bot("b$it", "Answer $it\n\nWith a second paragraph.", it * 600_000L) }
        val transcript = GoatBotTranscriptState(settledRows = GoatBotTimeline.build(entries, ZoneOffset.UTC, 41 * 600_000L, Locale.US))
        for (dark in listOf(false, true)) shown({
            GoatNativeTheme(darkTheme = dark) { Box(Modifier.fillMaxSize().background(GoatTheme.colors.screen)) { Transcript(transcript) } }
        }) {
            assertFalse("at the end there is nothing to jump to", has(TO_END))
            scrollBy(-3_000f)
            if (!has(TO_END)) scrollBy(6_000f)
            assertTrue("scrolled up: ${texts()}", has(TO_END))
            save("bot-chat-scrolled-up-" + if (dark) "dark" else "light")
            sizeOf(TO_END).let { (width, height) -> assertTrue("$width x $height", width >= 44f && height >= 44f) }
            click(TO_END)
            assertTrue(settleUntil { !has(TO_END) })
            assertTrue("the newest answer: ${texts()}", texts().any { "Answer 40" in it })
        }
    }

    @Test
    fun theNewMessagesPillTakesThePlaceOfTheButton() {
        val now = 60 * 600_000L
        fun rows(count: Int) = GoatBotTranscriptState(
            settledRows = GoatBotTimeline.build((1..count).map { GoatBotEntry.Bot("b$it", "Answer $it", it * 600_000L) }, ZoneOffset.UTC, now, Locale.US),
        )
        var transcript by mutableStateOf(rows(40))
        shown({ Transcript(transcript) }) {
            scrollBy(-3_000f)
            if (!has(TO_END)) scrollBy(6_000f)
            assertTrue(has(TO_END))
            transcript = rows(41)
            assertTrue("the pill: ${texts()}", settleUntil { has("1 new message") })
            assertFalse("one control at a time", has(TO_END))
        }
    }

    // ---- Steer now ----

    private fun steers(hostCanPromote: Boolean?) = ThreadTurnControl.canSteer(
        isOffline = false, stopPhase = ThreadRunStopPhase.NONE, activeRunId = "run-1", itemsNewestFirst = emptyList(), modelOverrideRunIds = emptySet(),
        hostCanPromote = hostCanPromote,
    )

    @Test
    fun theComputerSaysWhetherATurnCanBeSteered() {
        assertTrue("an older computer does not say", steers(null))
        assertTrue(steers(true))
        assertFalse(steers(false))
        val thread = "env-b31::thr-card"
        fun card(vararg fields: Pair<String, Any>, isSaved: Boolean = false) = ThreadCardStateStore.recordCard(thread, JSONObject(mapOf(*fields)), isSaved)
        fun known() = ThreadCardStateStore.observe(thread).value.canPromoteToSteer
        card()
        assertNull(known())
        card("canPromoteToSteer" to false)
        assertEquals(false, known())
        card("title" to "Part of a card")
        assertEquals("the last word counts", false, known())
        card("id" to "thr-card", "status" to "running", isSaved = true)
        assertEquals("a saved card has no live fields", false, known())
        card("id" to "thr-card", "status" to "running")
        assertNull("a whole card without it takes it back", known())
        card("id" to "thr-card", "canPromoteToSteer" to false)
        assertEquals(false, known())
        ThreadCardStateStore.recordLine(thread, JSONObject().put("type", "run.finished").put("runId", "run-0"))
        assertEquals("the late end of the turn before says nothing about this one", false, known())
    }

    private fun waiting(id: String, override: Boolean = false) =
        OutboxMessageItem(id = id, threadId = "env::t", text = "Message $id", status = OutboxStatus.QUEUED, hasModelOverride = override)

    @Test
    fun theQueueOffersSteerNowOnlyWhereItWorks() {
        fun offered(canSteer: Boolean, item: OutboxMessageItem): Boolean {
            var offered = false
            shown({
                ThreadQueueStrip(
                    queuedItems = listOf(item), initialExpanded = true, isRunning = true, canSteer = canSteer, onEdit = { _, _ -> }, onMoveUp = {}, onMoveDown = {},
                    onPromoteToSteer = {}, onCancel = {},
                )
            }) {
                assertTrue("the message can still be removed", has("Remove queued message"))
                offered = has("Steer now")
            }
            return offered
        }
        assertTrue(offered(canSteer = true, waiting("q1")))
        assertFalse(offered(canSteer = false, waiting("q1")))
        assertFalse("it waits for its own model", offered(canSteer = true, waiting("q1", override = true)))
    }

    @Test
    fun aWaitingRowOffersSteerNowOnlyWhereItWorks() {
        fun offers(item: OutboxMessageItem, canSteer: Boolean) = checkNotNull(
            resolvePlainUserRowInput(
                ThreadFeedRow.PendingMessage("pending", item, null, canRetry = false, canCancel = true), item.id,
                ThreadFeedActions(
                    onToggleRunFold = {}, onToggleWorkGroup = {}, onToggleWorkRow = { _, _ -> }, onCopy = {}, onRetryLoad = null,
                    onRetryPending = {}, onCancelPending = {}, onEditPending = {}, onFork = null, onOpenThread = null,
                    onPromoteToSteer = if (canSteer) ({}) else null,
                ),
            ),
        ).footer.onPromoteToSteer != null
        assertTrue(offers(waiting("inp-1"), canSteer = true))
        assertFalse(offers(waiting("inp-1"), canSteer = false))
        assertFalse(offers(waiting("inp-1", override = true), canSteer = true))
    }

    @Test
    fun aQueuedMessageKeepsItsOwnModelInMind() {
        val thread = "env-b31::thr-queue"
        fun input(id: String) = JSONObject().put("inputId", id).put("text", id).put("mode", "followup")
        val queued = ServerQueueAndHoldStore.recordCard(
            thread, JSONObject().put("queuedInputs", JSONArray().put(input("inp-1")).put(input("inp-2").put("modelOverride", JSONObject().put("model", "opus")))),
        ).queuedInputs
        assertEquals(listOf(false, true), queued.map { it.hasModelOverride })
    }

    // ---- One sign that a message waits ----

    @Test
    fun everyMessageThatWaitsOnThisPhoneSaysSoOnce() {
        val entries = listOf(
            GoatBotEntry.User("outbox-1", "First", 1_000L, GoatBotDelivery.QUEUED), GoatBotEntry.User("outbox-2", "Second", 2_000L, GoatBotDelivery.QUEUED),
        )
        val rows = GoatBotTimeline.build(entries, ZoneOffset.UTC, 3_000L, Locale.US)
        assertEquals(listOf(true, true), rows.filterIsInstance<GoatBotChatRow.Item>().map { it.showReceipt })
        shown({ Transcript(GoatBotTranscriptState(settledRows = rows)) }) {
            assertEquals("one under each message: ${texts()}", 2, texts().count { it == "Waiting to send" })
        }
        val snapshot = GoatBotFullSnapshot(
            botName = "GOAT Bot", machineName = "Mac", isOnline = false, environmentId = "env-1", activeThreadId = "thr-1", entries = entries, routines = emptyList(),
            availability = GoatBotAvailability.READY,
        )
        shown({ BotQueuedSendNow(snapshot) }) { assertEquals("no second count above the message field", emptyList<String>(), texts()) }
    }

    // ---- Removing a machine ----

    private fun navigator(): GoatNavigator {
        val registry = GoatDestinationRegistry()
        listOf(GoatRouteName.Settings, GoatRouteName.SettingsEnvironments, GoatRouteName.SettingsEnvironmentDetail).forEach { registry.register(it) {} }
        return GoatNavigator(GoatNavigationState(), registry)
    }

    private val machines = checkNotNull(GoatRoute.settingsPageRoute(GoatRouteName.SettingsEnvironments))

    @Test
    fun removingAMachineEndsAtTheListOfMachines() {
        val page = GoatRoute.SettingsEnvironmentDetail("env-1")
        for ((below, after) in listOf(
            listOf(GoatRoute.Settings, machines) to listOf(GoatRoute.Settings, machines),
            listOf(GoatRoute.Settings) to listOf(GoatRoute.Settings, machines),
            emptyList<GoatRoute>() to listOf(machines),
        )) {
            val navigator = navigator()
            (below + page).forEach { assertTrue(navigator.push(it)) }
            settingsActions(navigator) {}.machineRemoved()
            assertEquals("from ${below.map { it.name }}", after.map { it.name }, navigator.stack.map { it.route.name })
        }
    }

    @Test
    fun aRemovedMachineIsNotCalledMissing() = runTest(UnconfinedTestDispatcher()) {
        Dispatchers.setMain(UnconfinedTestDispatcher(testScheduler))
        try {
            val model = SettingsEnvironmentDetailViewModel("env-studio", PreviewSettingsSuiteService(SettingsSuiteFixtures.snapshot()))
            model.load()
            assertNotNull(model.uiState.value.detail)
            val missing = mutableListOf<Boolean>()
            model.requestRemove()
            model.confirmRemove()
            missing += model.uiState.value.isMissing
            assertTrue(model.uiState.value.removed)
            assertEquals("the page says nothing on its way out", listOf(false), missing)
        } finally {
            Dispatchers.resetMain()
        }
    }

    private companion object {
        const val TO_END = "Scroll to end"
    }
}
