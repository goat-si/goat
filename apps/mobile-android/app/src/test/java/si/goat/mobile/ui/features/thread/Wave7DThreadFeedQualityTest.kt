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
