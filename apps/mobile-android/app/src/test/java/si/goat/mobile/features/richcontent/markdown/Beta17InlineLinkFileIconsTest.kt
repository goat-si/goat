package si.goat.mobile.features.richcontent.markdown

import androidx.compose.ui.graphics.Color
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** Which inline links and file paths become chips, and which schemes the Rust bridge blocks. */
class Beta17InlineLinkFileIconsTest {
    private val colors = InlineMarkdownColors(Color.Blue, Color.Black, Color.LightGray)

    @After
    fun tearDown() {
        RustRichMarkdownBridge.resetForTests()
    }

    @Test
    fun resolvesSourceControlIconFromFullUrlsIncludingProtocolRelativeAndQuery() {
        assertEquals(
            "github",
            resolveSourceControlLinkIcon("https://github.com/goat-si/goat/pull/6963?w=1#discussion_r1")?.kind,
        )
        assertEquals(
            "gitlab",
            resolveSourceControlLinkIcon("http://gitlab.com/group/project/-/merge_requests/12")?.kind,
        )
        assertEquals(
            "azure-devops",
            resolveSourceControlLinkIcon("https://dev.azure.com/org/proj/_git/repo/pullrequest/9")?.kind,
        )
        assertEquals(
            "forgejo",
            resolveSourceControlLinkIcon("//codeberg.org/forgejo/forgejo/pulls/42")?.kind,
        )
        assertNull(resolveSourceControlLinkIcon("https://goat.si/docs"))
        assertNull(resolveSourceControlLinkIcon("file:///repo/github.com/foo.ts"))
        assertNull(resolveSourceControlLinkIcon("goat-thread://v1/thr_1"))
        // Backslash terminates authority under WHATWG URL / Android Uri.parse; must not spoof GitHub icon
        assertNull(resolveSourceControlLinkIcon("https://evil.com\\@github.com/org/repo"))
        assertEquals("evil.com", extractHttpUrlHost("https://evil.com\\@github.com/org/repo"))
    }

    @Test
    fun rustBridgeAllowsCleanFileUrlBlockedAsDangerousSchemeWhileBlockingUnsafeSchemesAndControls() {
        val labels = listOf("foo.kt", "xss", "vbs", "data", "nul", "bidi", "encBidi")
        val hrefs = listOf(
            "file:///repo/src/foo.kt#L12",
            "javascript:alert(1)",
            "vbscript:msgbox(1)",
            "data:text/html,hi",
            "file:///repo/a%00b.kt",
            "file:///repo/a\u202Eb.kt",
            "file:///repo/a%E2%80%AEb.kt",
        )
        val text = labels.joinToString(" ")
        val runs = mutableListOf<RustRichMarkdownInlineRun>()
        var cursor = 0
        labels.forEachIndexed { idx, label ->
            if (idx > 0) {
                runs += RustRichMarkdownInlineRun(
                    kind = RustRichMarkdownRunKind.TEXT,
                    displayUtf16Start = cursor,
                    displayUtf16End = cursor + 1,
                )
                cursor += 1
            }
            runs += RustRichMarkdownInlineRun(
                kind = RustRichMarkdownRunKind.TEXT,
                displayUtf16Start = cursor,
                displayUtf16End = cursor + label.length,
                linkIndex = idx,
            )
            cursor += label.length
        }

        RustRichMarkdownBridge.setRuntimeParserOverrideForTests { _, _ ->
            RustRichMarkdownDocument(
                blocks = listOf(
                    RustRichMarkdownBlock(
                        id = 1L,
                        span = RustMarkdownSpan(utf16Start = 0L, utf16End = text.length.toLong()),
                        nodes = listOf(
                            RustRichMarkdownBlockNode(
                                parent = null,
                                depth = 0,
                                span = RustMarkdownSpan(utf16Start = 0L, utf16End = text.length.toLong()),
                                kind = RustRichMarkdownNodeKind.Paragraph(
                                    text = RustRichMarkdownText(
                                        text = text,
                                        runs = runs,
                                        links = hrefs.map { href ->
                                            RustMarkdownLink(
                                                kind = RustMarkdownLinkKind.INLINE,
                                                href = href,
                                                blockedReason = "DANGEROUS_SCHEME",
                                            )
                                        },
                                    ),
                                ),
                            ),
                        ),
                    ),
                ),
            )
        }

        val withFiles = inlineMarkdown(text = text, colors = colors, allowFileLinks = true)
        assertEquals(
            listOf("file:///repo/src/foo.kt#L12"),
            withFiles.getStringAnnotations(LINK_TAG, 0, withFiles.length).map { it.item },
        )
        assertEquals(
            listOf(FileLinkChipSpec("default", "foo.kt")),
            withFiles.getStringAnnotations(FILE_LINK_CHIP_TAG, 0, withFiles.length)
                .map { decodeFileLinkChipPayload(it.item) },
        )

        val withoutFiles = inlineMarkdown(text = text, colors = colors, allowFileLinks = false)
        assertTrue(withoutFiles.getStringAnnotations(LINK_TAG, 0, withoutFiles.length).isEmpty())
        assertTrue(withoutFiles.getStringAnnotations(FILE_LINK_CHIP_TAG, 0, withoutFiles.length).isEmpty())
    }

    @Test
    fun inlineCodeFilePathInsideExternalLinkDoesNotEmitNestedFileChip() {
        val source = "[`apps/mobile/src/index.ts:10`](https://github.com/goat-si/goat/pull/6963)"
        val kotlinAnnotated = inlineMarkdown(source, colors, allowFileLinks = true)
        assertEquals(
            listOf("https://github.com/goat-si/goat/pull/6963"),
            kotlinAnnotated.getStringAnnotations(LINK_TAG, 0, kotlinAnnotated.length).map { it.item },
        )
        assertEquals(
            listOf("github"),
            kotlinAnnotated.getStringAnnotations(LINK_ICON_TAG, 0, kotlinAnnotated.length).map { it.item },
        )
        assertTrue(kotlinAnnotated.getStringAnnotations(FILE_LINK_CHIP_TAG, 0, kotlinAnnotated.length).isEmpty())

        val labelText = "apps/mobile/src/index.ts:10"
        RustRichMarkdownBridge.setRuntimeParserOverrideForTests { _, _ ->
            RustRichMarkdownDocument(
                blocks = listOf(
                    RustRichMarkdownBlock(
                        id = 1L,
                        span = RustMarkdownSpan(utf16Start = 0L, utf16End = labelText.length.toLong()),
                        nodes = listOf(
                            RustRichMarkdownBlockNode(
                                parent = null,
                                depth = 0,
                                span = RustMarkdownSpan(utf16Start = 0L, utf16End = labelText.length.toLong()),
                                kind = RustRichMarkdownNodeKind.Paragraph(
                                    text = RustRichMarkdownText(
                                        text = labelText,
                                        runs = listOf(
                                            RustRichMarkdownInlineRun(
                                                kind = RustRichMarkdownRunKind.CODE,
                                                styleMask = RustRichMarkdownBridge.STYLE_CODE,
                                                linkIndex = 0,
                                                displayUtf16Start = 0,
                                                displayUtf16End = labelText.length,
                                            ),
                                        ),
                                        links = listOf(
                                            RustMarkdownLink(
                                                kind = RustMarkdownLinkKind.INLINE,
                                                href = "https://github.com/goat-si/goat/pull/6963",
                                            ),
                                        ),
                                    ),
                                ),
                            ),
                        ),
                    ),
                ),
            )
        }

        val rustAnnotated = inlineMarkdown(source, colors, allowFileLinks = true)
        assertEquals(
            listOf("https://github.com/goat-si/goat/pull/6963"),
            rustAnnotated.getStringAnnotations(LINK_TAG, 0, rustAnnotated.length).map { it.item },
        )
        assertEquals(
            listOf("github"),
            rustAnnotated.getStringAnnotations(LINK_ICON_TAG, 0, rustAnnotated.length).map { it.item },
        )
        assertTrue(rustAnnotated.getStringAnnotations(FILE_LINK_CHIP_TAG, 0, rustAnnotated.length).isEmpty())
    }

    @Test
    fun spacedAbsolutePathAcceptsSupplementaryUnicodeLettersAndRejectsCliFlags() {
        val supplementaryPath = "/Users/me/\uD801\uDC00 Folder/notes.md"
        assertEquals(supplementaryPath, inlineCodeFilePathCandidate(supplementaryPath))
        assertNull(inlineCodeFilePathCandidate("/usr/bin/python3 -m venv .venv"))
    }
}
