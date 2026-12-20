package si.goat.mobile

import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextDecoration
import java.io.File
import kotlinx.coroutines.test.runTest
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.core.BotAvatarPathContract
import si.goat.mobile.core.BotFaceContractBridge
import si.goat.mobile.core.LiveBotAvatarCache
import si.goat.mobile.core.RustDerivedBotFace
import si.goat.mobile.core.avatarPath
import si.goat.mobile.core.isValidBotAvatarPath
import si.goat.mobile.core.validateBotAvatarPath
import si.goat.mobile.features.goatbotfull.goatBotFaceEntry
import si.goat.mobile.features.richcontent.code.openFenceCode
import si.goat.mobile.features.richcontent.markdown.INLINE_MATH_TAG
import si.goat.mobile.features.richcontent.markdown.InlineMarkdownColors
import si.goat.mobile.features.richcontent.markdown.LINK_TAG
import si.goat.mobile.features.richcontent.markdown.RichBlock
import si.goat.mobile.features.richcontent.markdown.RustMarkdownLink
import si.goat.mobile.features.richcontent.markdown.RustMarkdownLinkKind
import si.goat.mobile.features.richcontent.markdown.RustMarkdownSpan
import si.goat.mobile.features.richcontent.markdown.RustRichMarkdownBlock
import si.goat.mobile.features.richcontent.markdown.RustRichMarkdownBlockNode
import si.goat.mobile.features.richcontent.markdown.RustRichMarkdownBridge
import si.goat.mobile.features.richcontent.markdown.RustRichMarkdownDocument
import si.goat.mobile.features.richcontent.markdown.RustRichMarkdownInlineRun
import si.goat.mobile.features.richcontent.markdown.RustRichMarkdownMathRange
import si.goat.mobile.features.richcontent.markdown.RustRichMarkdownNodeKind
import si.goat.mobile.features.richcontent.markdown.RustRichMarkdownOptions
import si.goat.mobile.features.richcontent.markdown.RustRichMarkdownRunKind
import si.goat.mobile.features.richcontent.markdown.RustRichMarkdownTableCell
import si.goat.mobile.features.richcontent.markdown.RustRichMarkdownText
import si.goat.mobile.features.richcontent.markdown.RustStreamingMarkdownSession
import si.goat.mobile.features.richcontent.markdown.StreamingRichMarkdownParser
import si.goat.mobile.features.richcontent.markdown.THREAD_CHIP_TAG
import si.goat.mobile.features.richcontent.markdown.TableColumnAlignment
import si.goat.mobile.features.richcontent.markdown.inlineMarkdown
import si.goat.mobile.features.richcontent.markdown.parseRichBlocks
import si.goat.mobile.ui.features.thread.MarkdownBlock
import si.goat.mobile.ui.features.thread.ThreadMarkdownBlockCache
import si.goat.mobile.ui.theme.GoatThemePaletteBridge
import si.goat.mobile.ui.theme.GoatThemePaletteId
import si.goat.mobile.ui.theme.GoatThemePalettes
import si.goat.mobile.ui.theme.RustMobileThemePaletteTokens

/**
 * Wave-Wire-Android-4 verification suite:
 * - RS-7: Rust `parseRichMarkdownWithOptions` / `StreamingMarkdownSession` wired into
 *   `RichMarkdownBlocks`, `RichMarkdownDocument`, `RichMarkdownInline`, `ThreadMarkdownBlocks`,
 *   and `CodeBlockMarkdown`.
 * - RS-8: Rust `resolveMobileThemePalette`, `deriveBotFace`, and `validateBotAvatarPath` /
 *   `isValidBotAvatarPath` wired into `GoatThemePalettes`, `GoatBotHomeSheet`,
 *   `LiveBotAvatarCache`, `LiveGoatBotFullService`, and `LiveBotRosterFrames`.
 */
class WaveWireAndroid4Test {

    @After
    fun resetTestSeams() {
        RustRichMarkdownBridge.resetForTests()
        GoatThemePaletteBridge.resetForTests()
        GoatThemePalettes.resetCacheForTests()
        BotFaceContractBridge.resetForTests()
        BotAvatarPathContract.resetForTests()
        ThreadMarkdownBlockCache.clearForTests()
    }

    // -------------------------------------------------------------------------
    // RS-8: Bot Avatar Path Validator (Single Rust-delegated helper, zero regexes)
    // -------------------------------------------------------------------------

    @Test
    fun rs8_avatarPathValidatorMatchesRustContractAndRejectsHostilePaths() {
        val valid = listOf(
            "/api/bots/avatars/av_0123456789abcdef0123456789abcdef.png",
            "/api/bots/avatars/av_0123456789abcdef0123456789abcdef.jpeg",
            "/api/bots/avatars/av_0123456789abcdef0123456789abcdef.JPG",
            "/api/bots/avatars/av_0123456789abcdef0123456789abcdef.webp?machine=node-1",
            "/api/bots/avatars/av_0123456789abcdef0123456789abcdef.gif",
            "/api/media-gen/file/render.webp?thumb=1",
            "  /api/media-gen/file/nested/out_1.png?thumb=1&v=2  ",
        )
        valid.forEach { path ->
            val validated = validateBotAvatarPath(path)
            assertEquals(path.trim(), validated)
            assertTrue("Expected valid: $path", isValidBotAvatarPath(path))
            assertTrue("Compatibility avatarPath.matches must delegate: $path", avatarPath.matches(path))
        }

        val invalid = listOf(
            "",
            "   ",
            "https://evil.test/api/bots/avatars/a.png",
            "/api/bots/avatars/../secret.png",
            "/api/bots/avatars/a%2e%2e/secret.png",
            "/api/bots/avatars/a.png?x=%2e%2e",
            "/api/bots/avatars/a.png?x=%2f",
            "/api/bots/avatars/a.png?x=%5c",
            "/api/bots/avatars/a.png#frag",
            "/api/bots/avatars//a.png",
            "/api/bots/avatars/a\\b.png",
            "/api/bots/avatars/a.svg",
            "/api/bots/avatars/a.html",
            "/api/other/file.png",
            "/api/bots/avatars/a.png\n",
            "/api/bots/avatars/" + "a".repeat(2050) + ".png",
        )
        invalid.forEach { path ->
            assertNull("Expected rejected: $path", validateBotAvatarPath(path))
            assertFalse("Expected invalid: $path", isValidBotAvatarPath(path))
            assertFalse("Compatibility avatarPath.matches must reject: $path", avatarPath.matches(path))
        }
    }

    @Test
    fun rs8_avatarPathRoutesThroughRustRuntimeAndNeverFallsBackOnRustRejection() = runTest {
        var rustValidateCalls = 0
        var rustBoolCalls = 0
        BotAvatarPathContract.setRuntimeOverrideForTests(
            validate = { raw ->
                rustValidateCalls++
                if (raw.contains("rust-blocked")) null else raw.trim()
            },
            isValid = { raw ->
                rustBoolCalls++
                !raw.contains("rust-blocked")
            },
        )

        // Valid path in fallback would be accepted, but Rust explicitly rejected it -> MUST stay rejected!
        val rustBlocked = "/api/bots/avatars/rust-blocked.png"
        assertNull(validateBotAvatarPath(rustBlocked))
        assertFalse(isValidBotAvatarPath(rustBlocked))
        assertEquals(1, rustValidateCalls)
        assertEquals(1, rustBoolCalls)

        val cache = LiveBotAvatarCache()
        val cacheFailure = runCatching {
            cache.getOrFetch("env-1", rustBlocked) { byteArrayOf(1, 2, 3) }
        }
        assertTrue("LiveBotAvatarCache must reject Rust-denied avatar path", cacheFailure.isFailure)
    }

    @Test
    fun rs8_zeroDuplicatedAvatarPathRegexesInOwnedCoreFiles() {
        val ownedFiles = listOf(
            "core/LiveBotAvatarCache.kt",
            "core/LiveGoatBotFullService.kt",
            "core/LiveBotRosterFrames.kt",
        )
        ownedFiles.forEach { rel ->
            val src = readAndroidMainSource(rel)
            assertFalse(
                "$rel must not declare a local avatarPath Regex",
                src.contains("Regex(\"/api/bots/avatars/"),
            )
            assertFalse(
                "$rel must not call legacy avatarPath.matches directly",
                src.contains("avatarPath.matches(") || src.contains("avatarPath::matches"),
            )
        }
    }

    // -------------------------------------------------------------------------
    // RS-8: Deterministic Bot Face Derivation (`deriveBotFace`)
    // -------------------------------------------------------------------------

    @Test
    fun rs8_deriveBotFaceMatchesRustGoldenVectorsAndHashesBotIdNotName() {
        // Golden vector from crates/goat2-client-ffi/src/mobile_ui_contracts_ffi.rs:389-393
        val face = BotFaceContractBridge.deriveBotFace("bot-1")
        assertEquals("drop", face.shape)
        assertEquals("dusk", face.paletteId)
        assertEquals("#7259D6", face.accentHex)
        assertEquals("#FFFFFF", face.accentForegroundHex)
        assertFalse(face.isGoat)

        // Member bot with blank avatar/color derives strictly from botId, ignoring display name renames.
        val beforeRename = goatBotFaceEntry(
            botId = "bot-1",
            botName = "Alpha",
            isMember = true,
        )
        val afterRename = goatBotFaceEntry(
            botId = "bot-1",
            botName = "Completely Renamed Bot",
            isMember = true,
        )
        assertEquals("drop", beforeRename.avatar)
        assertEquals("#7259D6", beforeRename.avatarColor)
        assertEquals(beforeRename.avatar, afterRename.avatar)
        assertEquals(beforeRename.avatarColor, afterRename.avatarColor)

        // Explicit valid hex color is preserved; invalid color falls back to derived accentHex.
        val explicitColor = goatBotFaceEntry(
            botId = "bot-1",
            botName = "Alpha",
            isMember = true,
            avatar = "cat",
            avatarColor = "#123456",
        )
        assertEquals("cat", explicitColor.avatar)
        assertEquals("#123456", explicitColor.avatarColor)

        val invalidColor = goatBotFaceEntry(
            botId = "bot-1",
            botName = "Alpha",
            isMember = true,
            avatar = "cat",
            avatarColor = "not-a-hex",
        )
        assertEquals("cat", invalidColor.avatar)
        assertEquals("#7259D6", invalidColor.avatarColor)

        // Main bot stays neutral goat without member accent color.
        val mainBot = goatBotFaceEntry(
            botId = "bot-1",
            botName = "GOAT",
            isMember = false,
        )
        assertEquals("goat", mainBot.avatar)
        assertNull(mainBot.avatarColor)
    }

    @Test
    fun rs8_deriveBotFaceRoutesThroughRustRuntimeWhenAvailable() {
        var calls = 0
        BotFaceContractBridge.setRuntimeOverrideForTests { botId ->
            calls++
            RustDerivedBotFace(
                shape = "star",
                shapeIndex = 13,
                paletteId = "ember",
                paletteIndex = 4,
                accentHex = "#E9782F",
                accentForegroundHex = "#000000",
                isGoat = false,
            )
        }
        val entry = goatBotFaceEntry(botId = "bot-rust-test", botName = "Helper", isMember = true)
        assertEquals(1, calls)
        assertEquals("star", entry.avatar)
        assertEquals("#E9782F", entry.avatarColor)
    }

    // -------------------------------------------------------------------------
    // RS-8: Mobile Theme Palettes (`resolveMobileThemePalette`)
    // -------------------------------------------------------------------------

    @Test
    fun rs8_themePalettesRouteThroughRustResolverAndNormalizeAliases() {
        val calls = mutableListOf<Pair<String, Boolean>>()
        val customAccent = "#1B4ED8"
        GoatThemePaletteBridge.setRuntimeOverrideForTests(
            normalizeId = { raw ->
                when (raw.trim().lowercase()) {
                    "iris", "iris-dark" -> GoatThemePaletteId.IRIS
                    else -> GoatThemePaletteId.STOCK
                }
            },
            resolvePalette = { themeId, isDark ->
                calls += themeId to isDark
                val base = GoatThemePaletteBridge.fallbackRustPalette(
                    GoatThemePaletteBridge.fallbackNormalizeThemeId(themeId),
                    isDark,
                )
                if (themeId == "iris" && isDark) base.copy(accent = customAccent, focus = customAccent) else base
            },
        )
        GoatThemePalettes.resetCacheForTests()

        val resolved = GoatThemePalettes.resolve("IRIS-DARK")
        assertEquals(GoatThemePaletteId.IRIS, resolved.id)
        assertEquals(Color(0xFF1B4ED8), resolved.dark.focus)
        assertEquals(Color(0xFF1B4ED8), resolved.dark.link)
        assertTrue(
            "Expected Rust resolveMobileThemePalette('iris', true) call, got $calls",
            calls.any { it.first == "iris" && it.second },
        )
    }

    // -------------------------------------------------------------------------
    // RS-7: Rust CJK Rich Markdown AST + StreamingMarkdownSession
    // -------------------------------------------------------------------------

    @Test
    fun rs7_parseRichBlocksProjectsFullRustAstWithCjkTableMathDetailsAndBudget() {
        val sampleSource = "# 제목\n\n본문\n\n```genui title=Card\n{}\n```\n\n<details open>\n<summary>세부</summary>\n\n- [x] 완료\n\n</details>"
        var capturedOptions: RustRichMarkdownOptions? = null

        RustRichMarkdownBridge.setRuntimeParserOverrideForTests { text, options ->
            capturedOptions = options
            RustRichMarkdownDocument(
                blocks = listOf(
                    RustRichMarkdownBlock(
                        id = 1L,
                        span = RustMarkdownSpan(0, 8, 0, 4),
                        nodes = listOf(
                            RustRichMarkdownBlockNode(
                                parent = null,
                                depth = 0,
                                span = RustMarkdownSpan(0, 8, 0, 4),
                                kind = RustRichMarkdownNodeKind.Heading(
                                    level = 1,
                                    setext = false,
                                    text = plainRustText("제목"),
                                ),
                            ),
                        ),
                    ),
                    RustRichMarkdownBlock(
                        id = 2L,
                        span = RustMarkdownSpan(10, 16, 6, 8),
                        nodes = listOf(
                            RustRichMarkdownBlockNode(
                                parent = null,
                                depth = 0,
                                span = RustMarkdownSpan(10, 16, 6, 8),
                                kind = RustRichMarkdownNodeKind.Paragraph(
                                    text = plainRustText("본문"),
                                ),
                            ),
                        ),
                    ),
                    RustRichMarkdownBlock(
                        id = 3L,
                        span = RustMarkdownSpan(18, 42, 10, 34),
                        nodes = listOf(
                            RustRichMarkdownBlockNode(
                                parent = null,
                                depth = 0,
                                span = RustMarkdownSpan(18, 42, 10, 34),
                                kind = RustRichMarkdownNodeKind.CodeBlock(
                                    fenced = true,
                                    fenceClosed = true,
                                    info = "genui title=Card",
                                    language = "genui",
                                    code = "{}",
                                ),
                            ),
                        ),
                    ),
                    RustRichMarkdownBlock(
                        id = 4L,
                        span = RustMarkdownSpan(44, 90, 36, 80),
                        nodes = listOf(
                            RustRichMarkdownBlockNode(
                                parent = null,
                                depth = 0,
                                span = RustMarkdownSpan(44, 90, 36, 80),
                                kind = RustRichMarkdownNodeKind.Details(
                                    summary = "세부",
                                    summaryText = plainRustText("세부"),
                                    open = true,
                                    closed = true,
                                ),
                            ),
                            RustRichMarkdownBlockNode(
                                parent = 0,
                                depth = 1,
                                span = RustMarkdownSpan(70, 80, 62, 70),
                                kind = RustRichMarkdownNodeKind.ListBlock(
                                    ordered = false,
                                    start = 1,
                                    tight = true,
                                    marker = "-",
                                ),
                            ),
                            RustRichMarkdownBlockNode(
                                parent = 1,
                                depth = 2,
                                span = RustMarkdownSpan(70, 80, 62, 70),
                                kind = RustRichMarkdownNodeKind.ListItem(checked = true),
                            ),
                            RustRichMarkdownBlockNode(
                                parent = 2,
                                depth = 3,
                                span = RustMarkdownSpan(76, 80, 68, 70),
                                kind = RustRichMarkdownNodeKind.Paragraph(
                                    text = plainRustText("완료"),
                                ),
                            ),
                        ),
                    ),
                    RustRichMarkdownBlock(
                        id = 5L,
                        span = RustMarkdownSpan(92, 110, 82, 95),
                        nodes = listOf(
                            RustRichMarkdownBlockNode(
                                parent = null,
                                depth = 0,
                                span = RustMarkdownSpan(92, 110, 82, 95),
                                kind = RustRichMarkdownNodeKind.Table(
                                    alignments = listOf(TableColumnAlignment.START, TableColumnAlignment.END),
                                    header = listOf(
                                        RustRichMarkdownTableCell(plainRustText("항목")),
                                        RustRichMarkdownTableCell(plainRustText("값")),
                                    ),
                                    rows = listOf(
                                        listOf(
                                            RustRichMarkdownTableCell(plainRustText("a | b")),
                                            RustRichMarkdownTableCell(plainRustText("42")),
                                        ),
                                    ),
                                ),
                            ),
                        ),
                    ),
                    RustRichMarkdownBlock(
                        id = 6L,
                        span = RustMarkdownSpan(112, 125, 97, 110),
                        nodes = listOf(
                            RustRichMarkdownBlockNode(
                                parent = null,
                                depth = 0,
                                span = RustMarkdownSpan(112, 125, 97, 110),
                                kind = RustRichMarkdownNodeKind.MathBlock(
                                    tex = "x^2 + 1",
                                    raw = "$$\nx^2 + 1\n$$",
                                    closed = true,
                                ),
                            ),
                        ),
                    ),
                ),
            )
        }

        val blocks = parseRichBlocks(sampleSource)
        assertNotNull(capturedOptions)
        assertEquals(6, blocks.size)
        assertEquals(RichBlock.Heading(1, "제목", 0), blocks[0])
        assertEquals(RichBlock.Paragraph("본문", 6), blocks[1])

        val fence = blocks[2] as RichBlock.Fence
        assertEquals("genui", fence.language)
        assertEquals("title=Card", fence.meta)
        assertTrue(fence.closed)
        assertTrue("GenUI budget must propagate to Rust-parsed fences", fence.budgetedGenUi)

        val details = blocks[3] as RichBlock.Details
        assertEquals("세부", details.summary)
        assertTrue(details.open)
        val list = details.children.single() as RichBlock.ListBlock
        assertEquals(listOf("[x] 완료"), list.items)

        val table = blocks[4] as RichBlock.Table
        assertEquals(listOf(TableColumnAlignment.START, TableColumnAlignment.END), table.alignments)
        assertEquals(listOf("항목", "값"), table.header)
        assertEquals(listOf(listOf("a | b", "42")), table.rows)

        val math = blocks[5] as RichBlock.MathDisplay
        assertEquals("x^2 + 1", math.tex)
    }

    @Test
    fun rs7_inlineMarkdownUsesRustRunsForCjkEmphasisLinksMathAndBlocksDangerousSchemes() {
        val colors = InlineMarkdownColors(Color.Blue, Color.Black, Color.LightGray)
        val display = "하느냐?가 https://goat.si/docs에서 xss x^2"

        RustRichMarkdownBridge.setRuntimeParserOverrideForTests { _, _ ->
            RustRichMarkdownDocument(
                blocks = listOf(
                    RustRichMarkdownBlock(
                        id = 1L,
                        span = RustMarkdownSpan(0, 60, 0, display.length.toLong()),
                        nodes = listOf(
                            RustRichMarkdownBlockNode(
                                parent = null,
                                depth = 0,
                                span = RustMarkdownSpan(0, 60, 0, display.length.toLong()),
                                kind = RustRichMarkdownNodeKind.Paragraph(
                                    text = RustRichMarkdownText(
                                        text = display,
                                        runs = listOf(
                                            RustRichMarkdownInlineRun(
                                                kind = RustRichMarkdownRunKind.TEXT,
                                                styleMask = RustRichMarkdownBridge.STYLE_STRONG,
                                                displayUtf16Start = 0,
                                                displayUtf16End = 4,
                                            ),
                                            RustRichMarkdownInlineRun(
                                                kind = RustRichMarkdownRunKind.TEXT,
                                                styleMask = 0,
                                                displayUtf16Start = 4,
                                                displayUtf16End = 6,
                                            ),
                                            RustRichMarkdownInlineRun(
                                                kind = RustRichMarkdownRunKind.TEXT,
                                                styleMask = 0,
                                                linkIndex = 0,
                                                displayUtf16Start = 6,
                                                displayUtf16End = 26,
                                            ),
                                            RustRichMarkdownInlineRun(
                                                kind = RustRichMarkdownRunKind.TEXT,
                                                styleMask = 0,
                                                displayUtf16Start = 26,
                                                displayUtf16End = 29,
                                            ),
                                            RustRichMarkdownInlineRun(
                                                kind = RustRichMarkdownRunKind.TEXT,
                                                styleMask = RustRichMarkdownBridge.STYLE_EMPHASIS or
                                                    RustRichMarkdownBridge.STYLE_STRIKETHROUGH,
                                                linkIndex = 1,
                                                displayUtf16Start = 29,
                                                displayUtf16End = 32,
                                            ),
                                            RustRichMarkdownInlineRun(
                                                kind = RustRichMarkdownRunKind.TEXT,
                                                styleMask = 0,
                                                displayUtf16Start = 32,
                                                displayUtf16End = 33,
                                            ),
                                            RustRichMarkdownInlineRun(
                                                kind = RustRichMarkdownRunKind.INLINE_MATH,
                                                styleMask = 0,
                                                mathIndex = 0,
                                                displayUtf16Start = 33,
                                                displayUtf16End = 36,
                                            ),
                                        ),
                                        links = listOf(
                                            RustMarkdownLink(
                                                kind = RustMarkdownLinkKind.AUTOLINK,
                                                href = "https://goat.si/docs",
                                                title = null,
                                                isBlocked = false,
                                            ),
                                            RustMarkdownLink(
                                                kind = RustMarkdownLinkKind.INLINE,
                                                href = "javascript:alert(1)",
                                                title = null,
                                                isBlocked = true,
                                            ),
                                        ),
                                        mathRanges = listOf(
                                            RustRichMarkdownMathRange(displayMode = false, tex = "x^2"),
                                        ),
                                    ),
                                ),
                            ),
                        ),
                    ),
                ),
            )
        }

        val annotated = inlineMarkdown(
            text = "**하느냐?**가 https://goat.si/docs에서 *~~[xss](javascript:alert(1))~~* \$x^2\$",
            colors = colors,
            mathEnabled = true,
        )
        val strong = annotated.spanStyles.first { it.item.fontWeight == FontWeight.SemiBold }
        assertEquals("하느냐?", annotated.text.substring(strong.start, strong.end))

        val links = annotated.getStringAnnotations(LINK_TAG, 0, annotated.length)
        assertEquals(listOf("https://goat.si/docs"), links.map { it.item })
        assertTrue(annotated.spanStyles.any { it.item.fontStyle == FontStyle.Italic })
        assertTrue(annotated.spanStyles.any { it.item.textDecoration == TextDecoration.LineThrough })

        val mathAnnotations = annotated.getStringAnnotations(INLINE_MATH_TAG, 0, annotated.length)
        assertEquals(listOf("x^2"), mathAnnotations.map { it.item })
        assertTrue(annotated.getStringAnnotations(THREAD_CHIP_TAG, 0, annotated.length).isEmpty())
    }

    @Test
    fun rs7_streamingSessionAndThreadCacheAndCodeBlockOpenFenceRouteThroughRust() {
        var appendCount = 0
        var resetCount = 0
        var lastDocText = ""

        RustRichMarkdownBridge.setStreamingSessionFactoryOverrideForTests {
            object : RustStreamingMarkdownSession {
                private val buffer = StringBuilder()

                override fun appendDelta(chunk: String) {
                    appendCount++
                    buffer.append(chunk)
                    lastDocText = buffer.toString()
                }

                override fun reset(fullText: String) {
                    resetCount++
                    buffer.clear()
                    buffer.append(fullText)
                    lastDocText = fullText
                }

                override fun richSnapshot(options: RustRichMarkdownOptions): RustRichMarkdownDocument {
                    val text = buffer.toString()
                    return RustRichMarkdownDocument(
                        blocks = listOf(
                            RustRichMarkdownBlock(
                                id = 1L,
                                span = RustMarkdownSpan(0, text.length.toLong(), 0, text.length.toLong()),
                                nodes = listOf(
                                    RustRichMarkdownBlockNode(
                                        parent = null,
                                        depth = 0,
                                        span = RustMarkdownSpan(0, text.length.toLong(), 0, text.length.toLong()),
                                        kind = RustRichMarkdownNodeKind.Paragraph(plainRustText(text)),
                                    ),
                                ),
                            ),
                        ),
                    )
                }

                override fun close() = Unit
            }
        }

        val streamingParser = StreamingRichMarkdownParser()
        val first = streamingParser.update("Hello ")
        val second = streamingParser.update("Hello world")
        val resetDoc = streamingParser.update("Replaced")

        assertEquals(2, appendCount)
        assertEquals(1, resetCount)
        assertEquals("Replaced", lastDocText)
        assertEquals(listOf(RichBlock.Paragraph("Hello ", 0)), first.blocks)
        assertEquals(listOf(RichBlock.Paragraph("Hello world", 0)), second.blocks)
        assertEquals(listOf(RichBlock.Paragraph("Replaced", 0)), resetDoc.blocks)

        // ThreadMarkdownBlockCache + CodeBlockMarkdown.openFenceCode
        RustRichMarkdownBridge.setRuntimeParserOverrideForTests { _, _ ->
            RustRichMarkdownDocument(
                blocks = listOf(
                    RustRichMarkdownBlock(
                        id = 1L,
                        span = RustMarkdownSpan(0, 10, 0, 10),
                        nodes = listOf(
                            RustRichMarkdownBlockNode(
                                parent = null,
                                depth = 0,
                                span = RustMarkdownSpan(0, 10, 0, 10),
                                kind = RustRichMarkdownNodeKind.CodeBlock(
                                    fenced = true,
                                    fenceClosed = false,
                                    info = "kotlin",
                                    language = "kotlin",
                                    code = "val x = 1",
                                ),
                            ),
                        ),
                    ),
                ),
            )
        }

        assertEquals("val x = 1", openFenceCode("```kotlin\nval x = 1"))
        val cached = ThreadMarkdownBlockCache.getOrParse("```kotlin\nval x = 1")
        assertEquals(listOf(MarkdownBlock.CodeBlock("kotlin", "val x = 1")), cached)
        assertEquals(1L, ThreadMarkdownBlockCache.parseCount)
        // Second call hits LRU cache
        assertEquals(cached, ThreadMarkdownBlockCache.getOrParse("```kotlin\nval x = 1"))
        assertEquals(1L, ThreadMarkdownBlockCache.parseCount)
    }

    private fun plainRustText(value: String): RustRichMarkdownText = RustRichMarkdownText(
        text = value,
        runs = listOf(
            RustRichMarkdownInlineRun(
                kind = RustRichMarkdownRunKind.TEXT,
                styleMask = 0,
                displayUtf16Start = 0,
                displayUtf16End = value.length,
            ),
        ),
    )

    private fun readAndroidMainSource(relativePath: String): String {
        val candidates = listOf(
            File("src/main/java/si/goat/mobile/$relativePath"),
            File("app/src/main/java/si/goat/mobile/$relativePath"),
            File("apps/mobile-android/app/src/main/java/si/goat/mobile/$relativePath"),
        )
        return candidates.firstOrNull { it.isFile }?.readText()
            ?: error("Missing source file $relativePath from ${File(".").absolutePath}")
    }
}
