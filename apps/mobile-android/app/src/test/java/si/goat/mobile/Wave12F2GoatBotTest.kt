package si.goat.mobile

import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.preview.PreviewFixtures
import si.goat.mobile.features.bots.chat.GoatBotAvailability
import si.goat.mobile.features.bots.chat.GoatBotComposerMenuAction
import si.goat.mobile.features.bots.chat.GoatBotComposerMenuResolver
import si.goat.mobile.features.bots.chat.GoatBotDraftAttachment
import si.goat.mobile.features.bots.chat.GoatBotDraftGuardCopy
import si.goat.mobile.features.bots.chat.GoatBotEmptyCopy
import si.goat.mobile.features.bots.chat.GoatBotEmptyState
import si.goat.mobile.features.bots.chat.GoatBotEmptyStateResolver
import si.goat.mobile.features.bots.chat.GoatBotFullFixtures
import si.goat.mobile.features.bots.chat.GoatBotFullService
import si.goat.mobile.features.bots.chat.GoatBotFullSnapshot
import si.goat.mobile.features.bots.chat.GoatBotFullUiState
import si.goat.mobile.features.bots.chat.GoatBotFullViewModel
import si.goat.mobile.features.bots.chat.GoatBotLoadState
import si.goat.mobile.features.bots.chat.GoatBotResetMemoryCopy
import si.goat.mobile.features.bots.chat.GoatBotVoiceSupport
import si.goat.mobile.features.bots.chat.PreviewGoatBotFullService
import si.goat.mobile.features.bots.chat.UnconfiguredGoatBotFullService
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.M4CServiceError

/** The composer menu, chat starters and memory reset of GOAT Bot, and drafts a starter never overwrites. */
@OptIn(ExperimentalCoroutinesApi::class)
class Wave12F2GoatBotTest {
    private val dispatcher = StandardTestDispatcher()

    @Before fun setUp() { Dispatchers.setMain(dispatcher) }

    @After fun tearDown() { Dispatchers.resetMain() }

    private fun TestScope.loaded(service: GoatBotFullService): GoatBotFullViewModel {
        val vm = GoatBotFullViewModel(service = service, clock = { 1_700_000_000_000L })
        vm.load()
        advanceUntilIdle()
        return vm
    }

    @Test
    fun n3_09_composerMenuOrderGatingAndAndroidVoiceHidden() {
        assertTrue(
            "Beta 16 S1-04 enables Android voice dictation & LiveVoiceV2 trigger in GoatBotComposerBar",
            GoatBotVoiceSupport.TRANSCRIBER_AVAILABLE_ANDROID,
        )
        val fullSnap = GoatBotFullSnapshot(
            botName = "GOAT Bot",
            machineName = "Mac Studio (Office)",
            isOnline = true,
            entries = emptyList(),
            routines = emptyList(),
            attachmentsSupported = true,
            maxUploadBytes = 10_000_000L,
            canResetSession = true,
            canResetBotMemory = true,
        )
        assertEquals(
            listOf(
                GoatBotComposerMenuAction.PHOTO_LIBRARY,
                GoatBotComposerMenuAction.TAKE_PHOTO,
                GoatBotComposerMenuAction.CHOOSE_FILES,
                GoatBotComposerMenuAction.NEW_ROUTINE,
                GoatBotComposerMenuAction.RESET_SESSION,
                GoatBotComposerMenuAction.RESET_BOT_MEMORY,
            ),
            GoatBotComposerMenuResolver.actions(fullSnap),
        )
        assertTrue(GoatBotComposerMenuAction.RESET_BOT_MEMORY.destructive)
        assertFalse(GoatBotComposerMenuAction.RESET_SESSION.destructive)

        // When maxUploadBytes is null, Choose Files is omitted per GoatBotComposerMenu.tsx:44.
        val photosOnly = fullSnap.copy(maxUploadBytes = null)
        assertFalse(GoatBotComposerMenuAction.CHOOSE_FILES in GoatBotComposerMenuResolver.actions(photosOnly))
        assertTrue(GoatBotComposerMenuAction.PHOTO_LIBRARY in GoatBotComposerMenuResolver.actions(photosOnly))

        // When offline, no menu actions are active.
        assertTrue(GoatBotComposerMenuResolver.actions(fullSnap.copy(isOnline = false)).isEmpty())
    }

    @Test
    fun n3_09_composerHostCallsUnconfiguredFailAndPreviewFlowsWork() = runTest(dispatcher) {
        val unconfigured = UnconfiguredGoatBotFullService()
        val sampleFile = GoatBotDraftAttachment("a1", "notes.txt", "text/plain", 128L)
        listOf(
            unconfigured.uploadAttachments(listOf(sampleFile)),
            unconfigured.sendMessageWithAttachments("hi", listOf(sampleFile)),
            unconfigured.resetBotMemory(),
            unconfigured.stopActiveRun(),
            unconfigured.createRoutine("Summarize PRs"),
            unconfigured.selectModel(ComposerSelection()),
        ).forEach { result ->
            assertTrue(result is M4CResult.Failure)
            assertTrue((result as M4CResult.Failure).error is M4CServiceError.CoreBindingNotAttached)
        }

        val initial = GoatBotFullFixtures.snapshot(1_700_000_000_000L).copy(
            activeRunId = "run-42",
            availableModels = PreviewFixtures.defaultModels,
            selectedModel = ComposerSelection(),
        )
        val vm = loaded(PreviewGoatBotFullService(initial = initial, clock = { 1_700_000_000_000L }))

        // Active run with empty draft shows Stop instead of Send (GoatBotComposer.tsx:114).
        assertTrue(vm.uiState.value.showsStopAction)
        vm.updateComposer("typing")
        assertFalse("Typing a draft hides Stop and shows Send", vm.uiState.value.showsStopAction)
        vm.updateComposer("")
        assertTrue(vm.uiState.value.showsStopAction)

        // Stopping active run clears activeRunId and Stop action.
        vm.stopActiveRun()
        advanceUntilIdle()
        assertFalse(vm.uiState.value.showsStopAction)
        assertEquals(null, vm.uiState.value.snapshot!!.activeRunId)

        // Attachments enable sending even with blank text, upload + send clears attachment strip.
        vm.addAttachments(listOf(sampleFile))
        assertEquals(1, vm.uiState.value.attachments.size)
        assertTrue(vm.uiState.value.canSubmit)
        vm.send()
        advanceUntilIdle()
        assertTrue(vm.uiState.value.attachments.isEmpty())

        // New routine drafts into empty composer; refuses to clobber non-blank text and sets alert.
        vm.requestNewRoutineDraft()
        assertEquals(GoatBotDraftGuardCopy.NEW_ROUTINE_DRAFT, vm.uiState.value.composerText)
        assertFalse(vm.uiState.value.draftOccupiedAlertVisible)
        vm.requestNewRoutineDraft()
        assertTrue(vm.uiState.value.draftOccupiedAlertVisible)
        vm.dismissDraftOccupiedAlert()
        assertFalse(vm.uiState.value.draftOccupiedAlertVisible)
        vm.updateComposer("")

        // Destructive reset bot memory requires confirmation and clears notes while preserving chat & routines.
        assertTrue(vm.uiState.value.snapshot!!.memoryNotes.isNotEmpty())
        vm.requestResetBotMemory()
        assertTrue(vm.uiState.value.pendingResetMemoryConfirmation)
        vm.cancelResetBotMemory()
        assertFalse(vm.uiState.value.pendingResetMemoryConfirmation)
        assertTrue(vm.uiState.value.snapshot!!.memoryNotes.isNotEmpty())
        vm.requestResetBotMemory()
        vm.confirmResetBotMemory()
        advanceUntilIdle()
        assertFalse(vm.uiState.value.pendingResetMemoryConfirmation)
        assertTrue(vm.uiState.value.snapshot!!.memoryNotes.isEmpty())
        assertEquals(GoatBotResetMemoryCopy.RESET_SUCCESS, vm.uiState.value.statusBannerMessage)

        // Reset session clears chat entries via service.resetSession().
        assertTrue(vm.uiState.value.snapshot!!.entries.isNotEmpty())
        vm.resetSession()
        advanceUntilIdle()
        assertTrue(vm.uiState.value.snapshot!!.entries.isEmpty())

        // Model selection updates selectedModel on snapshot.
        val nextModel = ComposerSelection(modelId = "gpt-5.4", modelLabel = "GPT-5.4", effort = "High", mode = "Plan")
        vm.selectModel(nextModel)
        advanceUntilIdle()
        assertEquals(nextModel, vm.uiState.value.snapshot!!.selectedModel)
    }

    @Test
    fun n2_10_n3_15_emptyChatStartersByRoleAndAllRnAvailabilityStates() {
        val base = GoatBotFullSnapshot(
            botName = "Docs Bot",
            machineName = "Mac Studio (Office)",
            isOnline = true,
            entries = emptyList(),
            routines = emptyList(),
        )

        // 1. refusedBy takes precedence over everything (GoatBotEmptyChat.tsx:51).
        val refused = GoatBotEmptyStateResolver.resolve(
            GoatBotFullUiState(loadState = GoatBotLoadState.Loaded(base.copy(refusedBy = "Mac Studio (Office)", availability = GoatBotAvailability.CONNECTING))),
            fallbackBotName = "GOAT Bot",
        )
        assertEquals(
            GoatBotEmptyState.Message("Pair this device with Mac Studio (Office) again to send messages."),
            refused,
        )

        // 2. connecting (GoatBotEmptyChat.tsx:57).
        val connecting = GoatBotEmptyStateResolver.resolve(
            GoatBotFullUiState(loadState = GoatBotLoadState.Loaded(base.copy(availability = GoatBotAvailability.CONNECTING))),
            fallbackBotName = "GOAT Bot",
        )
        assertEquals(GoatBotEmptyState.Message(GoatBotEmptyCopy.CONNECTING), connecting)

        // 3. offline / home_offline (GoatBotEmptyChat.tsx:58-63).
        val offline = GoatBotEmptyStateResolver.resolve(
            GoatBotFullUiState(loadState = GoatBotLoadState.Loaded(base.copy(isOnline = false, availability = GoatBotAvailability.HOME_OFFLINE))),
            fallbackBotName = "GOAT Bot",
        )
        assertEquals(GoatBotEmptyState.Message(GoatBotEmptyCopy.offline("Docs Bot")), offline)

        // 4. loading (GoatBotEmptyChat.tsx:64-80).
        val loading = GoatBotEmptyStateResolver.resolve(
            GoatBotFullUiState(loadState = GoatBotLoadState.Loading),
            fallbackBotName = "GOAT Bot",
        )
        assertEquals(GoatBotEmptyState.Loading, loading)

        // 5. error (GoatBotEmptyChat.tsx:81-82).
        val error = GoatBotEmptyStateResolver.resolve(
            GoatBotFullUiState(loadState = GoatBotLoadState.Failed("timeout")),
            fallbackBotName = "Docs Bot",
        )
        assertEquals(GoatBotEmptyState.Error(GoatBotEmptyCopy.historyFailure("Docs Bot"), "timeout"), error)

        // 6. taskView (GoatBotEmptyChat.tsx:83).
        val taskView = GoatBotEmptyStateResolver.resolve(
            GoatBotFullUiState(loadState = GoatBotLoadState.Loaded(base.copy(isTaskView = true))),
            fallbackBotName = "GOAT Bot",
        )
        assertEquals(GoatBotEmptyState.Message(GoatBotEmptyCopy.TASK_VIEW), taskView)

        // 7. not ready (GoatBotEmptyChat.tsx:84).
        val notReady = GoatBotEmptyStateResolver.resolve(
            GoatBotFullUiState(loadState = GoatBotLoadState.Loaded(base.copy(availability = GoatBotAvailability.NOT_READY))),
            fallbackBotName = "GOAT Bot",
        )
        assertEquals(GoatBotEmptyState.Message(GoatBotEmptyCopy.NOT_READY), notReady)

        // 8. ready main vs member starters (GoatBotEmptyChat.tsx:39-50, 86-96).
        val mainReady = GoatBotEmptyStateResolver.resolve(
            GoatBotFullUiState(loadState = GoatBotLoadState.Loaded(base.copy(isMember = false))),
            fallbackBotName = "GOAT Bot",
        ) as GoatBotEmptyState.Ready
        assertFalse(mainReady.isMember)
        assertEquals(GoatBotEmptyCopy.mainStarters, mainReady.starters)

        val memberReady = GoatBotEmptyStateResolver.resolve(
            GoatBotFullUiState(loadState = GoatBotLoadState.Loaded(base.copy(isMember = true))),
            fallbackBotName = "GOAT Bot",
        ) as GoatBotEmptyState.Ready
        assertTrue(memberReady.isMember)
        assertEquals(GoatBotEmptyCopy.memberStarters, memberReady.starters)
        assertEquals(
            listOf("Check status", "Plan next steps", "Set up a routine", "Run a coding task"),
            memberReady.starters.map { it.label },
        )
    }

    @Test
    fun n2_10_n3_15_starterTapNeverOverwritesNonBlankDraft() = runTest(dispatcher) {
        val snap = GoatBotFullSnapshot(
            botName = "Docs Bot",
            machineName = "Mac Studio (Office)",
            isOnline = true,
            entries = emptyList(),
            routines = emptyList(),
            isMember = true,
        )
        val vm = loaded(PreviewGoatBotFullService(initial = snap, clock = { 1_700_000_000_000L }))

        // Blank / whitespace-only draft accepts starter.
        vm.updateComposer("   ")
        assertTrue(vm.tryApplyDraft(GoatBotEmptyCopy.memberStarters.first().draft))
        assertEquals(GoatBotEmptyCopy.memberStarters.first().draft, vm.uiState.value.composerText)

        // Non-blank user draft is never overwritten by another starter tap.
        vm.updateComposer("My in-progress note")
        assertFalse(vm.tryApplyDraft(GoatBotEmptyCopy.memberStarters[1].draft))
        assertEquals("My in-progress note", vm.uiState.value.composerText)
    }
}
