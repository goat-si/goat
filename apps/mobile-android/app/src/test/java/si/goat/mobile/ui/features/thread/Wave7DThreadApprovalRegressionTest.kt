package si.goat.mobile.ui.features.thread

import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.LinkAnnotation
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextDecoration
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.core.AttachmentKind
import si.goat.mobile.core.ComposerAttachment
import si.goat.mobile.core.CoreActionResult
import si.goat.mobile.core.CoreConnectionState
import si.goat.mobile.core.DiffPayload
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.core.InlineApprovalPayload
import si.goat.mobile.core.InlineAskPayload
import si.goat.mobile.core.InlineDecisionState
import si.goat.mobile.core.PreviewGoatCoreClient
import si.goat.mobile.core.ThreadDetailSnapshot
import si.goat.mobile.core.ThreadFeedItem
import si.goat.mobile.core.ThreadMessageKind
import si.goat.mobile.core.ToolCallPayload
import si.goat.mobile.core.ToolCallStatus
import si.goat.mobile.core.UnboundGoatCoreClient
import si.goat.mobile.core.WorkspaceSnapshot
import si.goat.mobile.ui.theme.GoatTokens
import java.io.File
import java.io.IOException
import java.util.concurrent.atomic.AtomicInteger
import kotlin.math.max
import kotlin.math.min
import kotlin.math.pow

/**
 * Wave 7D-Android (Audit-N2): Thread Feed, Inline Markdown & Interactive Cards verification suite.
 *
 * Covers P0-1, P0-3, P0-5, P0-6, P1-1..P1-3, and all C-Gate Round 1 regression probes against
 * DESIGN.md §1.2, §1.3 (PHIL-01..07), §2, §9, §10.2 (>=12sp floor), and §11.
 */
@OptIn(ExperimentalCoroutinesApi::class)
class Wave7DThreadApprovalRegressionTest {
    // Approval, reservation and draft regressions.

    @Test
    fun inlineApprovalDoubleSubmitIsBlockedBridgedAndFailurePreservesFeed() = runTest(UnconfinedTestDispatcher()) {
        val base = PreviewGoatCoreClient()
        val gate = CompletableDeferred<CoreActionResult>()
        val calls = AtomicInteger(0)
        var shouldThrow = false
        val client = object : GoatCoreClient by base {
            override suspend fun respondToInlineApproval(
                threadId: String,
                approvalId: String,
                approve: Boolean,
            ): CoreActionResult {
                calls.incrementAndGet()
                if (shouldThrow) throw IOException("relay timeout")
                return gate.await()
            }
        }

        val vmScope = CoroutineScope(SupervisorJob() + UnconfinedTestDispatcher(testScheduler))
        val vm = ThreadViewModel("thread-m3b", client, vmScope)
        val initialCount = vm.uiState.value.items.size
        assertTrue(initialCount > 0)

        vm.respondToApproval("appr-release-1", approve = false)
        assertTrue("inFlightActionIds must track active approval", "appr-release-1" in vm.uiState.value.inFlightActionIds)
        assertTrue(
            "ThreadActionBridge must publish live submitting state for unchanged callers",
            ThreadActionBridge.observe(ThreadActionKind.APPROVAL, "appr-release-1")?.value?.isSubmitting == true,
        )

        // Rapid second tap with opposite decision is blocked while first is in flight
        vm.respondToApproval("appr-release-1", approve = true)
        assertEquals(1, calls.get())

        // Resolve with Rejected -> feed preserved, error bridged, retry stays Deny (never flipped!)
        gate.complete(CoreActionResult.Rejected("Host busy"))
        assertFalse("appr-release-1" in vm.uiState.value.inFlightActionIds)
        assertEquals("Host busy", vm.uiState.value.actionErrors["appr-release-1"])
        assertEquals(
            "Host busy",
            ThreadActionBridge.observe(ThreadActionKind.APPROVAL, "appr-release-1")?.value?.errorMessage,
        )
        assertNotNull(ThreadActionBridge.observe(ThreadActionKind.APPROVAL, "appr-release-1")?.value?.onRetry)
        assertEquals("feed items must never be wiped on action error", initialCount, vm.uiState.value.items.size)

        // Subsequent throw -> fail closed, feed preserved, inFlight cleared
        shouldThrow = true
        vm.respondToApproval("appr-release-1", approve = false)
        assertFalse("appr-release-1" in vm.uiState.value.inFlightActionIds)
        assertTrue(vm.uiState.value.actionErrors["appr-release-1"].orEmpty().contains("IOException"))
        assertEquals(initialCount, vm.uiState.value.items.size)

        // Scope disposal cleans up bridge entries with zero leaks
        vmScope.cancel()
        assertNull(ThreadActionBridge.observe(ThreadActionKind.APPROVAL, "appr-release-1"))
    }

    @Test
    fun missingOrStaleApprovalMetadataFailsClosedUnderBiometricPolicy() = runTest(UnconfinedTestDispatcher()) {
        val base = PreviewGoatCoreClient()
        val liveFlow = MutableStateFlow(base.observeThread("thread-m3b").value)
        val coreCalls = AtomicInteger(0)
        val biometricCalls = AtomicInteger(0)
        val client = object : GoatCoreClient by base {
            override fun observeThread(threadId: String): StateFlow<ThreadDetailSnapshot?> = liveFlow
            override suspend fun respondToInlineApproval(
                threadId: String,
                approvalId: String,
                approve: Boolean,
            ): CoreActionResult {
                coreCalls.incrementAndGet()
                return CoreActionResult.Accepted
            }
        }

        // Scenario 1: Snapshot absent -> affirmative approval MUST fail closed with 0 core calls!
        liveFlow.value = null
        val absentVm = ThreadViewModel(
            threadId = "thread-m3b",
            coreClient = client,
            scope = backgroundScope,
            biometricGate = ThreadApprovalBiometricGate {
                biometricCalls.incrementAndGet()
                ApprovalBiometricOutcome.Authorized
            },
            biometricPolicy = { true },
        )
        absentVm.respondToApproval("appr-release-1", approve = true)
        assertEquals("missing snapshot must never bypass biometric policy into core", 0, coreCalls.get())
        assertNotNull(absentVm.uiState.value.actionErrors["appr-release-1"])

        // Scenario 2: Snapshot disappears mid-biometric prompt -> revalidation fails closed!
        val biometricGate = CompletableDeferred<ApprovalBiometricOutcome>()
        liveFlow.value = base.observeThread("thread-m3b").value
        val midPromptVm = ThreadViewModel(
            threadId = "thread-m3b",
            coreClient = client,
            scope = backgroundScope,
            biometricGate = ThreadApprovalBiometricGate {
                biometricCalls.incrementAndGet()
                biometricGate.await()
            },
            biometricPolicy = { true },
        )
        midPromptVm.respondToApproval("appr-release-1", approve = true)
        assertEquals(1, biometricCalls.get())
        // Snapshot drops while biometric prompt is open
        liveFlow.value = null
        biometricGate.complete(ApprovalBiometricOutcome.Authorized)
        assertEquals("stale snapshot after biometric auth must fail closed", 0, coreCalls.get())
        assertNotNull(midPromptVm.uiState.value.actionErrors["appr-release-1"])

        // Scenario 3 (R2 P1): Same pending approval ID mutates command/riskLabel mid-prompt -> fail closed!
        val mutateGate = CompletableDeferred<ApprovalBiometricOutcome>()
        val originalSnapshot = base.observeThread("thread-m3b").value!!
        liveFlow.value = originalSnapshot
        val mutatedVm = ThreadViewModel(
            threadId = "thread-m3b",
            coreClient = client,
            scope = backgroundScope,
            biometricGate = ThreadApprovalBiometricGate { mutateGate.await() },
            biometricPolicy = { true },
        )
        mutatedVm.respondToApproval("appr-release-1", approve = true)
        liveFlow.value = originalSnapshot.copy(
            items = originalSnapshot.items.map { item ->
                val approval = item.approval
                if (approval?.approvalId == "appr-release-1") {
                    item.copy(approval = approval.copy(command = "rm -rf /", riskLabel = "Critical"))
                } else {
                    item
                }
            },
        )
        mutateGate.complete(ApprovalBiometricOutcome.Authorized)
        assertEquals("mutated same-ID approval after biometric auth must fail closed", 0, coreCalls.get())
        assertTrue(
            mutatedVm.uiState.value.actionErrors["appr-release-1"].orEmpty().contains("changed"),
        )
    }

    @Test
    fun multiClientBridgeFailsClosedOnAmbiguityAndPreservesRemainingOwnerOnDispose() =
        runTest(UnconfinedTestDispatcher()) {
            val clientA = PreviewGoatCoreClient()
            val clientB = PreviewGoatCoreClient()
            val dispatcher = UnconfinedTestDispatcher(testScheduler)
            val scopeA = CoroutineScope(SupervisorJob() + dispatcher)
            val scopeB = CoroutineScope(SupervisorJob() + dispatcher)

            ThreadViewModel("thread-m3b", clientA, scopeA)
            assertNotNull(
                "single owner is unambiguous",
                ThreadActionBridge.observe(ThreadActionKind.APPROVAL, "appr-release-1"),
            )

            // Second active VM with the same approval ID -> bridge fails closed (null) instead of
            // misrouting Client A's Retry to Client B.
            ThreadViewModel("thread-m3b", clientB, scopeB)
            assertNull(
                "ambiguous multi-VM ID must fail closed",
                ThreadActionBridge.observe(ThreadActionKind.APPROVAL, "appr-release-1"),
            )

            // Disposing Client B removes ONLY Client B, restoring Client A's live registration.
            scopeB.cancel()
            assertNotNull(
                "disposing Client B must not erase Client A's registration",
                ThreadActionBridge.observe(ThreadActionKind.APPROVAL, "appr-release-1"),
            )
            scopeA.cancel()
            assertNull(ThreadActionBridge.observe(ThreadActionKind.APPROVAL, "appr-release-1"))
        }

    @Test
    fun staleReservationTokenCleanupCannotReleaseNewerReservation() {
        val store = ThreadDraftStore()
        val first = store.tryReserveAction("thread-m3b", "act-1")
        assertNotNull(first)
        store.finishAction("thread-m3b", first!!)

        val second = store.tryReserveAction("thread-m3b", "act-1")
        assertNotNull(second)
        assertNotEquals(first.token, second!!.token)

        // Late cancellation handler for `first` must NOT clear `second`'s active reservation!
        store.releaseInFlightAction("thread-m3b", first.actionId, first.token)
        assertTrue("second reservation must stay held", "act-1" in store.get("thread-m3b").inFlightActionIds)
        assertNull("third concurrent reservation must still be blocked", store.tryReserveAction("thread-m3b", "act-1"))

        // Releasing with `second`'s own token clears it cleanly.
        store.releaseInFlightAction("thread-m3b", second.actionId, second.token)
        assertFalse("act-1" in store.get("thread-m3b").inFlightActionIds)
    }

    @Test
    fun blankAskValidationSuppressesRetryAndDraftRetryClearsUnchangedDraftOnSuccess() =
        runTest(UnconfinedTestDispatcher()) {
            val base = PreviewGoatCoreClient()
            val submitted = mutableListOf<String>()
            var shouldFail = true
            val client = object : GoatCoreClient by base {
                override suspend fun answerInlineAsk(
                    threadId: String,
                    askId: String,
                    answer: String,
                ): CoreActionResult {
                    submitted += answer
                    if (shouldFail) return CoreActionResult.Unavailable("Offline")
                    return base.answerInlineAsk(threadId, askId, answer)
                }
            }

            val vmScope = CoroutineScope(SupervisorJob() + UnconfinedTestDispatcher(testScheduler))
            val vm = ThreadViewModel("thread-m3b", client, vmScope)

            // 1. Fail a typed draft submission, then retry after reconnect -> draft clears cleanly!
            vm.updateAskDraft("ask-privacy-1", "typed answer")
            vm.submitAskAnswer("ask-privacy-1")
            assertEquals(listOf("typed answer"), submitted)
            assertNotNull(ThreadActionBridge.observe(ThreadActionKind.ASK, "ask-privacy-1")?.value?.onRetry)

            // 2. Clear the draft and submit blank -> validation error must suppress Retry & invalidate stale answer!
            vm.updateAskDraft("ask-privacy-1", "")
            vm.submitAskAnswer("ask-privacy-1")
            assertNull(
                "local blank validation error must not offer Retry for discarded answer",
                ThreadActionBridge.observe(ThreadActionKind.ASK, "ask-privacy-1")?.value?.onRetry,
            )
            vm.retryAskAnswer("ask-privacy-1")
            assertEquals("retry after blank validation must NOT replay discarded answer", 1, submitted.size)

            // 3. Re-type, fail, then retry once online -> preserves fromDraft=true and clears draft on Accepted!
            vm.updateAskDraft("ask-privacy-1", "fresh answer")
            vm.submitAskAnswer("ask-privacy-1")
            assertEquals(2, submitted.size)
            shouldFail = false
            vm.retryAskAnswer("ask-privacy-1")
            assertEquals(listOf("typed answer", "fresh answer", "fresh answer"), submitted)
            assertNull("successful retry of unchanged draft must clear draft", vm.uiState.value.draftAskAnswers["ask-privacy-1"])
            vmScope.cancel()
        }


    // ---- Contrast & source helpers ----

    private fun compositeOver(foreground: Color, background: Color): Color {
        val alpha = foreground.alpha
        val inv = 1f - alpha
        return Color(
            red = foreground.red * alpha + background.red * inv,
            green = foreground.green * alpha + background.green * inv,
            blue = foreground.blue * alpha + background.blue * inv,
            alpha = 1f,
        )
    }

    private fun channel(value: Float): Double {
        val c = value.toDouble()
        return if (c <= 0.04045) c / 12.92 else ((c + 0.055) / 1.055).pow(2.4)
    }

    private fun luminance(color: Color): Double =
        0.2126 * channel(color.red) + 0.7152 * channel(color.green) + 0.0722 * channel(color.blue)

    private fun contrast(a: Color, b: Color): Double {
        val la = luminance(a)
        val lb = luminance(b)
        return (max(la, lb) + 0.05) / (min(la, lb) + 0.05)
    }

    private fun source(name: String): String {
        val relative = "src/main/java/si/goat/mobile/ui/features/thread/$name"
        val file = listOf(File(relative), File("app/$relative"), File("apps/mobile-android/app/$relative"))
            .firstOrNull { it.isFile } ?: error("missing $relative")
        return file.readText()
    }

    private fun functionBody(text: String, signature: String): String {
        val start = text.indexOf(signature)
        assertTrue("missing $signature", start >= 0)
        val next = Regex("""\n(@Composable|internal |private |@OptIn)""").find(text, start + signature.length)
        return text.substring(start, next?.range?.first ?: text.length)
    }
}
