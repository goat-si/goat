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
class Wave7DThreadFeedQualityTest {

    // ---- P0-3: Bare URL balanced punctuation, autolinks, nested Markdown & O(n) safety ----

    @Test
    fun bareUrlStripsTrailingUnbalancedPunctuationWithoutOrphanParens() {
        assertEquals(
            "https://example.com/docs" to ").",
            trimTrailingUnbalancedUrlPunctuation("https://example.com/docs)."),
        )
        assertEquals(
            "https://en.wikipedia.org/wiki/Kotlin_(programming_language)" to ".",
            trimTrailingUnbalancedUrlPunctuation("https://en.wikipedia.org/wiki/Kotlin_(programming_language)."),
        )
        assertEquals(
            "https://en.wikipedia.org/wiki/Kotlin_(programming_language)" to ")",
            trimTrailingUnbalancedUrlPunctuation("https://en.wikipedia.org/wiki/Kotlin_(programming_language))"),
        )
        assertEquals(
            "https://example.com/items[0]" to "]",
            trimTrailingUnbalancedUrlPunctuation("https://example.com/items[0]]"),
        )
        assertEquals(
            "https://example.com/path?x=1" to "!;:,",
            trimTrailingUnbalancedUrlPunctuation("https://example.com/path?x=1!;:,")
        )
    }

    @Test
    fun inlineMarkdownParsesLinksBoldItalicCodeDoubleStrikeThreadRefsAndAngleAutolinks() {
        val raw =
            "Check **bold**, *italic*, `code **raw**`, ~~strike~~, ~literal~, " +
                "[Kotlin](https://en.wikipedia.org/wiki/Kotlin_(programming_language)), " +
                "(https://goat.si/docs), <https://example.org/a>, and [Fix race](goat-thread://v1/thr_42)."

        val tokens = parseInlineMarkdownTokens(raw)
        assertTrue(tokens.any { it is InlineMarkdownToken.Bold && it.text == "bold" })
        assertTrue(tokens.any { it is InlineMarkdownToken.Italic && it.text == "italic" })
        assertTrue(tokens.any { it == InlineMarkdownToken.Code("code **raw**") })
        assertTrue(tokens.any { it is InlineMarkdownToken.Strikethrough && it.text == "strike" })
        assertTrue(
            "single tilde must stay literal (singleTilde: false)",
            tokens.none { it is InlineMarkdownToken.Strikethrough && it.text == "literal" },
        )
        assertTrue(tokens.any { it is InlineMarkdownToken.Text && it.text.contains("~literal~") })
        assertTrue(
            tokens.any {
                it is InlineMarkdownToken.Link &&
                    it.label == "Kotlin" &&
                    it.url == "https://en.wikipedia.org/wiki/Kotlin_(programming_language)"
            },
        )
        assertTrue(
            tokens.any {
                it is InlineMarkdownToken.Link &&
                    it.label == "https://goat.si/docs" &&
                    it.url == "https://goat.si/docs"
            },
        )
        assertTrue(
            "angle-bracket autolink must strip > cleanly",
            tokens.any {
                it is InlineMarkdownToken.Link &&
                    it.url == "https://example.org/a" &&
                    !it.url.endsWith(">")
            },
        )
        assertTrue(
            tokens.any {
                it == InlineMarkdownToken.ThreadRef(
                    label = "Fix race",
                    href = "goat-thread://v1/thr_42",
                    threadId = "thr_42",
                )
            },
        )

        val edgeTokens = parseInlineMarkdownTokens(
            "See goat-thread://v1/thr_bare., [Angle](<goat-thread://v1/thr_angle>), " +
                "invalid goat-thread://v1/, and 2 * 3 * 4.",
        )
        assertTrue(
            edgeTokens.any {
                it == InlineMarkdownToken.ThreadRef("thr_bare", "goat-thread://v1/thr_bare", "thr_bare")
            },
        )
        assertTrue(
            edgeTokens.any {
                it == InlineMarkdownToken.ThreadRef("Angle", "goat-thread://v1/thr_angle", "thr_angle")
            },
        )
        assertTrue(edgeTokens.none { it is InlineMarkdownToken.ThreadRef && it.threadId.isEmpty() })
        assertTrue("spaced multiplication must not parse as italic", edgeTokens.none { it is InlineMarkdownToken.Italic })
    }

    @Test
    fun nestedInlineMarkdownPreservesClickableLinksInsideBoldAndLinearPerfOnPathologicalInput() {
        val annotated = buildInlineMarkdownAnnotatedString(
            "Read **[Docs](https://example.org)** and *see `val x = 1`*.",
            GoatTokens.LightColors,
        )
        val links = annotated.getLinkAnnotations(0, annotated.length)
        assertEquals(1, links.size)
        assertEquals("https://example.org", (links.single().item as LinkAnnotation.Url).url)
        assertTrue(annotated.spanStyles.any { it.item.fontWeight == FontWeight.SemiBold })
        assertTrue(annotated.spanStyles.any { it.item.fontStyle == FontStyle.Italic })
        assertTrue(annotated.spanStyles.any { it.item.fontFamily == FontFamily.Monospace })

        // Pathological 16,000 trailing parens and 32,000 unmatched brackets run in O(n) linear time.
        val pathological = "https://example.org/a" + ")".repeat(16_000)
        val (clean, trailing) = trimTrailingUnbalancedUrlPunctuation(pathological)
        assertEquals("https://example.org/a", clean)
        assertEquals(16_000, trailing.length)

        val unmatchedBrackets = "[".repeat(32_000)
        val bracketTokens = parseInlineMarkdownTokens(unmatchedBrackets)
        assertEquals(1, bracketTokens.size)
        assertEquals(unmatchedBrackets, (bracketTokens.single() as InlineMarkdownToken.Text).text)

        // Code-span precedence inside bold: **run `x**2` here** keeps `x**2` as Code inside Bold.
        val codeInBold = parseInlineMarkdownTokens("**run `x**2` here**")
        assertEquals(1, codeInBold.size)
        val boldToken = codeInBold.single() as InlineMarkdownToken.Bold
        assertTrue(boldToken.children.any { it == InlineMarkdownToken.Code("x**2") })

        // Adjacent bare URLs never merge into one destination.
        val adjacentUrls = parseInlineMarkdownTokens("https://a.com(https://b.com)")
            .filterIsInstance<InlineMarkdownToken.Link>()
            .map { it.url }
        assertEquals(listOf("https://a.com", "https://b.com"), adjacentUrls)
    }

    @Test
    fun inlineMarkdownAttachesClickableLinksAndMonochromeThreadChipsWithSafeListener() {
        val raw =
            "See [Docs](https://goat.si/docs) and (https://example.com/a_(b)). " +
                "Thread: [Wave 7D](goat-thread://v1/thr_7d) **강조** *note* ~~old~~ `val x = 1`"
        var openedThreadId: String? = null

        listOf(GoatTokens.LightColors, GoatTokens.DarkColors).forEach { palette ->
            openedThreadId = null
            val presentation = buildInlineMarkdownPresentation(
                raw = raw,
                colors = palette,
                onOpenThreadLink = { openedThreadId = it },
            )
            val annotated = presentation.annotated
            val links = annotated.getLinkAnnotations(0, annotated.length)
            val urls = links.mapNotNull { (it.item as? LinkAnnotation.Url)?.url }

            assertEquals(
                listOf(
                    "https://goat.si/docs",
                    "https://example.com/a_(b)",
                    "goat-thread://v1/thr_7d",
                ),
                urls,
            )

            // No orphan closing paren inside the bare URL link text
            val bareRange = links[1]
            assertEquals("https://example.com/a_(b)", annotated.text.substring(bareRange.start, bareRange.end))

            // Thread ref chip uses monochrome ink & neutral surface, NEVER chromatic link blue or underline,
            // and ALWAYS carries a safe LinkInteractionListener (never delegating custom URI to Android).
            val threadLink = links[2].item as LinkAnnotation.Url
            val threadStyle = threadLink.styles?.style
            assertNotNull("thread ref must carry explicit monochrome LinkStyles", threadStyle)
            assertEquals(palette.foreground, threadStyle!!.color)
            assertEquals(palette.groupedCard, threadStyle.background)
            assertNotEquals(palette.link, threadStyle.color)
            assertEquals(TextDecoration.None, threadStyle.textDecoration)
            assertNotNull("thread ref must always carry LinkInteractionListener", threadLink.linkInteractionListener)
            threadLink.linkInteractionListener!!.onClick(threadLink)
            assertEquals("thr_7d", openedThreadId)
            assertEquals(1, presentation.threadChips.size)
            assertEquals("Wave 7D", presentation.threadChips.single().label)

            // Even without onOpenThreadLink, listener stays non-null so LocalUriHandler is never called.
            val fallbackAnnotated = buildInlineMarkdownAnnotatedString("[T](goat-thread://v1/thr_1)", palette)
            val fallbackLink = fallbackAnnotated.getLinkAnnotations(0, fallbackAnnotated.length).single().item as LinkAnnotation.Url
            assertNotNull(fallbackLink.linkInteractionListener)

            // External links use link token with underline
            val externalLink = links[0].item as LinkAnnotation.Url
            assertEquals(palette.link, externalLink.styles?.style?.color)
            assertEquals(TextDecoration.Underline, externalLink.styles?.style?.textDecoration)

            // Bold uses SemiBold (>=600 for Korean), Italic uses Italic, Strike uses LineThrough, Code uses Monospace
            val spans = annotated.spanStyles
            assertTrue(spans.any { it.item.fontWeight == FontWeight.SemiBold })
            assertTrue(spans.any { it.item.fontStyle == FontStyle.Italic })
            assertTrue(spans.any { it.item.textDecoration == TextDecoration.LineThrough })
            assertTrue(spans.any { it.item.fontFamily == FontFamily.Monospace })
        }
    }

    @Test
    fun unsafeLinkSchemesAreNotAttachedAsClickableUrlAnnotations() {
        val annotated = buildInlineMarkdownAnnotatedString(
            "Do not click [bad](javascript:alert(1)) or [local](file:///etc/passwd).",
            GoatTokens.LightColors,
        )
        assertTrue(
            "unsafe URI schemes must never emit LinkAnnotation.Url",
            annotated.getLinkAnnotations(0, annotated.length).isEmpty(),
        )
        assertTrue(annotated.text.contains("bad"))
        assertTrue(annotated.text.contains("local"))
    }

    // ---- P0-6: Diff +++ / --- header classification & WCAG AA washes ----

    @Test
    fun diffLineClassificationDistinguishesFileHeadersFromContentAdditionsAndDeletions() {
        assertEquals(DiffLineKind.FILE_HEADER, classifyDiffLine("+++ b/app/Main.kt"))
        assertEquals(DiffLineKind.FILE_HEADER, classifyDiffLine("--- a/app/Main.kt"))
        assertEquals(DiffLineKind.FILE_HEADER, classifyDiffLine("diff --git a/Main.kt b/Main.kt"))
        assertEquals(DiffLineKind.FILE_HEADER, classifyDiffLine("index 1234567..89abcdef 100644"))
        assertEquals(DiffLineKind.HUNK_HEADER, classifyDiffLine("@@ -10,4 +10,6 @@ fun render()"))
        assertEquals(DiffLineKind.ADDED, classifyDiffLine("+val added = true"))
        assertEquals(DiffLineKind.ADDED, classifyDiffLine("++count"))
        assertEquals("added ++counter; must remain ADDED, not FILE_HEADER", DiffLineKind.ADDED, classifyDiffLine("+++counter;"))
        assertEquals(DiffLineKind.REMOVED, classifyDiffLine("-val removed = false"))
        assertEquals(DiffLineKind.REMOVED, classifyDiffLine("--count"))
        assertEquals("removed --counter; must remain REMOVED, not FILE_HEADER", DiffLineKind.REMOVED, classifyDiffLine("---counter;"))
        assertEquals(DiffLineKind.CONTEXT, classifyDiffLine(" val unchanged = 1"))

        // Context-aware hunk classification: pre-hunk `--- a/schema.sql` is FILE_HEADER, while
        // in-hunk removed SQL comment `--- SQL comment` is REMOVED.
        val hunkKinds = classifyDiffLines(
            listOf(
                "--- a/schema.sql",
                "+++ b/schema.sql",
                "@@ -1,2 +1,2 @@",
                "--- SQL comment",
                "+-- Updated SQL comment",
            ),
        )
        assertEquals(
            listOf(
                DiffLineKind.FILE_HEADER,
                DiffLineKind.FILE_HEADER,
                DiffLineKind.HUNK_HEADER,
                DiffLineKind.REMOVED,
                DiffLineKind.ADDED,
            ),
            hunkKinds,
        )
    }

    @Test
    fun diffWashesAndForegroundsMeetWcagAaContrastInLightAndDark() {
        listOf(GoatTokens.LightColors, GoatTokens.DarkColors).forEach { palette ->
            val theme = if (palette.isDark) "dark" else "light"
            val added = diffLineVisualStyle(DiffLineKind.ADDED, palette)
            val removed = diffLineVisualStyle(DiffLineKind.REMOVED, palette)
            val hunk = diffLineVisualStyle(DiffLineKind.HUNK_HEADER, palette)
            val header = diffLineVisualStyle(DiffLineKind.FILE_HEADER, palette)
            val context = diffLineVisualStyle(DiffLineKind.CONTEXT, palette)

            assertTrue("$theme added wash must be subtle non-zero alpha", added.background.alpha in 0.08f..0.20f)
            assertTrue("$theme removed wash must be subtle non-zero alpha", removed.background.alpha in 0.08f..0.20f)
            assertEquals("$theme file header must not have add/remove wash", Color.Transparent, header.background)

            listOf(
                "added" to added,
                "removed" to removed,
                "hunk" to hunk,
                "header" to header,
                "context" to context,
            ).forEach { (kind, style) ->
                val effectiveBg = compositeOver(style.background, palette.card)
                val ratio = contrast(style.foreground, effectiveBg)
                assertTrue(
                    "$theme diff $kind contrast ${"%.2f".format(ratio)}:1 must be >= 4.5:1",
                    ratio >= 4.5,
                )
            }
        }
    }

    // ---- P1-1: Denied approval never painted green; resolved statuses stay neutral monochrome ----

    @Test
    fun approvalDecisionStylingNeverPaintsDeniedGreenAndKeepsResolvedStatesMonochrome() {
        listOf(GoatTokens.LightColors, GoatTokens.DarkColors).forEach { palette ->
            val approved = approvalDecisionVisualStyle(InlineDecisionState.APPROVED, palette)
            val denied = approvalDecisionVisualStyle(InlineDecisionState.DENIED, palette)

            assertNotEquals("denied must never use statusOnline green", palette.statusOnline, denied.foreground)
            assertEquals("denied stays neutral foreground ink (DESIGN.md §1.2)", palette.foreground, denied.foreground)
            assertEquals("approved stays quiet monochrome (PHIL-02/03)", palette.foregroundMuted, approved.foreground)
            assertTrue("approved contrast >= 4.5:1", contrast(approved.foreground, palette.card) >= 4.5)
            assertTrue("denied contrast >= 4.5:1", contrast(denied.foreground, palette.card) >= 4.5)
        }
    }

    @Test
    fun toolCallStatusStylingKeepsDoneRunningAndFailedNeutralMonochrome() {
        listOf(GoatTokens.LightColors, GoatTokens.DarkColors).forEach { palette ->
            val running = toolCallStatusVisualStyle(ToolCallStatus.RUNNING, palette)
            val succeeded = toolCallStatusVisualStyle(ToolCallStatus.SUCCEEDED, palette)
            val failed = toolCallStatusVisualStyle(ToolCallStatus.FAILED, palette)

            assertEquals(palette.foreground, running.foreground)
            assertEquals(palette.foregroundMuted, succeeded.foreground)
            assertNotEquals("done tool call must not use chromatic green", palette.statusOnline, succeeded.foreground)
            assertEquals("failed tool status stays neutral ink per DESIGN.md §1.2", palette.foreground, failed.foreground)
        }
    }

    // ---- P1-3: ThreadFeedRow preserves body & attachments alongside interactive payloads ----

    @Test
    fun threadFeedRowPlanPreservesBodyAttachmentsAndAllInteractivePayloads() {
        val attachment = ComposerAttachment("att-1", "patch.diff", AttachmentKind.DIFF, "4 KB")
        val itemWithApprovalAndBody = ThreadFeedItem(
            id = "msg-5",
            kind = ThreadMessageKind.APPROVAL,
            authorLabel = "Release Bot",
            body = "Please verify this build command before release.",
            timestampLabel = "1m",
            approval = InlineApprovalPayload(
                approvalId = "appr-1",
                title = "Run release check",
                command = "./gradlew check",
                riskLabel = "Build verification",
            ),
            attachments = listOf(attachment),
        )

        val plan = resolveThreadFeedRowPlan(itemWithApprovalAndBody, hasStreamingDelta = false)
        assertTrue("body must not be dropped when approval payload is present", plan.showBody)
        assertTrue("attachments must not be dropped when approval payload is present", plan.showAttachments)
        assertTrue(plan.showApproval)
        assertFalse(plan.isUserBubble)

        val compositeItem = ThreadFeedItem(
            id = "msg-composite",
            kind = ThreadMessageKind.ASSISTANT,
            authorLabel = "Assistant",
            body = "Ran checks and produced a diff.",
            timestampLabel = "now",
            toolCall = ToolCallPayload("gradle", "./gradlew test", "Passed", "OK", ToolCallStatus.SUCCEEDED, "2s"),
            diff = DiffPayload("Main.kt", 1, 1, listOf("-old", "+new")),
        )
        val compositePlan = resolveThreadFeedRowPlan(compositeItem, hasStreamingDelta = false)
        assertTrue(compositePlan.showBody)
        assertTrue(compositePlan.showToolCall)
        assertTrue(compositePlan.showDiff)
    }

    // ---- P0-5 + C-Gate R1 regressions: double-submit, fail-closed biometrics, disconnect retention, draft revision ----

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
                    attachments: List<ComposerAttachment>,
                ): CoreActionResult {
                    submitted += answer
                    if (shouldFail) return CoreActionResult.Unavailable("Offline")
                    return base.answerInlineAsk(threadId, askId, answer, attachments)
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
                attachments: List<ComposerAttachment>,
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
                attachments: List<ComposerAttachment>,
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
    fun sourceGuardsVerifyFlatCanvasNoBoxInBoxHoistedRegexAndTwelveSpFloor() {
        val feedSource = source("ThreadFeedComponents.kt")
        val cardsSource = source("ThreadInteractiveCards.kt")

        // P0-3: No Regex(...) compiled inside @Composable function bodies
        val styleFn = functionBody(feedSource, "private fun styleInlineMarkdownPresentation(")
        assertFalse("Regex must be hoisted out of composable", styleFn.contains("Regex("))
        assertTrue("LinkAnnotation.Url must be used for clickable links", feedSource.contains("LinkAnnotation.Url"))

        // P0-3: Heading renders inline markdown
        val bodyFn = functionBody(feedSource, "private fun MarkdownMessageBody(")
        assertTrue(
            "MarkdownBlock.Heading must apply inline markdown styling",
            Regex("""is MarkdownBlock\.Heading\s*->[\s\S]*?styleInlineMarkdownPresentation\(block\.text""").containsMatchIn(bodyFn),
        )

        // P1-2: Zero 11.sp labelSmall or GoatSemanticBadge (which renders 11.sp) in feed & interactive cards
        assertFalse("ThreadFeedComponents must not use 11.sp labelSmall", feedSource.contains("labelSmall"))
        assertFalse("ThreadFeedComponents must not use GoatSemanticBadge (11.sp)", feedSource.contains("GoatSemanticBadge"))
        assertFalse("ThreadInteractiveCards must not use 11.sp labelSmall", cardsSource.contains("labelSmall"))
        assertFalse("ThreadInteractiveCards must not use GoatSemanticBadge (11.sp)", cardsSource.contains("GoatSemanticBadge"))

        // P0-1: Each interactive card has exactly 1 Surface layer; ToolCall/Diff use HorizontalDivider
        // between header and body while Approval/Ask follow RN 1:1 dividerless 20dp pending cards.
        listOf(
            "internal fun ToolCallCard(",
            "internal fun DiffPreviewCard(",
            "internal fun InlineApprovalCard(",
            "internal fun InlineAskCard(",
        ).forEach { signature ->
            val fn = functionBody(cardsSource, signature)
            val surfaceCount = Regex("""\bSurface\(""").findAll(fn).count()
            val borderCount = Regex("""\bBorderStroke\(""").findAll(fn).count()
            if (signature.contains("ToolCallCard") || signature.contains("DiffPreviewCard")) {
                assertTrue("$signature must use HorizontalDivider between header and body", fn.contains("HorizontalDivider"))
            }
            assertEquals("$signature must have exactly 1 Surface card layer", 1, surfaceCount)
            assertTrue(
                "$signature must not nest bordered Surfaces (found $borderCount BorderStrokes)",
                borderCount <= 2,
            )
        }

        // P2: Card-local approval decision state must be gone; ToolCallCard header owns toggle semantics;
        // Ask options enforce 48x48dp minimum touch targets.
        val approvalFn = functionBody(cardsSource, "internal fun InlineApprovalCard(")
        assertFalse("approval card must not hold independent lastAttemptedApprove state", approvalFn.contains("lastAttemptedApprove"))
        val askFn = functionBody(cardsSource, "internal fun InlineAskCard(")
        assertTrue("ask options must enforce 48dp minimum width & height", askFn.contains("minWidth = GoatTokens.MinTouchTarget"))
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
