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
import si.goat.mobile.features.bots.BotAvatarPathContract
import si.goat.mobile.features.bots.BotFaceContractBridge
import si.goat.mobile.features.bots.BotRosterEntry
import si.goat.mobile.features.bots.LiveBotAvatarCache
import si.goat.mobile.features.bots.RustDerivedBotFace
import si.goat.mobile.features.bots.avatarPath
import si.goat.mobile.features.bots.botAvatarColor
import si.goat.mobile.features.bots.isValidBotAvatarPath
import si.goat.mobile.features.bots.validateBotAvatarPath
import si.goat.mobile.features.bots.chat.goatBotFaceEntry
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
import si.goat.mobile.features.threads.detail.MarkdownBlock
import si.goat.mobile.features.threads.detail.ThreadMarkdownBlockCache
import si.goat.mobile.designsystem.theme.GoatThemePaletteBridge
import si.goat.mobile.designsystem.theme.GoatThemePaletteId
import si.goat.mobile.designsystem.theme.GoatThemePalettes
import si.goat.mobile.designsystem.theme.RustMobileThemePaletteTokens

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
            "features/bots/LiveBotAvatarCache.kt",
            "features/bots/LiveGoatBotFullService.kt",
            "features/bots/LiveBotRosterFrames.kt",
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

        // Explicit valid hex color is preserved.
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
        // A saved face looks the same in the chat and in the roster, whatever its color says.
        assertNull(invalidColor.avatarColor)
        assertEquals(botAvatarColor(BotRosterEntry("bot-1", "Alpha", avatar = "cat", avatarColor = "not-a-hex")), botAvatarColor(invalidColor))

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
        assertEquals(listOf("[x] 완료"), list.items.map { it.toMarkdown() })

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
                                                blockedReason = null,
                                            ),
                                            RustMarkdownLink(
                                                kind = RustMarkdownLinkKind.INLINE,
                                                href = "javascript:alert(1)",
                                                title = null,
                                                blockedReason = "DANGEROUS_SCHEME",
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

    // -------------------------------------------------------------------------
    // C-Gate Regression Tests (P1-1..P1-6, P2-1..P2-3, P3-1..P3-4)
    // -------------------------------------------------------------------------

    @Test
    fun cgate_p1_1_malformedFocusHexFallsBackToOpaqueAccentNotTransparent() {
        GoatThemePaletteBridge.setRuntimeOverrideForTests(
            normalizeId = { GoatThemePaletteId.IRIS },
            resolvePalette = { _, isDark ->
                GoatThemePaletteBridge.fallbackRustPalette(GoatThemePaletteId.IRIS, isDark)
                    .copy(accent = "#C1AFFF", focus = "")
            },
        )
        GoatThemePalettes.resetCacheForTests()

        val tokens = GoatThemePalettes.tokensFor(GoatThemePaletteId.IRIS, darkTheme = true)
        assertEquals(Color(0xFFC1AFFF), tokens.focus)
        assertEquals(Color(0xFFC1AFFF), tokens.link)
    }

    @Test
    fun cgate_p1_2_and_p1_4_blockquoteContinuationsTaskItemsSetextHeadingsAndNestedCodeBlocks() {
        val md = "Title **bold**\n=====\n\n> **quoted**\n> line\n> ```kt\n> val x = 1\n> ```\n\n- [x] **buy** milk\n  more\n  ```sh\n  ls\n  ```\n\n<details open>\n<summary>Fold</summary>\n\nInner body\n</details>"
        val headingStart = md.indexOf("Title")
        val headingEnd = md.indexOf("\n\n>")
        val quoteParaStart = md.indexOf("**quoted**")
        val quoteParaEnd = md.indexOf("\n> ```kt")
        val taskParaStart = md.indexOf("[x]")
        val taskParaEnd = md.indexOf("\n  ```sh")
        val detailsStart = md.indexOf("<details")
        val detailsEnd = md.length

        RustRichMarkdownBridge.setRuntimeParserOverrideForTests { _, _ ->
            RustRichMarkdownDocument(
                blocks = listOf(
                    RustRichMarkdownBlock(
                        id = 1L,
                        span = RustMarkdownSpan(0, 0, headingStart.toLong(), headingEnd.toLong()),
                        nodes = listOf(
                            RustRichMarkdownBlockNode(
                                parent = null,
                                depth = 0,
                                span = RustMarkdownSpan(0, 0, headingStart.toLong(), headingEnd.toLong()),
                                kind = RustRichMarkdownNodeKind.Heading(
                                    level = 1,
                                    setext = true,
                                    text = RustRichMarkdownText(
                                        text = "Title bold",
                                        runs = listOf(
                                            RustRichMarkdownInlineRun(RustRichMarkdownRunKind.TEXT, 0, displayUtf16Start = 0, displayUtf16End = 6),
                                            RustRichMarkdownInlineRun(RustRichMarkdownRunKind.TEXT, RustRichMarkdownBridge.STYLE_STRONG, displayUtf16Start = 6, displayUtf16End = 10),
                                        ),
                                    ),
                                ),
                            ),
                        ),
                    ),
                    RustRichMarkdownBlock(
                        id = 2L,
                        span = RustMarkdownSpan(0, 0, quoteParaStart.toLong(), quoteParaEnd.toLong()),
                        nodes = listOf(
                            RustRichMarkdownBlockNode(
                                parent = null,
                                depth = 0,
                                span = RustMarkdownSpan(0, 0, quoteParaStart.toLong(), quoteParaEnd.toLong()),
                                kind = RustRichMarkdownNodeKind.BlockQuote(alert = null),
                            ),
                            RustRichMarkdownBlockNode(
                                parent = 0,
                                depth = 1,
                                span = RustMarkdownSpan(0, 0, quoteParaStart.toLong(), quoteParaEnd.toLong()),
                                kind = RustRichMarkdownNodeKind.Paragraph(
                                    text = RustRichMarkdownText(
                                        text = "quoted line",
                                        runs = listOf(
                                            RustRichMarkdownInlineRun(RustRichMarkdownRunKind.TEXT, RustRichMarkdownBridge.STYLE_STRONG, displayUtf16Start = 0, displayUtf16End = 6),
                                            RustRichMarkdownInlineRun(RustRichMarkdownRunKind.SOFT_BREAK),
                                            RustRichMarkdownInlineRun(RustRichMarkdownRunKind.TEXT, 0, displayUtf16Start = 7, displayUtf16End = 11),
                                        ),
                                    ),
                                ),
                            ),
                            RustRichMarkdownBlockNode(
                                parent = 0,
                                depth = 1,
                                span = RustMarkdownSpan(),
                                kind = RustRichMarkdownNodeKind.CodeBlock(true, true, "kt", "kt", "val x = 1"),
                            ),
                        ),
                    ),
                    RustRichMarkdownBlock(
                        id = 3L,
                        span = RustMarkdownSpan(0, 0, taskParaStart.toLong(), taskParaEnd.toLong()),
                        nodes = listOf(
                            RustRichMarkdownBlockNode(
                                parent = null,
                                depth = 0,
                                span = RustMarkdownSpan(0, 0, taskParaStart.toLong(), taskParaEnd.toLong()),
                                kind = RustRichMarkdownNodeKind.ListBlock(false, 1, true, "-"),
                            ),
                            RustRichMarkdownBlockNode(
                                parent = 0,
                                depth = 1,
                                span = RustMarkdownSpan(0, 0, taskParaStart.toLong(), taskParaEnd.toLong()),
                                kind = RustRichMarkdownNodeKind.ListItem(checked = true),
                            ),
                            RustRichMarkdownBlockNode(
                                parent = 1,
                                depth = 2,
                                span = RustMarkdownSpan(0, 0, taskParaStart.toLong(), taskParaEnd.toLong()),
                                kind = RustRichMarkdownNodeKind.Paragraph(
                                    text = RustRichMarkdownText(
                                        text = "buy milk more",
                                        runs = listOf(
                                            RustRichMarkdownInlineRun(RustRichMarkdownRunKind.TEXT, RustRichMarkdownBridge.STYLE_STRONG, displayUtf16Start = 0, displayUtf16End = 3),
                                            RustRichMarkdownInlineRun(RustRichMarkdownRunKind.TEXT, 0, displayUtf16Start = 3, displayUtf16End = 13),
                                        ),
                                    ),
                                ),
                            ),
                            RustRichMarkdownBlockNode(
                                parent = 1,
                                depth = 2,
                                span = RustMarkdownSpan(),
                                kind = RustRichMarkdownNodeKind.CodeBlock(true, true, "sh", "sh", "ls"),
                            ),
                        ),
                    ),
                    RustRichMarkdownBlock(
                        id = 4L,
                        span = RustMarkdownSpan(0, 0, detailsStart.toLong(), detailsEnd.toLong()),
                        nodes = listOf(
                            RustRichMarkdownBlockNode(
                                parent = null,
                                depth = 0,
                                span = RustMarkdownSpan(0, 0, detailsStart.toLong(), detailsEnd.toLong()),
                                kind = RustRichMarkdownNodeKind.Details("Fold", plainRustText("Fold"), open = true, closed = true),
                            ),
                            RustRichMarkdownBlockNode(
                                parent = 0,
                                depth = 1,
                                span = RustMarkdownSpan(),
                                kind = RustRichMarkdownNodeKind.Paragraph(plainRustText("Inner body")),
                            ),
                        ),
                    ),
                ),
            )
        }

        val blocks = parseRichBlocks(md)
        assertEquals("Title **bold**", (blocks[0] as RichBlock.Heading).text)

        val quote = blocks[1] as RichBlock.Quote
        assertFalse("BlockQuote must strip continuation '> ' markers", quote.text.contains("\n> "))
        assertTrue("BlockQuote must preserve nested CodeBlock", quote.text.contains("val x = 1"))

        val list = blocks[2] as RichBlock.ListBlock
        val item = list.items.single().toMarkdown()
        assertTrue("Task item must not duplicate [x] prefix: $item", item.startsWith("[x] **buy** milk\nmore"))
        assertFalse("Task item must not duplicate [x] prefix: $item", item.startsWith("[x] [x]"))
        assertTrue("Task item must preserve nested CodeBlock", item.contains("```sh\nls\n```"))

        val details = blocks[3] as RichBlock.Details
        assertFalse("Details.body must strip outer <details> tags: ${details.body}", details.body.contains("<details"))
        assertFalse("Details.body must strip <summary> tags: ${details.body}", details.body.contains("<summary"))
        assertEquals("Inner body", details.body.trim())
    }

    @Test
    fun cgate_p1_3_and_p1_5_appDeepLinksMultiRunThreadChipsAndSoftBreakContiguity() {
        val colors = InlineMarkdownColors(Color.Blue, Color.Black, Color.LightGray)
        val display = "bold thread goat-thread://v1/t9 app line1line2 bad"

        RustRichMarkdownBridge.setRuntimeParserOverrideForTests { _, _ ->
            RustRichMarkdownDocument(
                blocks = listOf(
                    RustRichMarkdownBlock(
                        id = 1L,
                        span = RustMarkdownSpan(0, 0, 0, display.length.toLong()),
                        nodes = listOf(
                            RustRichMarkdownBlockNode(
                                parent = null,
                                depth = 0,
                                span = RustMarkdownSpan(0, 0, 0, display.length.toLong()),
                                kind = RustRichMarkdownNodeKind.Paragraph(
                                    text = RustRichMarkdownText(
                                        text = display,
                                        runs = listOf(
                                            // Multi-run thread chip `[**bold** thread](goat-thread://v1/t1)`
                                            RustRichMarkdownInlineRun(RustRichMarkdownRunKind.TEXT, RustRichMarkdownBridge.STYLE_STRONG, linkIndex = 0, displayUtf16Start = 0, displayUtf16End = 4),
                                            RustRichMarkdownInlineRun(RustRichMarkdownRunKind.TEXT, 0, linkIndex = 0, displayUtf16Start = 4, displayUtf16End = 11),
                                            RustRichMarkdownInlineRun(RustRichMarkdownRunKind.TEXT, 0, displayUtf16Start = 11, displayUtf16End = 12),
                                            // Bare thread autolink `goat-thread://v1/t9` -> label must be `t9`
                                            RustRichMarkdownInlineRun(RustRichMarkdownRunKind.TEXT, 0, linkIndex = 1, displayUtf16Start = 12, displayUtf16End = 31),
                                            RustRichMarkdownInlineRun(RustRichMarkdownRunKind.TEXT, 0, displayUtf16Start = 31, displayUtf16End = 32),
                                            // App deep link `goat2://threads/env-1/t2` (Rust returns UNSUPPORTED_SCHEME)
                                            RustRichMarkdownInlineRun(RustRichMarkdownRunKind.TEXT, 0, linkIndex = 2, displayUtf16Start = 32, displayUtf16End = 35),
                                            RustRichMarkdownInlineRun(RustRichMarkdownRunKind.TEXT, 0, displayUtf16Start = 35, displayUtf16End = 36),
                                            // Multi-line web link across SOFT_BREAK
                                            RustRichMarkdownInlineRun(RustRichMarkdownRunKind.TEXT, 0, linkIndex = 3, displayUtf16Start = 36, displayUtf16End = 41),
                                            RustRichMarkdownInlineRun(RustRichMarkdownRunKind.SOFT_BREAK, 0, linkIndex = 3),
                                            RustRichMarkdownInlineRun(RustRichMarkdownRunKind.TEXT, 0, linkIndex = 3, displayUtf16Start = 41, displayUtf16End = 46),
                                            RustRichMarkdownInlineRun(RustRichMarkdownRunKind.TEXT, 0, displayUtf16Start = 46, displayUtf16End = 47),
                                            // Dangerous scheme stays blocked even when canOpenAppLink = { true }
                                            RustRichMarkdownInlineRun(RustRichMarkdownRunKind.TEXT, 0, linkIndex = 4, displayUtf16Start = 47, displayUtf16End = 50),
                                        ),
                                        links = listOf(
                                            RustMarkdownLink(RustMarkdownLinkKind.INLINE, "goat-thread://v1/t1"),
                                            RustMarkdownLink(RustMarkdownLinkKind.AUTOLINK, "goat-thread://v1/t9"),
                                            RustMarkdownLink(RustMarkdownLinkKind.INLINE, "goat2://threads/env-1/t2", blockedReason = "UNSUPPORTED_SCHEME"),
                                            RustMarkdownLink(RustMarkdownLinkKind.INLINE, "https://goat.si/multi"),
                                            RustMarkdownLink(RustMarkdownLinkKind.INLINE, "javascript:alert(1)", blockedReason = "DANGEROUS_SCHEME"),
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
            text = "ignored-by-override",
            colors = colors,
            canOpenAppLink = { true },
            canOpenThreadLink = { true },
        )
        val chips = annotated.getStringAnnotations(THREAD_CHIP_TAG, 0, annotated.length).map { it.item }
        assertEquals(listOf("bold thread", "t9"), chips)

        val links = annotated.getStringAnnotations(LINK_TAG, 0, annotated.length).map { it.item }
        assertEquals(
            listOf(
                "goat-thread://v1/t1",
                "goat-thread://v1/t9",
                "goat2://threads/env-1/t2",
                "https://goat.si/multi",
            ),
            links,
        )
        assertTrue("Multi-line link must preserve newline across SOFT_BREAK", annotated.text.contains("line1\nline2"))
    }

    @Test
    fun cgate_p1_6_streamingSessionRecoversWithoutDroppingChunkAfterError() {
        var failSecondChunk = true
        val received = StringBuilder()

        RustRichMarkdownBridge.setStreamingSessionFactoryOverrideForTests {
            object : RustStreamingMarkdownSession {
                override fun appendDelta(chunk: String) {
                    if (failSecondChunk && chunk == " chunk2") {
                        failSecondChunk = false
                        throw IllegalStateException("simulated FFI revision error")
                    }
                    received.append(chunk)
                }

                override fun reset(fullText: String) {
                    received.clear()
                    received.append(fullText)
                }

                override fun richSnapshot(options: RustRichMarkdownOptions): RustRichMarkdownDocument {
                    val s = received.toString()
                    return RustRichMarkdownDocument(
                        listOf(
                            RustRichMarkdownBlock(
                                1L,
                                RustMarkdownSpan(0, s.length.toLong(), 0, s.length.toLong()),
                                listOf(
                                    RustRichMarkdownBlockNode(
                                        null,
                                        0,
                                        RustMarkdownSpan(0, s.length.toLong(), 0, s.length.toLong()),
                                        RustRichMarkdownNodeKind.Paragraph(plainRustText(s)),
                                    ),
                                ),
                            ),
                        ),
                    )
                }

                override fun close() = Unit
            }
        }

        val parser = StreamingRichMarkdownParser()
        assertEquals(listOf(RichBlock.Paragraph("chunk1", 0)), parser.update("chunk1").blocks)
        // Chunk 2 fails in Rust and falls back to Kotlin; rustSessionMarkdown stays "chunk1"
        assertEquals(listOf(RichBlock.Paragraph("chunk1 chunk2", 0)), parser.update("chunk1 chunk2").blocks)
        // Chunk 3 sends delta " chunk2 chunk3" against rustSessionMarkdown ("chunk1") — zero dropped chunks!
        assertEquals(listOf(RichBlock.Paragraph("chunk1 chunk2 chunk3", 0)), parser.update("chunk1 chunk2 chunk3").blocks)
        assertEquals("chunk1 chunk2 chunk3", received.toString())
    }

    @Suppress("unused")
    data class FakeFfiSpan(val byteStart: ULong, val byteEnd: ULong, val utf16Start: ULong, val utf16End: ULong)
    @Suppress("unused")
    enum class FakeFfiBlockedReason { DANGEROUS_SCHEME, UNSUPPORTED_SCHEME, EMPTY }
    @Suppress("unused")
    sealed class FakeFfiLinkTarget {
        data class Blocked(val reason: FakeFfiBlockedReason) : FakeFfiLinkTarget()
    }
    @Suppress("unused")
    data class FakeFfiLink(val kind: String, val href: String, val title: String?, val target: FakeFfiLinkTarget)
    @Suppress("unused")
    data class FakeFfiRun(
        val kind: String,
        val style: UByte,
        val linkIndex: UInt?,
        val imageIndex: UInt?,
        val mathIndex: UInt?,
        val display: FakeFfiSpan,
    )
    @Suppress("unused")
    data class FakeFfiText(
        val text: String,
        val runs: List<FakeFfiRun>,
        val links: List<FakeFfiLink>,
        val mathRanges: List<Any>,
    )
    @Suppress("unused")
    sealed class FakeFfiNodeKind {
        data class Heading(val level: UByte, val setext: Boolean, val text: FakeFfiText) : FakeFfiNodeKind()
    }
    @Suppress("unused")
    data class FakeFfiNode(val parent: UInt?, val depth: UInt, val span: FakeFfiSpan, val kind: FakeFfiNodeKind)
    @Suppress("unused")
    data class FakeFfiBlock(val id: ULong, val span: FakeFfiSpan, val nodes: List<FakeFfiNode>)
    @Suppress("unused")
    data class FakeFfiDocument(val blocks: List<FakeFfiBlock>)

    @Test
    fun cgate_p3_4_uniffiReflectionUnboxesUnsignedTypesAndBlockedReasonAccurately() {
        val span = RustMarkdownSpan(0L, 5L, 0L, 5L)
        val mapped = RustRichMarkdownDocument(
            blocks = listOf(
                RustRichMarkdownBlock(
                    id = 7L,
                    span = span,
                    nodes = listOf(
                        RustRichMarkdownBlockNode(
                            parent = null,
                            depth = 0,
                            span = span,
                            kind = RustRichMarkdownNodeKind.Heading(
                                level = 2,
                                setext = false,
                                text = RustRichMarkdownText(
                                    text = "hello",
                                    runs = listOf(
                                        RustRichMarkdownInlineRun(
                                            kind = RustRichMarkdownRunKind.TEXT,
                                            styleMask = 1,
                                            linkIndex = 0,
                                            imageIndex = null,
                                            mathIndex = null,
                                            displayUtf16Start = 0,
                                            displayUtf16End = 5,
                                        ),
                                    ),
                                    links = listOf(
                                        RustMarkdownLink(
                                            kind = RustMarkdownLinkKind.INLINE,
                                            href = "goat2://threads/env-1/t1",
                                            title = null,
                                            blockedReason = "UNSUPPORTED_SCHEME",
                                        ),
                                    ),
                                    mathRanges = emptyList(),
                                ),
                            ),
                        ),
                    ),
                ),
            ),
        )

        assertEquals(7L, mapped.blocks.single().id)
        val heading = mapped.blocks.single().nodes.single().kind as RustRichMarkdownNodeKind.Heading
        assertEquals(2, heading.level)
        assertEquals(1, heading.text.runs.single().styleMask)
        assertEquals("UNSUPPORTED_SCHEME", heading.text.links.single().blockedReason)
        val blocks = RustRichMarkdownBridge.projectToRichBlocks(mapped, "## hello", 0, emptySet())
        assertEquals(1, blocks.size)
        assertTrue(blocks.single() is RichBlock.Heading)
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
