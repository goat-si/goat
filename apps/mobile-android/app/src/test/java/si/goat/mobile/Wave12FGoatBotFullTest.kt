package si.goat.mobile

import java.time.DayOfWeek
import java.time.ZoneId
import java.time.ZonedDateTime
import java.util.Locale
import kotlinx.coroutines.CompletableDeferred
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
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import si.goat.mobile.features.bots.chat.GoatBotApprovalCopy
import si.goat.mobile.features.bots.chat.GoatBotApprovalKind
import si.goat.mobile.features.bots.chat.GoatBotApprovalOption
import si.goat.mobile.features.bots.chat.GoatBotApprovalRequest
import si.goat.mobile.features.bots.chat.GoatBotChatRow
import si.goat.mobile.features.bots.chat.GoatBotComposerRules
import si.goat.mobile.features.bots.chat.GoatBotDelivery
import si.goat.mobile.features.bots.chat.GoatBotEntry
import si.goat.mobile.features.bots.chat.GoatBotFailureReason
import si.goat.mobile.features.bots.chat.GoatBotFullService
import si.goat.mobile.features.bots.chat.GoatBotFullSnapshot
import si.goat.mobile.features.bots.chat.GoatBotFullViewModel
import si.goat.mobile.features.bots.chat.GoatBotGroupPosition
import si.goat.mobile.features.bots.chat.GoatBotProposal
import si.goat.mobile.features.bots.chat.GoatBotProposalStatus
import si.goat.mobile.features.bots.chat.GoatBotQuestionCopy
import si.goat.mobile.features.bots.chat.GoatBotRoutine
import si.goat.mobile.features.bots.chat.GoatBotRoutineFormat
import si.goat.mobile.features.bots.chat.GoatBotRoutineSchedule
import si.goat.mobile.features.bots.chat.GoatBotRunConfirmation
import si.goat.mobile.features.bots.chat.GoatBotTimeline
import si.goat.mobile.features.settings.FailClosedM4CBiometricAuthorizer
import si.goat.mobile.features.settings.M4CBiometricAuthorizer
import si.goat.mobile.features.settings.M4CBiometricOutcome
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.M4CServiceError

@OptIn(ExperimentalCoroutinesApi::class)
class Wave12FGoatBotFullTest {
    private val dispatcher = StandardTestDispatcher()
    private val utc = ZoneId.of("UTC")

    @Before fun setUp() { Dispatchers.setMain(dispatcher) }

    @After fun tearDown() { Dispatchers.resetMain() }

    @Test fun b1_timelineGroupingReceipts() {
        val base = at(2024, 6, 15, 12, 0)
        fun bot(id: String, minute: Int, proactive: Boolean = false) =
            GoatBotEntry.Bot(id, "ok", base + minute * 60_000L, proactive = proactive)
        fun user(id: String, minute: Int) =
            GoatBotEntry.User(id, "hi", base + minute * 60_000L, GoatBotDelivery.SENT)
        val grouped = GoatBotTimeline.build(listOf(bot("a", 0), bot("b", 2), bot("c", 4)), utc, base, Locale.US)
        assertEquals(listOf(GoatBotGroupPosition.FIRST, GoatBotGroupPosition.MIDDLE, GoatBotGroupPosition.LAST), pos(grouped))
        assertEquals(1, stamps(grouped).size)
        assertTrue(grouped.first() is GoatBotChatRow.DayStamp)
        val exact = GoatBotTimeline.build(listOf(bot("a", 0), bot("b", 5)), utc, base, Locale.US)
        assertEquals(listOf(GoatBotGroupPosition.FIRST, GoatBotGroupPosition.LAST), pos(exact))
        assertEquals(1, stamps(exact).size)
        val over = GoatBotTimeline.build(
            listOf(bot("a", 0), bot("b", 0).copy(createdAtMillis = base + 5 * 60_000L + 1L)),
            utc, base, Locale.US,
        )
        assertEquals(listOf(GoatBotGroupPosition.SINGLE, GoatBotGroupPosition.SINGLE), pos(over))
        assertEquals(1, stamps(over).size)
        val quarter = GoatBotTimeline.build(listOf(bot("a", 0), bot("b", 15)), utc, base, Locale.US)
        assertEquals(2, stamps(quarter).size)
        val sides = GoatBotTimeline.build(listOf(user("u", 0), bot("b", 1)), utc, base, Locale.US)
        assertEquals(listOf(GoatBotGroupPosition.SINGLE, GoatBotGroupPosition.SINGLE), pos(sides))
        assertTrue(items(sides)[0].showReceipt)
        assertFalse(items(sides)[1].showReceipt)
        val split = GoatBotTimeline.build(listOf(bot("a", 0), bot("p", 1, proactive = true)), utc, base, Locale.US)
        assertEquals(listOf(GoatBotGroupPosition.SINGLE, GoatBotGroupPosition.SINGLE), pos(split))
        val kept = GoatBotTimeline.build(
            listOf(bot("a", 0, proactive = true), bot("b", 1, proactive = true)), utc, base, Locale.US,
        )
        assertEquals(listOf(GoatBotGroupPosition.FIRST, GoatBotGroupPosition.LAST), pos(kept))
        val late = GoatBotEntry.Bot("late", "ok", at(2024, 6, 16, 0, 2))
        val changed = GoatBotTimeline.build(
            listOf(GoatBotEntry.Bot("early", "ok", at(2024, 6, 15, 23, 58)), late),
            utc, at(2024, 6, 16, 12, 0), Locale.US,
        )
        assertEquals(2, stamps(changed).size)
        assertEquals("day:2024-06-16:late", stamps(changed).last().key)
        val receipt = GoatBotTimeline.build(listOf(user("old", 0), bot("b", 1), user("new", 2)), utc, base, Locale.US)
        val users = items(receipt).filter { it.entry is GoatBotEntry.User }
        assertFalse(users[0].showReceipt)
        assertTrue(users[1].showReceipt)
        assertEquals("Waiting to send", GoatBotDelivery.QUEUED.receiptLabel("GOAT Bot", null))
        assertEquals("Sending…", GoatBotDelivery.SENDING.receiptLabel("GOAT Bot", null))
        assertEquals("Sent", GoatBotDelivery.SENT.receiptLabel("GOAT Bot", null))
        assertEquals("Delivered", GoatBotDelivery.DELIVERED.receiptLabel("GOAT Bot", null))
        assertEquals("Read 9:05 AM", GoatBotDelivery.READ.receiptLabel("GOAT Bot", "9:05 AM"))
        assertEquals("Read", GoatBotDelivery.READ.receiptLabel("GOAT Bot", null))
        assertNull(GoatBotDelivery.FAILED.receiptLabel("GOAT Bot", null))
        assertEquals("Lost connection to the computer.", GoatBotFailureReason.CONNECTION.caption)
        assertEquals("Not Delivered", GoatBotFailureReason.captionOrMissing(null))
    }

    @Test fun b2_dayLabelUsesLocaleUsAndUtc() {
        val now = at(2024, 6, 15, 15, 0)
        assertEquals("Today", GoatBotTimeline.dayLabel(at(2024, 6, 15, 9, 5), now, utc, Locale.US))
        assertEquals("Yesterday", GoatBotTimeline.dayLabel(at(2024, 6, 14, 23, 0), at(2024, 6, 15, 0, 30), utc, Locale.US))
        assertEquals("Wednesday", GoatBotTimeline.dayLabel(at(2024, 6, 12, 9, 5), now, utc, Locale.US))
        assertEquals("Sat, Jun 1", GoatBotTimeline.dayLabel(at(2024, 6, 1, 9, 5), now, utc, Locale.US))
        assertEquals("Thu, Jun 15, 2023", GoatBotTimeline.dayLabel(at(2023, 6, 15, 9, 5), now, utc, Locale.US))
        assertEquals("Today 9:05 AM", GoatBotTimeline.stampLabel(at(2024, 6, 15, 9, 5), now, utc, Locale.US))
        assertEquals("Yesterday 9:05 AM", GoatBotTimeline.stampLabel(at(2024, 6, 14, 9, 5), now, utc, Locale.US))
        assertEquals("Sat, Jun 1 at 9:05 AM", GoatBotTimeline.stampLabel(at(2024, 6, 1, 9, 5), now, utc, Locale.US))
        assertEquals("Thu, Jun 15, 2023 at 9:05 AM", GoatBotTimeline.stampLabel(at(2023, 6, 15, 9, 5), now, utc, Locale.US))
        assertFalse(GoatBotTimeline.stampLabel(at(2024, 6, 12, 9, 5), now, utc, Locale.US).contains(" at "))
    }

    @Test fun b3_composerBlankOfflineOversizeDoubleSendAndClear() = runTest(dispatcher) {
        assertFalse(GoatBotComposerRules.canSubmit("   ", true))
        assertTrue(GoatBotComposerRules.canSubmit("  hi ", true))
        assertFalse(GoatBotComposerRules.canSubmit("hi", false))
        assertFalse(GoatBotComposerRules.isOversize("x".repeat(65_536)))
        val huge = "x".repeat(65_537)
        assertTrue(GoatBotComposerRules.isOversize(huge))
        assertEquals("Message is too long (65 KB / 64 KB max). Shorten it before sending.", GoatBotComposerRules.oversizeMessage(huge))
        assertTrue(GoatBotComposerRules.isClearCommand("  /CLEAR  "))
        assertFalse(GoatBotComposerRules.isClearCommand("/clear now"))
        assertEquals("Message GOAT Bot", GoatBotComposerRules.placeholder("GOAT Bot"))
        val service = RecordingGoatBotService(snap())
        val vm = loaded(service)
        vm.updateComposer("   ")
        assertFalse(vm.uiState.value.canSubmit)
        vm.send(); advanceUntilIdle()
        assertEquals(0, service.sendCount)
        vm.updateComposer(huge)
        assertFalse(vm.uiState.value.canSubmit)
        vm.send(); advanceUntilIdle()
        assertEquals(0, service.sendCount)
        vm.updateComposer("  hi ")
        assertTrue(vm.uiState.value.canSubmit)
        vm.send(); advanceUntilIdle()
        assertEquals(1, service.sendCount)
        assertEquals("hi", service.lastSent)
        assertEquals("", vm.uiState.value.composerText)
        service.sendResult = M4CResult.Failure(M4CServiceError.Offline("offline"))
        vm.updateComposer("stay")
        vm.send(); advanceUntilIdle()
        assertEquals("stay", vm.uiState.value.composerText)
        service.sendResult = null
        val gate = CompletableDeferred<Unit>()
        service.sendGate = gate
        vm.updateComposer("again")
        vm.send()
        assertTrue(vm.uiState.value.isSending)
        vm.send()
        gate.complete(Unit)
        advanceUntilIdle()
        assertEquals(3, service.sendCount)
        assertEquals("again", service.lastSent)
        vm.updateComposer("/CLEAR")
        vm.send(); advanceUntilIdle()
        assertEquals(1, service.resetCount)
        assertEquals(3, service.sendCount)
        assertEquals("", vm.uiState.value.composerText)
        service.snapshot = service.snapshot.copy(isOnline = false)
        vm.load(); advanceUntilIdle()
        vm.updateComposer("hi")
        assertFalse(vm.uiState.value.canSubmit)
        vm.send(); advanceUntilIdle()
        assertEquals(3, service.sendCount)
    }

    @Test fun b4_failClosedApprovalKeepsTheCard() = runTest(dispatcher) {
        val request = approval()
        val service = RecordingGoatBotService(snap(listOf(approvalRow(request))))
        val vm = loaded(service)
        vm.respondToApproval(request.requestId, "accept")
        advanceUntilIdle()
        assertEquals("Biometric authentication is required to approve this action.", vm.uiState.value.actionErrorMessage)
        assertFalse(request.requestId in vm.uiState.value.closedApprovalIds)
        assertEquals(0, service.respondCount)
        assertEquals(0, service.readCount)
        assertTrue(vm.uiState.value.snapshot!!.entries.any { it is GoatBotEntry.Approval })
    }

    @Test fun b5_doubleTapAuthorizesAndRespondsOnce() = runTest(dispatcher) {
        val request = approval()
        val gate = CompletableDeferred<Unit>()
        val authorizer = ScriptedAuthorizer(M4CBiometricOutcome.Authorized, gate)
        val service = RecordingGoatBotService(snap(listOf(approvalRow(request))))
        service.readResult = M4CResult.Success(request)
        val vm = loaded(service, authorizer)
        vm.respondToApproval(request.requestId, "accept")
        assertEquals(request.requestId, vm.uiState.value.respondingApprovalId)
        vm.respondToApproval(request.requestId, "accept")
        gate.complete(Unit)
        advanceUntilIdle()
        assertEquals(1, authorizer.calls)
        assertEquals(1, service.respondCount)
        assertEquals(1, service.readCount)
        assertEquals("accept", service.lastOptionId)
    }

    @Test fun b6_approvalOutcomes() = runTest(dispatcher) {
        val request = approval()
        val cancelledService = RecordingGoatBotService(snap(listOf(approvalRow(request))))
        val cancelledAuth = ScriptedAuthorizer(M4CBiometricOutcome.Cancelled)
        val cancelled = loaded(cancelledService, cancelledAuth)
        cancelled.respondToApproval(request.requestId, "accept")
        advanceUntilIdle()
        assertEquals(GoatBotApprovalCopy.BIOMETRIC_CANCELLED, cancelled.uiState.value.actionErrorMessage)
        assertEquals(1, cancelledAuth.calls)
        assertEquals(0, cancelledService.respondCount)
        val deniedService = RecordingGoatBotService(snap(listOf(approvalRow(request))))
        val denied = loaded(deniedService, ScriptedAuthorizer(M4CBiometricOutcome.Denied("Not recognized.")))
        denied.respondToApproval(request.requestId, "accept")
        advanceUntilIdle()
        assertEquals("Not recognized.", denied.uiState.value.actionErrorMessage)
        assertEquals(0, deniedService.respondCount)
        val changedService = RecordingGoatBotService(snap(listOf(approvalRow(request))))
        changedService.readResult = M4CResult.Success(null)
        val changed = loaded(changedService, ScriptedAuthorizer(M4CBiometricOutcome.Authorized))
        changed.respondToApproval(request.requestId, "accept")
        advanceUntilIdle()
        assertEquals(GoatBotApprovalCopy.changed(request.requestId), changed.uiState.value.actionErrorMessage)
        assertEquals(0, changedService.respondCount)
        assertEquals(1, changedService.readCount)
        val unknownService = RecordingGoatBotService(snap(listOf(approvalRow(request))))
        val unknownAuth = ScriptedAuthorizer(M4CBiometricOutcome.Authorized)
        val unknown = loaded(unknownService, unknownAuth)
        unknown.respondToApproval("missing", "accept")
        advanceUntilIdle()
        assertEquals(GoatBotApprovalCopy.unknown("missing"), unknown.uiState.value.actionErrorMessage)
        assertEquals(0, unknownAuth.calls)
        assertEquals(0, unknownService.respondCount)
        val declineService = RecordingGoatBotService(snap(listOf(approvalRow(request))))
        val declineAuth = ScriptedAuthorizer(M4CBiometricOutcome.Authorized)
        val decline = loaded(declineService, declineAuth)
        decline.respondToApproval(request.requestId, "decline")
        advanceUntilIdle()
        assertEquals(0, declineAuth.calls)
        assertEquals(1, declineService.respondCount)
        assertEquals(0, declineService.readCount)
        val other = approval("apr-2")
        val notFoundService = RecordingGoatBotService(snap(listOf(approvalRow(request), approvalRow(other))))
        notFoundService.readResult = M4CResult.Success(request)
        notFoundService.respondResult = M4CResult.Failure(M4CServiceError.NotFound("Approval request"))
        val notFound = loaded(notFoundService, ScriptedAuthorizer(M4CBiometricOutcome.Authorized))
        notFound.respondToApproval(request.requestId, "accept")
        advanceUntilIdle()
        assertTrue(request.requestId in notFound.uiState.value.closedApprovalIds)
        assertFalse(other.requestId in notFound.uiState.value.closedApprovalIds)
    }

    @Test fun b7_fallbackOptionSets() {
        val command = approval()
        assertEquals(listOf("Allow once", "Allow session", "Decline"), command.effectiveOptions.map { it.label })
        assertEquals(listOf(true, true, false), command.effectiveOptions.map { it.approves })
        assertEquals("Approval needed", command.presentation.badge)
        assertEquals("Run a command", command.presentation.title)
        assertEquals(listOf("Allow once", "Decline"), approval(detail = "this exact single call only").effectiveOptions.map { it.label })
        assertEquals(listOf("accept", "decline"), approval(detail = "code-cell").effectiveOptions.map { it.id })
        val signIn = approval(kind = GoatBotApprovalKind.SIGN_IN)
        assertEquals("Sign-in required", signIn.presentation.badge)
        assertEquals("Sign in", signIn.presentation.title)
        assertEquals(listOf("Continue", "Cancel"), signIn.effectiveOptions.map { it.label })
        assertEquals(listOf(true, false), signIn.effectiveOptions.map { it.approves })
        val paused = approval(kind = GoatBotApprovalKind.COMPUTER_USE_PAUSED)
        assertEquals("Computer use paused", paused.presentation.badge)
        assertEquals("Resume computer use", paused.presentation.title)
        assertEquals(listOf("Resume", "Keep paused"), paused.effectiveOptions.map { it.label })
        val permission = approval(kind = GoatBotApprovalKind.COMPUTER_USE_PERMISSION)
        assertEquals("Computer use permission", permission.presentation.badge)
        assertEquals("Permission required", permission.presentation.title)
        assertEquals(listOf("Check again", "Not now"), permission.effectiveOptions.map { it.label })
        assertEquals(listOf(true, false), permission.effectiveOptions.map { it.approves })
        val computer = GoatBotApprovalRequest("cua_9", GoatBotApprovalKind.COMMAND, appName = "Computer use: Notes")
        assertEquals("Computer use approval", computer.presentation.badge)
        assertEquals("Notes", computer.presentation.title)
        assertEquals(listOf("Allow once", "Always allow this session", "Decline"), computer.effectiveOptions.map { it.label })
        assertEquals(listOf("Allow once", "Decline"), computer.copy(detail = "this exact single call only").effectiveOptions.map { it.label })
        val pattern = GoatBotApprovalRequest("cua_pause", GoatBotApprovalKind.COMMAND, detail = "paused, you used the screen")
        assertEquals("Computer use paused", pattern.presentation.badge)
        val custom = GoatBotApprovalOption("custom", "Ship it", true)
        assertEquals(listOf(custom), approval(options = listOf(custom)).effectiveOptions)
        assertEquals("Read a file", approval(kind = GoatBotApprovalKind.FILE_READ).presentation.title)
    }

    @Test fun b8_proposalAndAnswerQuestion() = runTest(dispatcher) {
        val now = 1_700_000_000_000L
        val pending = proposal("p1", GoatBotProposalStatus.PENDING, now + 60_000)
        assertTrue(pending.isOpen(now))
        assertEquals("Awaiting review", pending.closedLabel(now))
        val expired = pending.copy(expiresAtMillis = now)
        assertFalse(expired.isOpen(now))
        assertEquals("Expired", expired.closedLabel(now))
        assertEquals("Accepted", pending.copy(status = GoatBotProposalStatus.ACCEPTED).closedLabel(now))
        assertEquals("Dismissed", pending.copy(status = GoatBotProposalStatus.DISMISSED).closedLabel(now))
        val gate = CompletableDeferred<Unit>()
        val service = RecordingGoatBotService(snap(listOf(GoatBotEntry.Proposal("row", 1L, pending))))
        service.resolveGate = gate
        val vm = loaded(service)
        vm.resolveProposal("p1", true)
        assertTrue("p1" in vm.uiState.value.savingProposalIds)
        vm.resolveProposal("p1", false)
        gate.complete(Unit)
        advanceUntilIdle()
        assertEquals(1, service.resolveCount)
        assertEquals(GoatBotProposalStatus.ACCEPTED, vm.uiState.value.settledProposals["p1"])
        val failing = RecordingGoatBotService(snap(listOf(GoatBotEntry.Proposal("row", 1L, pending))))
        failing.resolveResult = M4CResult.Failure(M4CServiceError.ValidationFailed("nope"))
        val failed = loaded(failing)
        failed.resolveProposal("p1", false)
        advanceUntilIdle()
        assertNull(failed.uiState.value.settledProposals["p1"])
        assertEquals("Couldn't resolve proposal: nope", failed.uiState.value.actionErrorMessage)
        val question = GoatBotEntry.Bot("q1", "Which?", now, options = listOf("First", "Second"))
        assertTrue(question.isQuestionOpen)
        assertEquals("B. Second", GoatBotQuestionCopy.choiceLabel(1, "Second"))
        val asking = RecordingGoatBotService(snap(listOf(question)))
        val ask = loaded(asking)
        ask.answerQuestion("q1", 1)
        advanceUntilIdle()
        assertEquals("q1" to 1, asking.lastAnswer)
        val picked = ask.uiState.value.snapshot!!.entries.filterIsInstance<GoatBotEntry.Bot>().single()
        assertEquals(1, picked.answerIndex)
        assertFalse(picked.isQuestionOpen)
    }

    @Test fun b9_routineSortNextLastAndSchedule() {
        val now = 5_000L
        val weekdays = setOf(DayOfWeek.MONDAY, DayOfWeek.TUESDAY, DayOfWeek.WEDNESDAY, DayOfWeek.THURSDAY, DayOfWeek.FRIDAY)
        val rows = listOf(
            routine("z", "Zebra", GoatBotRoutineSchedule.Interval(60_000), next = 100),
            routine("a", "alpha", GoatBotRoutineSchedule.Interval(60_000), next = 100),
            routine("A", "Alpha", GoatBotRoutineSchedule.Interval(60_000), next = 100),
            routine("e", "Early", GoatBotRoutineSchedule.Interval(60_000), next = 500),
            routine("m", "Mid", GoatBotRoutineSchedule.Calendar(emptySet(), 9, 0), next = null),
            routine("d", "Aaa", GoatBotRoutineSchedule.Interval(60_000), enabled = false, next = 1),
        )
        assertEquals(listOf("alpha", "Alpha", "Zebra", "Early", "Mid", "Aaa"), GoatBotRoutineFormat.sort(rows).map { it.title })
        assertEquals("Paused", GoatBotRoutineFormat.nextText(routine("p", "P", GoatBotRoutineSchedule.Webhook, enabled = false), now))
        assertEquals("Listening", GoatBotRoutineFormat.nextText(routine("w", "H", GoatBotRoutineSchedule.Webhook, next = now + 10), now))
        val bare = routine("u", "None", GoatBotRoutineSchedule.Interval(60_000))
        assertEquals("Not scheduled", GoatBotRoutineFormat.nextText(bare, now))
        assertEquals("Next run due", GoatBotRoutineFormat.nextText(bare.copy(nextRunAtMillis = now + 60_000), now))
        val under = GoatBotRoutineFormat.nextText(bare.copy(nextRunAtMillis = now + 30_000), now)
        assertEquals("Next run due", under)
        assertFalse(under.contains("under a minute"))
        assertEquals("Next run in 5m", GoatBotRoutineFormat.nextText(bare.copy(nextRunAtMillis = now + 5 * 60_000), now))
        assertEquals("Not run yet", GoatBotRoutineFormat.lastText(bare, now))
        assertEquals("Last run just now · completed", GoatBotRoutineFormat.lastText(bare.copy(lastRunAtMillis = now, lastRunLabel = "Completed"), now))
        assertEquals(
            "Last run 5m ago · failed: disk full",
            GoatBotRoutineFormat.lastText(bare.copy(lastRunAtMillis = now - 5 * 60_000, lastRunLabel = "Failed", lastError = "disk full\nmore"), now),
        )
        assertEquals("On webhook", GoatBotRoutineFormat.scheduleText(GoatBotRoutineSchedule.Webhook))
        assertEquals("Every 15 min", GoatBotRoutineFormat.scheduleText(GoatBotRoutineSchedule.Interval(15 * 60_000)))
        assertEquals("Every 45 sec", GoatBotRoutineFormat.scheduleText(GoatBotRoutineSchedule.Interval(45_000)))
        assertEquals("Weekdays at 9:00 AM", GoatBotRoutineFormat.scheduleText(GoatBotRoutineSchedule.Calendar(weekdays, 9, 0)))
        assertEquals("Daily at 9:00 AM", GoatBotRoutineFormat.scheduleText(GoatBotRoutineSchedule.Calendar(emptySet(), 9, 0)))
        assertEquals("Mon, Wed at 9:00 AM", GoatBotRoutineFormat.scheduleText(GoatBotRoutineSchedule.Calendar(setOf(DayOfWeek.WEDNESDAY, DayOfWeek.MONDAY), 9, 0)))
    }

    @Test fun b10_runNowConfirmation() = runTest(dispatcher) {
        val digest = routine("digest", "Digest", GoatBotRoutineSchedule.Interval(60_000), next = 10)
        val hook = routine("hook", "Hook", GoatBotRoutineSchedule.Webhook)
        val service = RecordingGoatBotService(snap(routines = listOf(digest, hook)))
        val vm = loaded(service)
        vm.requestRunRoutine("digest")
        val pending = vm.uiState.value.pendingRunConfirmation
        assertEquals("Run routine on Mac Studio (Office)?", pending?.title)
        assertEquals("Start “Digest” now on Mac Studio (Office)?", pending?.message)
        assertEquals("Run on Mac Studio (Office)", pending?.confirmLabel)
        assertEquals("Cancel", pending?.cancelLabel)
        assertEquals(0, service.runCount)
        vm.confirmRunRoutine(GoatBotRunConfirmation("other", "Digest", "Mac Studio (Office)"))
        assertEquals(pending, vm.uiState.value.pendingRunConfirmation)
        vm.cancelRunRoutine()
        assertNull(vm.uiState.value.pendingRunConfirmation)
        assertEquals(0, service.runCount)
        val gate = CompletableDeferred<Unit>()
        service.runGate = gate
        vm.requestRunRoutine("digest")
        val confirm = vm.uiState.value.pendingRunConfirmation!!
        vm.confirmRunRoutine(confirm)
        assertTrue("digest" in vm.uiState.value.runningRoutineIds)
        vm.confirmRunRoutine(confirm)
        gate.complete(Unit)
        advanceUntilIdle()
        assertEquals(1, service.runCount)
        assertNull(vm.uiState.value.statusBannerMessage)
        vm.requestRunRoutine("hook")
        assertNull(vm.uiState.value.pendingRunConfirmation)
        assertEquals(1, service.runCount)
        service.runResult = M4CResult.Failure(M4CServiceError.RpcFailure("boom"))
        vm.requestRunRoutine("digest")
        vm.confirmRunRoutine(vm.uiState.value.pendingRunConfirmation!!)
        advanceUntilIdle()
        assertEquals("Couldn't run this routine: boom", vm.uiState.value.actionErrorMessage)
        assertNull(vm.uiState.value.statusBannerMessage)
    }

    @Test fun b11_pauseAndResumeFailureKeepTheFlag() = runTest(dispatcher) {
        val enabled = routine("r", "Digest", GoatBotRoutineSchedule.Interval(60_000))
        val pausing = RecordingGoatBotService(snap(routines = listOf(enabled)))
        pausing.toggleResult = M4CResult.Failure(M4CServiceError.RpcFailure("offline"))
        val pauseVm = loaded(pausing)
        pauseVm.setRoutineEnabled("r", false)
        advanceUntilIdle()
        assertTrue(pauseVm.uiState.value.snapshot!!.routines.single().enabled)
        assertEquals("Couldn't pause this routine: offline", pauseVm.uiState.value.actionErrorMessage)
        val resuming = RecordingGoatBotService(snap(routines = listOf(enabled.copy(enabled = false))))
        resuming.toggleResult = M4CResult.Failure(M4CServiceError.RpcFailure("offline"))
        val resumeVm = loaded(resuming)
        resumeVm.setRoutineEnabled("r", true)
        advanceUntilIdle()
        assertFalse(resumeVm.uiState.value.snapshot!!.routines.single().enabled)
        assertEquals("Couldn't resume this routine: offline", resumeVm.uiState.value.actionErrorMessage)
    }

    @Test fun b12_screensFormatRelativeTimesWithTheInjectedClock() = runTest(dispatcher) {
        val now = 1_700_000_000_000L
        val digest = routine("r", "Digest", GoatBotRoutineSchedule.Interval(60_000), next = now + 3 * 3_600_000L)
        val vm = loaded(RecordingGoatBotService(snap(routines = listOf(digest))))
        val state = vm.uiState.value
        assertEquals(now, state.nowMillis)
        assertEquals("Next run in 3h", GoatBotRoutineFormat.nextText(state.visibleRoutines.single(), state.nowMillis))
    }

    private fun TestScope.loaded(
        service: GoatBotFullService,
        authorizer: M4CBiometricAuthorizer = FailClosedM4CBiometricAuthorizer(),
    ): GoatBotFullViewModel {
        val model = GoatBotFullViewModel(service, authorizer, { 1_700_000_000_000L }, utc, Locale.US)
        model.load()
        advanceUntilIdle()
        return model
    }

    private fun at(year: Int, month: Int, day: Int, hour: Int, minute: Int): Long =
        ZonedDateTime.of(year, month, day, hour, minute, 0, 0, utc).toInstant().toEpochMilli()

    private fun items(rows: List<GoatBotChatRow>) = rows.filterIsInstance<GoatBotChatRow.Item>()
    private fun stamps(rows: List<GoatBotChatRow>) = rows.filterIsInstance<GoatBotChatRow.DayStamp>()
    private fun pos(rows: List<GoatBotChatRow>) = items(rows).map { it.position }

    private fun approval(
        id: String = "apr-1",
        kind: GoatBotApprovalKind = GoatBotApprovalKind.COMMAND,
        appName: String = "",
        detail: String = "",
        options: List<GoatBotApprovalOption> = emptyList(),
    ) = GoatBotApprovalRequest(id, kind, appName, detail, options = options)

    private fun approvalRow(request: GoatBotApprovalRequest) =
        GoatBotEntry.Approval("entry-${request.requestId}", 1L, request)

    private fun proposal(id: String, status: GoatBotProposalStatus, expiresAt: Long) = GoatBotProposal(
        id, "Helper", "Helps", "Because", null, status, expiresAt,
    )

    private fun snap(
        entries: List<GoatBotEntry> = emptyList(),
        routines: List<GoatBotRoutine> = emptyList(),
    ) = GoatBotFullSnapshot("GOAT Bot", "Mac Studio (Office)", true, entries, routines)

    private fun routine(
        id: String,
        title: String,
        schedule: GoatBotRoutineSchedule,
        enabled: Boolean = true,
        next: Long? = null,
    ) = GoatBotRoutine(id, title, "Do $title", enabled, schedule, next, null, null, false, null)
}

private class ScriptedAuthorizer(
    private val outcome: M4CBiometricOutcome,
    private val gate: CompletableDeferred<Unit>? = null,
) : M4CBiometricAuthorizer {
    var calls = 0
    override suspend fun authorize(reason: String): M4CBiometricOutcome {
        calls += 1
        gate?.await()
        return outcome
    }
}

private class RecordingGoatBotService(initial: GoatBotFullSnapshot) : GoatBotFullService {
    var snapshot = initial
    var sendCount = 0
    var resetCount = 0
    var respondCount = 0
    var readCount = 0
    var runCount = 0
    var resolveCount = 0
    var lastSent: String? = null
    var lastOptionId: String? = null
    var lastAnswer: Pair<String, Int>? = null
    var sendResult: M4CResult<GoatBotFullSnapshot>? = null
    var sendGate: CompletableDeferred<Unit>? = null
    var respondResult: M4CResult<GoatBotFullSnapshot>? = null
    var readResult: M4CResult<GoatBotApprovalRequest?>? = null
    var runResult: M4CResult<GoatBotFullSnapshot>? = null
    var runGate: CompletableDeferred<Unit>? = null
    var resolveResult: M4CResult<GoatBotFullSnapshot>? = null
    var resolveGate: CompletableDeferred<Unit>? = null
    var toggleResult: M4CResult<GoatBotFullSnapshot>? = null

    override suspend fun loadSnapshot() = M4CResult.Success(snapshot)

    override suspend fun sendMessage(text: String): M4CResult<GoatBotFullSnapshot> {
        sendCount += 1
        lastSent = text
        sendGate?.await()
        return sendResult ?: M4CResult.Success(snapshot)
    }

    override suspend fun resetSession(): M4CResult<GoatBotFullSnapshot> {
        resetCount += 1
        return M4CResult.Success(snapshot)
    }

    override suspend fun readApproval(requestId: String): M4CResult<GoatBotApprovalRequest?> {
        readCount += 1
        return readResult ?: M4CResult.Success(null)
    }

    override suspend fun respondToApproval(requestId: String, optionId: String): M4CResult<GoatBotFullSnapshot> {
        respondCount += 1
        lastOptionId = optionId
        return respondResult ?: M4CResult.Success(snapshot)
    }

    override suspend fun resolveProposal(proposalId: String, accept: Boolean): M4CResult<GoatBotFullSnapshot> {
        resolveCount += 1
        resolveGate?.await()
        resolveResult?.let { return it }
        snapshot = snapshot.copy(entries = snapshot.entries.map { entry ->
            if (entry is GoatBotEntry.Proposal && entry.proposal.proposalId == proposalId) {
                entry.copy(proposal = entry.proposal.copy(status = if (accept) GoatBotProposalStatus.ACCEPTED else GoatBotProposalStatus.DISMISSED))
            } else entry
        })
        return M4CResult.Success(snapshot)
    }

    override suspend fun answerQuestion(messageId: String, optionIndex: Int): M4CResult<GoatBotFullSnapshot> {
        lastAnswer = messageId to optionIndex
        snapshot = snapshot.copy(entries = snapshot.entries.map { entry ->
            if (entry is GoatBotEntry.Bot && entry.id == messageId) entry.copy(answerIndex = optionIndex) else entry
        })
        return M4CResult.Success(snapshot)
    }

    override suspend fun setRoutineEnabled(routineId: String, enabled: Boolean) =
        toggleResult ?: M4CResult.Success(snapshot)

    override suspend fun runRoutineNow(routineId: String): M4CResult<GoatBotFullSnapshot> {
        runCount += 1
        runGate?.await()
        return runResult ?: M4CResult.Success(snapshot)
    }
}
