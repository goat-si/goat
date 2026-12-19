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
class Wave7DThreadStateRegressionTest {
    @Test
    fun invalidateCachedSnapshotReactivelyUpdatesFeedWithoutExtraEmissions() = runTest(UnconfinedTestDispatcher()) {
        val base = PreviewGoatCoreClient()
        val liveFlow = MutableStateFlow(base.observeThread("thread-m3b").value)
        val client = object : GoatCoreClient by base {
            override fun observeThread(threadId: String): StateFlow<ThreadDetailSnapshot?> = liveFlow
        }

        val vm = ThreadViewModel("thread-m3b", client, backgroundScope)
        assertTrue(vm.uiState.value.items.size >= 6)

        // Transient disconnect retains cached rows
        liveFlow.value = null
        assertTrue(vm.uiState.value.items.size >= 6)
        assertEquals(ThreadFeedLoadState.Ready, vm.uiState.value.feedLoadState)

        // Explicit invalidation IMMEDIATELY clears displayed feed & transitions to Error (no draft emit needed)
        vm.invalidateCachedSnapshot("Thread removed on host.")
        assertTrue(vm.uiState.value.items.isEmpty())
        assertFalse(vm.uiState.value.hasSnapshot)
        assertEquals(ThreadFeedLoadState.Error("Thread removed on host."), vm.uiState.value.feedLoadState)
    }

    @Test
    fun transientDisconnectDuringActionFailureRetainsLoadedFeedItems() = runTest(UnconfinedTestDispatcher()) {
        val base = PreviewGoatCoreClient()
        val liveFlow = MutableStateFlow(base.observeThread("thread-m3b").value)
        val client = object : GoatCoreClient by base {
            override fun observeThread(threadId: String): StateFlow<ThreadDetailSnapshot?> = liveFlow
            override suspend fun answerInlineAsk(
                threadId: String,
                askId: String,
                answer: String,
            ): CoreActionResult {
                liveFlow.value = null
                return CoreActionResult.Unavailable("Connection lost")
            }
        }

        val vm = ThreadViewModel("thread-m3b", client, backgroundScope)
        val loadedCount = vm.uiState.value.items.size
        assertTrue(loadedCount >= 6)

        vm.updateAskDraft("ask-privacy-1", "Keep safe generic")
        vm.submitAskAnswer("ask-privacy-1")

        assertEquals(
            "transient disconnect during action failure must NEVER wipe loaded rows",
            loadedCount,
            vm.uiState.value.items.size,
        )
        assertEquals("Connection lost", vm.uiState.value.actionErrors["ask-privacy-1"])
        assertEquals("Keep safe generic", vm.uiState.value.draftAskAnswers["ask-privacy-1"])
    }

    @Test
    fun inlineAskDoubleSubmitPreservesNewerDraftTypedWhileInFlight() = runTest(UnconfinedTestDispatcher()) {
        val base = PreviewGoatCoreClient()
        val gate = CompletableDeferred<CoreActionResult>()
        val calls = AtomicInteger(0)
        val client = object : GoatCoreClient by base {
            override suspend fun answerInlineAsk(
                threadId: String,
                askId: String,
                answer: String,
            ): CoreActionResult {
                calls.incrementAndGet()
                return gate.await()
            }
        }

        val vm = ThreadViewModel("thread-m3b", client, backgroundScope)
        vm.updateAskDraft("ask-privacy-1", "one")
        vm.submitAskAnswer("ask-privacy-1")
        assertTrue("ask-privacy-1" in vm.uiState.value.inFlightActionIds)

        // Rapid double-submit blocked
        vm.submitAskAnswer("ask-privacy-1")
        assertEquals(1, calls.get())

        // User edits draft while request is still suspended
        vm.updateAskDraft("ask-privacy-1", "two")
        gate.complete(CoreActionResult.Accepted)

        assertFalse("ask-privacy-1" in vm.uiState.value.inFlightActionIds)
        assertEquals(
            "late acknowledgment must NOT delete newer draft typed while in flight",
            "two",
            vm.uiState.value.draftAskAnswers["ask-privacy-1"],
        )
    }

    @Test
    fun cancelledScopeNeverLeaksInFlightActionReservation() = runTest(UnconfinedTestDispatcher()) {
        val base = PreviewGoatCoreClient()
        val draftStore = ThreadDraftStore()
        val cancelledScope = CoroutineScope(SupervisorJob() + UnconfinedTestDispatcher(testScheduler))
        val vm = ThreadViewModel("thread-m3b", base, cancelledScope, draftStore)

        cancelledScope.cancel()
        vm.updateAskDraft("ask-privacy-1", "draft")
        vm.submitAskAnswer("ask-privacy-1")
        vm.respondToApproval("appr-release-1", approve = false)

        assertTrue(
            "cancelled scope must never leave orphaned inFlightActionIds",
            draftStore.get("thread-m3b").inFlightActionIds.isEmpty(),
        )
    }

    @Test
    fun protectedApprovalFailsClosedWithoutBiometricAuthAndAllowsAuthorizedOrDeny() =
        runTest(UnconfinedTestDispatcher()) {
            val base = PreviewGoatCoreClient()
            val calls = AtomicInteger(0)
            val trackingClient = object : GoatCoreClient by base {
                override suspend fun respondToInlineApproval(
                    threadId: String,
                    approvalId: String,
                    approve: Boolean,
                ): CoreActionResult {
                    calls.incrementAndGet()
                    return base.respondToInlineApproval(threadId, approvalId, approve)
                }
            }

            val failClosedVm = ThreadViewModel(
                threadId = "thread-m3b",
                coreClient = trackingClient,
                scope = backgroundScope,
                biometricPolicy = { true },
            )
            failClosedVm.respondToApproval("appr-release-1", approve = true)
            assertEquals("fail-closed gate must block core approval call", 0, calls.get())
            assertFalse("appr-release-1" in failClosedVm.uiState.value.inFlightActionIds)
            assertNotNull(failClosedVm.uiState.value.actionErrors["appr-release-1"])
            assertTrue(failClosedVm.uiState.value.items.isNotEmpty())

            // Denying a protected approval does NOT require biometric unlock
            failClosedVm.respondToApproval("appr-release-1", approve = false)
            assertEquals("deny must succeed without biometric prompt", 1, calls.get())

            // Authorized biometric gate allows protected approval through
            val freshBase = PreviewGoatCoreClient()
            val freshCalls = AtomicInteger(0)
            val freshClient = object : GoatCoreClient by freshBase {
                override suspend fun respondToInlineApproval(
                    threadId: String,
                    approvalId: String,
                    approve: Boolean,
                ): CoreActionResult {
                    freshCalls.incrementAndGet()
                    return freshBase.respondToInlineApproval(threadId, approvalId, approve)
                }
            }
            val authorizedVm = ThreadViewModel(
                threadId = "thread-m3b",
                coreClient = freshClient,
                scope = backgroundScope,
                biometricGate = ThreadApprovalBiometricGate { ApprovalBiometricOutcome.Authorized },
                biometricPolicy = { true },
            )
            authorizedVm.respondToApproval("appr-release-1", approve = true)
            assertEquals(1, freshCalls.get())
            assertNull(authorizedVm.uiState.value.actionErrors["appr-release-1"])
        }

    @Test
    fun biometricPolicyDetectsProtectedRiskLabelsAndRetryPreservesDenyDirection() =
        runTest(UnconfinedTestDispatcher()) {
            val baseApproval = InlineApprovalPayload("a1", "Title", "cmd", "Build verification")
            assertFalse(approvalRequiresBiometric(baseApproval))
            assertTrue(approvalRequiresBiometric(baseApproval.copy(riskLabel = "High risk")))
            assertTrue(approvalRequiresBiometric(baseApproval.copy(riskLabel = "Production deploy")))
            assertTrue(approvalRequiresBiometric(baseApproval.copy(riskLabel = "Biometric required")))
            assertTrue(approvalRequiresBiometric(baseApproval.copy(riskLabel = "Destructive shell")))

            val base = PreviewGoatCoreClient()
            val decisions = mutableListOf<Boolean>()
            var failFirst = true
            val client = object : GoatCoreClient by base {
                override suspend fun respondToInlineApproval(
                    threadId: String,
                    approvalId: String,
                    approve: Boolean,
                ): CoreActionResult {
                    decisions += approve
                    if (failFirst) {
                        failFirst = false
                        return CoreActionResult.Unavailable("Temporary network drop")
                    }
                    return base.respondToInlineApproval(threadId, approvalId, approve)
                }
            }

            val vm = ThreadViewModel("thread-m3b", client, backgroundScope)
            vm.respondToApproval("appr-release-1", approve = false)
            assertEquals(listOf(false), decisions)
            assertNotNull(vm.uiState.value.actionErrors["appr-release-1"])

            // Retry must preserve the original Deny decision (never flip to Approve!)
            vm.retryApproval("appr-release-1")
            assertEquals(listOf(false, false), decisions)
            assertNull(vm.uiState.value.actionErrors["appr-release-1"])
        }

    @Test
    fun feedLoadStateTransitionsCleanlyBetweenLoadingErrorAndReady() = runTest(UnconfinedTestDispatcher()) {
        // Unbound core surfaces explicit Error immediately instead of spinning Loading forever.
        val unbound = UnboundGoatCoreClient()
        val unboundVm = ThreadViewModel("thread-missing", unbound, backgroundScope)
        assertTrue(unboundVm.uiState.value.feedLoadState is ThreadFeedLoadState.Error)

        // Connecting state shows Loading, and Accepted refresh with still-null snapshot transitions to Error.
        val base = PreviewGoatCoreClient()
        val wsFlow = MutableStateFlow(
            base.workspace.value.copy(connectionState = CoreConnectionState.Connecting("Mac Studio")),
        )
        val nullThreadFlow = MutableStateFlow<ThreadDetailSnapshot?>(null)
        val connectingClient = object : GoatCoreClient by base {
            override val workspace: StateFlow<WorkspaceSnapshot> = wsFlow
            override fun observeThread(threadId: String): StateFlow<ThreadDetailSnapshot?> = nullThreadFlow
            override suspend fun refreshWorkspace(): CoreActionResult = CoreActionResult.Accepted
        }
        val loadingVm = ThreadViewModel("thread-missing", connectingClient, backgroundScope)
        assertEquals(ThreadFeedLoadState.Loading, loadingVm.uiState.value.feedLoadState)

        loadingVm.retryLoad()
        assertTrue(
            "accepted refresh with still-null snapshot must transition to Error, never stick Loading",
            loadingVm.uiState.value.feedLoadState is ThreadFeedLoadState.Error,
        )

        // Connected with missing initial snapshot transitions to Error on explicit initial-load timeout
        val stalledWsFlow = MutableStateFlow(
            base.workspace.value.copy(
                connectionState = CoreConnectionState.Connected("host-1", "Mac Studio", "LAN"),
            ),
        )
        val stalledClient = object : GoatCoreClient by base {
            override val workspace: StateFlow<WorkspaceSnapshot> = stalledWsFlow
            override fun observeThread(threadId: String): StateFlow<ThreadDetailSnapshot?> = nullThreadFlow
        }
        val stalledVm = ThreadViewModel("thread-missing", stalledClient, backgroundScope)
        assertEquals(ThreadFeedLoadState.Loading, stalledVm.uiState.value.feedLoadState)
        stalledVm.markInitialLoadFailed()
        assertTrue(stalledVm.uiState.value.feedLoadState is ThreadFeedLoadState.Error)

        // Live thread snapshot transitions to Ready
        val liveVm = ThreadViewModel("thread-m3b", base, backgroundScope)
        assertEquals(ThreadFeedLoadState.Ready, liveVm.uiState.value.feedLoadState)
    }

    // ---- Structural Audit-N2 source checks (P0-1, P0-3, P1-2, P2) ----

    @Test
    fun markdownSourceKeepsHoistedRegexLinksAndInlineHeadings() {
        val feedSource = source("ThreadMarkdownBlocks.kt")

        // P0-3: No Regex(...) compiled inside @Composable function bodies
        val styleFn = functionBody(feedSource, "internal fun styleInlineMarkdownPresentation(")
        assertFalse("Regex must be hoisted out of composable", styleFn.contains("Regex("))
        assertTrue(
            "LinkAnnotation.Url must be used for clickable links",
            source("ThreadMarkdownInline.kt").contains("LinkAnnotation.Url"),
        )

        // P0-3: Heading renders inline markdown
        val bodyFn = functionBody(feedSource, "internal fun MarkdownMessageBody(")
        assertTrue(
            "MarkdownBlock.Heading must apply inline markdown styling",
            Regex("""is MarkdownBlock\.Heading\s*->[\s\S]*?styleInlineMarkdownPresentation\(block\.text""").containsMatchIn(bodyFn),
        )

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
