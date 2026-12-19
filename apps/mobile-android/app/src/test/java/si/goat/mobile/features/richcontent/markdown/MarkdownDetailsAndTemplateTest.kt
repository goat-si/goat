package si.goat.mobile.features.richcontent.markdown

import android.content.Context
import androidx.test.core.app.ApplicationProvider
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.R

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class MarkdownDetailsAndTemplateTest {
    // Compose state written here posts to the main looper once Compose's snapshot observer runs. Run it
    // before Robolectric's reset drops it and leaves Compose's main dispatcher stuck for later classes.
    @org.junit.After
    fun drainMainLooper() {
        org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idleFor(java.time.Duration.ofMillis(16))
    }


    // --- <details> folds (matching RN apps/mobile/src/lib/markdownDetails.test.ts) ---

    @Test
    fun splitsTopLevelDetailsFoldWithExactOffsets() {
        val markdown =
            "Short answer.\n\n<details>\n<summary>Long details</summary>\n\nA long paragraph.\n\n</details>\n\nAfter."
        val segments = splitMarkdownDetails(markdown)
        assertEquals(3, segments.size)
        assertEquals(MarkdownDetailsSegment.Markdown("Short answer.\n\n", 0), segments[0])
        assertEquals(
            MarkdownDetailsSegment.Details(
                summary = "Long details",
                body = "\n\nA long paragraph.\n\n",
                open = false,
                sourceOffset = 15,
                bodyOffset = markdown.indexOf("\n\nA long paragraph."),
            ),
            segments[1],
        )
        assertEquals(MarkdownDetailsSegment.Markdown("\n\nAfter.", 87), segments[2])
    }

    @Test
    fun preservesSourceOffsetsAfterLeadingBom() {
        val markdown =
            "\uFEFFShort answer.\n\n<details>\n<summary>Long details</summary>\n\nA long paragraph.\n\n</details>\n\nAfter."
        val segments = splitMarkdownDetails(markdown)
        assertEquals(MarkdownDetailsSegment.Markdown("\uFEFFShort answer.\n\n", 0), segments[0])
        assertEquals(16, segments[1].sourceOffset)
        assertEquals(88, segments[2].sourceOffset)
    }

    @Test
    fun keepsNestedFoldsInBodyHonoursOpenAttributeAndDecodesSummaryEntities() {
        val markdown =
            "<details open>\n<summary>Outer &amp; <code>more</code></summary>\n\n<details>\n<summary>Inner</summary>\n\nx\n\n</details>\n\n</details>"
        val outer = parseRichBlocks(markdown).single() as RichBlock.Details
        assertEquals("Outer & more", outer.summary)
        assertTrue(outer.open)
        val inner = outer.children.filterIsInstance<RichBlock.Details>().single()
        assertEquals("Inner", inner.summary)
        assertFalse(inner.open)
        assertEquals("x", (inner.children.single() as RichBlock.Paragraph).text)
    }

    @Test
    fun defaultsMissingOrBlankSummaryToDetails() {
        val defaultSummary = ApplicationProvider.getApplicationContext<Context>()
            .getString(R.string.rich_details_default_summary)
        val noSummary = splitMarkdownDetails("<details>\n\nBody text\n</details>", defaultSummary)
            .single() as MarkdownDetailsSegment.Details
        assertEquals("Details", noSummary.summary)

        val blankSummary = splitMarkdownDetails("<details><summary>   </summary>Body</details>", defaultSummary)
            .single() as MarkdownDetailsSegment.Details
        assertEquals("Details", blankSummary.summary)
    }

    @Test
    fun readsOpenOnlyAsAttributeName() {
        val fold = splitMarkdownDetails("<details title=\"is open\">\n<summary>Plan</summary>\n</details>").single() as MarkdownDetailsSegment.Details
        assertFalse(fold.open)
    }

    @Test
    fun ignoresDetailsInCodeInlineTagsAndComments() {
        val samples = listOf(
            "```html\n<details>\n<summary>Code</summary>\n</details>\n```",
            "Use `<details>` for folds.",
            "Text <details><summary>inline</summary>body</details> more",
            "<!-- <details> -->\n\nVisible answer.",
        )
        for (sample in samples) {
            assertEquals(listOf(MarkdownDetailsSegment.Markdown(sample, 0)), splitMarkdownDetails(sample))
        }
    }

    @Test
    fun ignoresClosingTagInsideCodeFenceInFoldAndClosesAtEndOfParagraph() {
        val withCode = "<details>\n<summary>Example</summary>\n```html\n</details>\n```\n</details>\n\nAfter."
        val segments = splitMarkdownDetails(withCode)
        assertEquals(2, segments.size)
        val fold = segments[0] as MarkdownDetailsSegment.Details
        assertEquals("Example", fold.summary)
        assertEquals("\n```html\n</details>\n```\n", fold.body)
        assertEquals(MarkdownDetailsSegment.Markdown("\n\nAfter.", fold.sourceOffset + withCode.indexOf("\n\nAfter.")), segments[1])

        val endOfPara = splitMarkdownDetails("<details>\n<summary>Plan</summary>\n\nDone </details>\n\nNext step")
        assertEquals("Done ", (endOfPara[0] as MarkdownDetailsSegment.Details).body.trimStart())
        assertEquals("\n\nNext step", (endOfPara[1] as MarkdownDetailsSegment.Markdown).markdown)
    }

    @Test
    fun unclosedStreamingDetailsFoldsToEndOfMarkdown() {
        val prefix = "<details>\n<summary>Plan</summary>"
        val segments = splitMarkdownDetails("$prefix\n\nStep one")
        assertEquals(
            listOf(
                MarkdownDetailsSegment.Details(
                    "Plan", "\n\nStep one", open = false, sourceOffset = 0, bodyOffset = prefix.length,
                ),
            ),
            segments,
        )
    }

    // --- ::artifact-template cards (matching RN codexMarkdownDirectives.test.ts) ---

    @Test
    fun splitsArtifactTemplateFromSurroundingMarkdown() {
        val directive =
            """
            ::artifact-template{skill_name="artifact-template-hello-world" skill_directory="/Users/test/.codex/skills/artifact-template-hello-world" display_name="Hello World" artifact_kind="document"}
            """.trimIndent()
        val markdown = "Before\n\n$directive\n\nAfter"
        val segments = splitCodexArtifactTemplateMarkdown(markdown)
        assertEquals(3, segments.size)
        assertEquals(CodexArtifactTemplateSegment.Markdown("Before\n\n", 0), segments[0])
        assertEquals(
            CodexArtifactTemplateSegment.ArtifactTemplate(
                template = CodexArtifactTemplate(
                    artifactKind = CodexArtifactTemplateKind.DOCUMENT,
                    displayName = "Hello World",
                    skillDirectory = "/Users/test/.codex/skills/artifact-template-hello-world",
                    skillName = "artifact-template-hello-world",
                ),
                sourceOffset = 8,
            ),
            segments[1],
        )
        assertEquals(CodexArtifactTemplateSegment.Markdown("\n\nAfter", 8 + directive.length), segments[2])
    }

    @Test
    fun leavesMalformedAndFencedArtifactTemplatesAsPlainMarkdown() {
        val malformed = """
            ::artifact-template{display_name="Hello World"}
        """.trimIndent()
        val fenced = "```md\n::artifact-template{skill_name=\"artifact-template-x\" skill_directory=\"/tmp/x\" display_name=\"X\" artifact_kind=\"document\"}\n```"
        assertEquals(listOf(CodexArtifactTemplateSegment.Markdown(malformed, 0)), splitCodexArtifactTemplateMarkdown(malformed))
        assertEquals(listOf(CodexArtifactTemplateSegment.Markdown(fenced, 0)), splitCodexArtifactTemplateMarkdown(fenced))
    }

    @Test
    fun validatesAllArtifactTemplateKindsLabelsPromptsAndPaths() {
        val expectedLabels = mapOf(
            CodexArtifactTemplateKind.DOCUMENT to "Document template",
            CodexArtifactTemplateKind.PRESENTATION to "Presentation template",
            CodexArtifactTemplateKind.SPREADSHEET to "Spreadsheet template",
            CodexArtifactTemplateKind.SITE to "Site template",
            CodexArtifactTemplateKind.GOOGLE_DOCS to "Google Doc template",
            CodexArtifactTemplateKind.GOOGLE_SLIDES to "Google Slides template",
            CodexArtifactTemplateKind.GOOGLE_SHEETS to "Google Sheet template",
            CodexArtifactTemplateKind.IMAGE to "Image template",
            CodexArtifactTemplateKind.EMAIL to "Email template",
            CodexArtifactTemplateKind.SLACK to "Slack template",
        )
        val resources = ApplicationProvider.getApplicationContext<Context>().resources
        for ((kind, label) in expectedLabels) {
            assertEquals(label, codexArtifactTemplatePresentationLabel(kind, resources))
            val template = resolveCodexArtifactTemplate(
                mapOf(
                    "artifact_kind" to kind.wireName,
                    "display_name" to "Demo",
                    "skill_directory" to "/opt/skills/${kind.wireName}",
                    "skill_name" to "artifact-template-${kind.wireName}",
                ),
            )
            assertEquals(kind, template?.artifactKind)
            assertTrue(codexArtifactTemplateUsePrompt(template!!, resources).contains("\$artifact-template-${kind.wireName}"))
        }

        // Windows drive & UNC paths valid; relative path or wrong skill_name prefix or unknown gallery invalid.
        assertEquals(
            "C:\\skills\\a",
            resolveCodexArtifactTemplate(
                mapOf(
                    "artifact_kind" to "image",
                    "display_name" to "Hero",
                    "skill_directory" to "C:\\skills\\a",
                    "skill_name" to "artifact-template-hero",
                    "gallery_kind" to "imagegen",
                ),
            )?.skillDirectory,
        )
        assertNull(
            resolveCodexArtifactTemplate(
                mapOf(
                    "artifact_kind" to "document",
                    "display_name" to "Bad",
                    "skill_directory" to "relative/path",
                    "skill_name" to "artifact-template-bad",
                ),
            ),
        )
        assertNull(
            resolveCodexArtifactTemplate(
                mapOf(
                    "artifact_kind" to "document",
                    "display_name" to "Bad",
                    "skill_directory" to "/abs/path",
                    "skill_name" to "not-a-template",
                ),
            ),
        )
        assertNull(
            resolveCodexArtifactTemplate(
                mapOf(
                    "artifact_kind" to "document",
                    "display_name" to "Bad",
                    "skill_directory" to "/abs/path",
                    "skill_name" to "artifact-template-bad",
                    "gallery_kind" to "unknown-gallery",
                ),
            ),
        )
    }

    @Test
    fun artifactTemplateInsideDetailsStaysInsideFoldChildren() {
        val directive =
            """
            ::artifact-template{skill_name="artifact-template-deck" skill_directory="/tmp/deck" display_name="Pitch Deck" artifact_kind="presentation"}
            """.trimIndent()
        val blocks = parseRichBlocks("<details>\n<summary>Templates</summary>\n\n$directive\n</details>")
        val fold = blocks.single() as RichBlock.Details
        val card = fold.children.single() as RichBlock.ArtifactTemplate
        assertEquals("Pitch Deck", card.template.displayName)
        assertEquals(CodexArtifactTemplateKind.PRESENTATION, card.template.artifactKind)
    }

    // --- $$...$$ display math block parsing ---

    @Test
    fun parsesSingleLineAndMultiLineDisplayMathAndLeavesUnclosedAsParagraph() {
        val multi = parseRichBlocks("Intro\n\n$$\n\\frac{1}{2}\n\n+ 1\n$$\n\nOutro")
        assertEquals(3, multi.size)
        val math = multi[1] as RichBlock.MathDisplay
        assertEquals("\\frac{1}{2}\n+ 1", math.tex)

        val single = parseRichBlocks("\$\$a^2 + b^2 = c^2\$\$").single() as RichBlock.MathDisplay
        assertEquals("a^2 + b^2 = c^2", single.tex)

        val unclosed = parseRichBlocks("$$ E = mc^2").single()
        assertTrue("Unclosed display math must stay plain paragraph", unclosed is RichBlock.Paragraph)
    }
}
