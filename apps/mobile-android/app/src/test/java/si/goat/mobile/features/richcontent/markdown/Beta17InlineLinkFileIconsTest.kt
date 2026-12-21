package si.goat.mobile.features.richcontent.markdown

import androidx.compose.ui.graphics.Color
import java.io.File
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * Beta .17 P0 UX parity tests for inline source-control link icons and inline file link chips.
 * Verifies RN 1:1 parity against:
 * - `packages/goat2-client/src/forge-definitions/`
 * - `apps/mobile/src/lib/markdownLinks.ts`
 * - `apps/mobile/src/lib/markdownLinkIcons.ts`
 * - `apps/mobile/src/lib/markdownFileIcons.ts`
 * - `apps/mobile/src/native/useEnrichedLinkVariants.ts`
 */
class Beta17InlineLinkFileIconsTest {
    private val colors = InlineMarkdownColors(Color.Blue, Color.Black, Color.LightGray)

    @After
    fun tearDown() {
        RustRichMarkdownBridge.resetForTests()
    }

    @Test
    fun resolvesAllSevenSourceControlHostsAndTintFlagsMatchingRn() {
        data class HostCase(val host: String, val expectedKind: String, val expectedTints: Boolean)

        val expected = listOf(
            HostCase("github.com", "github", true),
            HostCase("gist.github.com", "github", true),
            HostCase("GitHub.COM", "github", true),
            HostCase("origin.cursor.com", "cursor-origin", true),
            HostCase("sub.origin.cursor.com", "cursor-origin", true),
            HostCase("gitlab.com", "gitlab", false),
            HostCase("docs.GitLab.com", "gitlab", false),
            HostCase("git.cafe", "gitcafe", false),
            HostCase("www.git.cafe", "gitcafe", false),
            HostCase("codeberg.org", "forgejo", false),
            HostCase("docs.codeberg.org", "forgejo", false),
            HostCase("bitbucket.org", "bitbucket", false),
            HostCase("api.bitbucket.org", "bitbucket", false),
            HostCase("dev.azure.com", "azure-devops", false),
            HostCase("ssh.dev.azure.com", "azure-devops", false),
            HostCase("contoso.visualstudio.com", "azure-devops", false),
        )

        for (tc in expected) {
            val resolved = resolveSourceControlLinkIconForHost(tc.host)
            assertNotNull("Expected source-control icon for host ${tc.host}", resolved)
            assertEquals("Kind mismatch for ${tc.host}", tc.expectedKind, resolved!!.kind)
            assertEquals("Tint mismatch for ${tc.host}", tc.expectedTints, resolved.tints)
            assertEquals("link-icons/${tc.expectedKind}.png", resolved.assetPath)
        }

        val nonMatching = listOf(
            "",
            "example.com",
            "goat.si",
            "notgithub.com",
            "github.com.example",
            "notgitlab.com",
            "notdev.azure.com",
            "visualstudio.com",
            "cursor.com",
        )
        for (host in nonMatching) {
            assertNull("Host $host must not match a source-control icon", resolveSourceControlLinkIconForHost(host))
        }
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
    fun resolvesMarkdownFileIconsMatchingRnExactly() {
        val cases = listOf(
            // Exact filenames
            "AGENTS.md" to "agents",
            "docs/CLAUDE.md" to "claude",
            "package.json" to "npm",
            "pnpm-lock.yaml" to "pnpm",
            "pnpm-workspace.yaml" to "pnpm",
            "Dockerfile" to "docker",
            "docker-compose.override.yml" to "docker",
            ".gitignore" to "git",
            ".eslintrc.cjs" to "eslint",
            "eslint.config.mts" to "eslint",
            "webpack.config.babel.js" to "webpack",
            "README.md" to "markdown",
            "Gemfile" to "ruby",
            "biome.jsonc" to "biome",
            "bun.lockb" to "bun",
            ".oxlintrc.json" to "oxc",
            "tailwind.config.ts" to "tailwind",
            "vite.config.ts" to "vite",
            "next.config.mjs" to "nextjs",
            // tsconfig.*.json rule
            "tsconfig.json" to "typescript",
            "tsconfig.app.json" to "typescript",
            "apps/web/tsconfig.node.json" to "typescript",
            // Compound & multi-segment extensions
            "config/.env.local" to "text",
            "config/.env.production" to "text",
            "docs/page.mdx.tsx" to "markdown",
            "project.code-workspace" to "vscode",
            "archive.tar.gz" to "zip",
            "types/global.d.ts" to "typescript",
            // Standard extensions + position suffixes
            "apps/mobile/src/index.ts:10" to "typescript",
            "apps/mobile/src/index.ts:10:5" to "typescript",
            "apps/mobile/src/index.ts:10-20" to "typescript",
            "src/Component.tsx" to "react",
            "scripts/build.cjs" to "javascript",
            "crates/host/src/main.rs" to "rust",
            "apps/mobile-ios/App.swift" to "swift",
            "cmd/pen/main.go" to "go",
            "train.py" to "python",
            "schema.graphql" to "graphql",
            "styles.scss" to "sass",
            "data.sqlite3" to "database",
            "metrics.csv" to "table",
            "infra/main.tf" to "terraform",
            "module.wasm" to "wasm",
            "main.zig" to "zig",
            // Video & image
            "/tmp/clip#one.mp4" to "video",
            "Recording.MOV" to "video",
            "demo.webm" to "video",
            "assets/logo.webp" to "image",
            "assets/icon.svg" to "svg",
            // Unknown falls back to default
            "RichMarkdownDocument.kt" to "default",
            "unknown.xyz" to "default",
            "Makefile" to "default",
        )

        for ((path, expectedIcon) in cases) {
            assertEquals("File icon mismatch for $path", expectedIcon, resolveMarkdownFileIcon(path))
        }
    }

    @Test
    fun everyBundledAndMappedAssetExistsInAndroidAssetsDirectory() {
        val assetsRoot = locateAndroidMainAssetsDir()
        assertTrue("Android assets directory must exist at $assetsRoot", assetsRoot.isDirectory)

        assertEquals("Expected 7 bundled source-control link icons", 7, ALL_LINK_ICON_ASSET_PATHS.size)
        for (assetPath in ALL_LINK_ICON_ASSET_PATHS) {
            val file = File(assetsRoot, assetPath)
            assertTrue("Missing link icon asset: $assetPath", file.isFile && file.length() > 0L)
        }

        assertEquals("Expected 56 bundled pierre file icons", 56, ALL_FILE_ICON_ASSET_PATHS.size)
        for (assetPath in ALL_FILE_ICON_ASSET_PATHS) {
            val file = File(assetsRoot, assetPath)
            assertTrue("Missing file icon asset: $assetPath", file.isFile && file.length() > 0L)
        }

        for (icon in allMappedMarkdownFileIconNames()) {
            val assetPath = markdownFileIconAssetPath(icon)
            assertTrue("Mapped file icon $icon missing from ALL_FILE_ICON_ASSET_PATHS", assetPath in ALL_FILE_ICON_ASSET_PATHS)
            val file = File(assetsRoot, assetPath)
            assertTrue("Mapped file icon asset missing on disk: $assetPath", file.isFile && file.length() > 0L)
        }
    }

    @Test
    fun inlineMarkdownEmitsSourceControlIconsAndFileChipsWhileKeepingPlainLinksAndThreadChipsIntact() {
        val source = buildString {
            append("See [PR #6963](https://github.com/goat-si/goat/pull/6963), ")
            append("https://gitlab.com/org/repo/-/merge_requests/5, ")
            append("[GOAT](https://goat.si), ")
            append("[AGENTS.md](AGENTS.md), ")
            append("[foo.kt](file:///repo/src/foo.kt#L12), ")
            append("`apps/mobile/src/index.ts:10`, and ")
            append("[Plan](goat-thread://v1/thr_plan).")
        }

        val annotated = inlineMarkdown(
            text = source,
            colors = colors,
            allowFileLinks = true,
            canOpenThreadLink = { true },
        )

        // All clickable links present in order
        val links = annotated.getStringAnnotations(LINK_TAG, 0, annotated.length)
        assertEquals(
            listOf(
                "https://github.com/goat-si/goat/pull/6963",
                "https://gitlab.com/org/repo/-/merge_requests/5",
                "https://goat.si",
                "AGENTS.md",
                "file:///repo/src/foo.kt#L12",
                "apps/mobile/src/index.ts:10",
                "goat-thread://v1/thr_plan",
            ),
            links.map { it.item },
        )

        // Source-control link icons emitted ONLY for GitHub and GitLab (not goat.si)
        val linkIcons = annotated.getStringAnnotations(LINK_ICON_TAG, 0, annotated.length)
        assertEquals(listOf("github", "gitlab"), linkIcons.map { it.item })

        // Each source-control icon placeholder sits inside the SAME LINK_TAG range right before the link label
        val githubLink = links[0]
        val githubIcon = linkIcons[0]
        assertEquals(githubLink.start, githubIcon.start)
        assertTrue(githubIcon.end < githubLink.end)
        assertTrue(annotated.text.substring(githubIcon.end, githubLink.end).contains("PR #6963"))

        val gitlabLink = links[1]
        val gitlabIcon = linkIcons[1]
        assertEquals(gitlabLink.start, gitlabIcon.start)
        assertTrue(gitlabIcon.end < gitlabLink.end)

        // Plain external link has NO inline icon placeholder inside its range
        val goatLink = links[2]
        assertTrue(annotated.getStringAnnotations(LINK_ICON_TAG, goatLink.start, goatLink.end).isEmpty())
        assertEquals("GOAT", annotated.text.substring(goatLink.start, goatLink.end))

        // File links emit FILE_LINK_CHIP_TAG with resolved icon names
        val fileChips = annotated.getStringAnnotations(FILE_LINK_CHIP_TAG, 0, annotated.length)
        assertEquals(3, fileChips.size)
        assertEquals(FileLinkChipSpec("agents", "AGENTS.md"), decodeFileLinkChipPayload(fileChips[0].item))
        assertEquals(FileLinkChipSpec("default", "foo.kt"), decodeFileLinkChipPayload(fileChips[1].item))
        assertEquals(FileLinkChipSpec("typescript", "index.ts · L10"), decodeFileLinkChipPayload(fileChips[2].item))

        // Inline content annotations exist for both link icons, file chips, and thread chip
        val inlineIds = annotated
            .getStringAnnotations("androidx.compose.foundation.text.inlineContent", 0, annotated.length)
            .map { it.item }
        assertTrue(inlineIds.contains("${LINK_ICON_ID_PREFIX}github"))
        assertTrue(inlineIds.contains("${LINK_ICON_ID_PREFIX}gitlab"))
        assertTrue(inlineIds.any { it.startsWith(FILE_LINK_CHIP_ID_PREFIX) })
        assertTrue(inlineIds.contains("${THREAD_CHIP_ID_PREFIX}Plan"))

        // Thread chip intact
        val threadChips = annotated.getStringAnnotations(THREAD_CHIP_TAG, 0, annotated.length)
        assertEquals(listOf("Plan"), threadChips.map { it.item })
    }

    @Test
    fun fileLinksAndInlineCodeFilePathsStayPlainWhenFileLinksDisabled() {
        val annotated = inlineMarkdown(
            text = "Open [AGENTS.md](AGENTS.md) or `apps/mobile/src/index.ts:10` and `useMemo`.",
            colors = colors,
            allowFileLinks = false,
        )

        assertTrue(annotated.getStringAnnotations(LINK_TAG, 0, annotated.length).isEmpty())
        assertTrue(annotated.getStringAnnotations(FILE_LINK_CHIP_TAG, 0, annotated.length).isEmpty())
        assertEquals("Open AGENTS.md or apps/mobile/src/index.ts:10 and useMemo.", annotated.text)
    }

    @Test
    fun rustBridgeInlineProjectionMatchesKotlinLinkIconsAndFileChips() {
        val text = "PR #1 AGENTS.md src/app.ts:4"
        val prStart = 0
        val prEnd = "PR #1".length
        val agentsStart = prEnd + 1
        val agentsEnd = agentsStart + "AGENTS.md".length
        val codeStart = agentsEnd + 1
        val codeEnd = text.length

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
                                        runs = listOf(
                                            RustRichMarkdownInlineRun(
                                                kind = RustRichMarkdownRunKind.TEXT,
                                                displayUtf16Start = prStart,
                                                displayUtf16End = prEnd,
                                                styleMask = 0,
                                                linkIndex = 0,
                                            ),
                                            RustRichMarkdownInlineRun(
                                                kind = RustRichMarkdownRunKind.TEXT,
                                                displayUtf16Start = prEnd,
                                                displayUtf16End = agentsStart,
                                                styleMask = 0,
                                            ),
                                            RustRichMarkdownInlineRun(
                                                kind = RustRichMarkdownRunKind.TEXT,
                                                displayUtf16Start = agentsStart,
                                                displayUtf16End = agentsEnd,
                                                styleMask = 0,
                                                linkIndex = 1,
                                            ),
                                            RustRichMarkdownInlineRun(
                                                kind = RustRichMarkdownRunKind.TEXT,
                                                displayUtf16Start = agentsEnd,
                                                displayUtf16End = codeStart,
                                                styleMask = 0,
                                            ),
                                            RustRichMarkdownInlineRun(
                                                kind = RustRichMarkdownRunKind.CODE,
                                                displayUtf16Start = codeStart,
                                                displayUtf16End = codeEnd,
                                                styleMask = RustRichMarkdownBridge.STYLE_CODE,
                                            ),
                                        ),
                                        links = listOf(
                                            RustMarkdownLink(
                                                href = "https://github.com/goat-si/goat/pull/1",
                                                kind = RustMarkdownLinkKind.INLINE,
                                            ),
                                            RustMarkdownLink(
                                                href = "AGENTS.md",
                                                kind = RustMarkdownLinkKind.INLINE,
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

        val annotated = inlineMarkdown(text = text, colors = colors, allowFileLinks = true)
        assertEquals(listOf("github"), annotated.getStringAnnotations(LINK_ICON_TAG, 0, annotated.length).map { it.item })
        val fileChips = annotated.getStringAnnotations(FILE_LINK_CHIP_TAG, 0, annotated.length)
            .map { decodeFileLinkChipPayload(it.item) }
        assertEquals(
            listOf(
                FileLinkChipSpec("agents", "AGENTS.md"),
                FileLinkChipSpec("typescript", "app.ts · L4"),
            ),
            fileChips,
        )
        assertEquals(
            listOf("https://github.com/goat-si/goat/pull/1", "AGENTS.md", "src/app.ts:4"),
            annotated.getStringAnnotations(LINK_TAG, 0, annotated.length).map { it.item },
        )
    }

    @Test
    fun markdownLinkWhoseLabelIsSameUrlDoesNotEmitDuplicateIconsOrNestedLinks() {
        val url = "https://github.com/goat-si/goat/pull/6963"
        val annotated = inlineMarkdown("Check [$url]($url) now.", colors, allowFileLinks = true)

        val links = annotated.getStringAnnotations(LINK_TAG, 0, annotated.length)
        assertEquals(listOf(url), links.map { it.item })

        val icons = annotated.getStringAnnotations(LINK_ICON_TAG, 0, annotated.length)
        assertEquals(listOf("github"), icons.map { it.item })
        assertEquals(links.single().start, icons.single().start)
        assertEquals(url, annotated.text.substring(icons.single().end, links.single().end))
    }

    @Test
    fun nonPathInlineCodeStaysPlainCodeWhenFileLinksEnabled() {
        val source = "Run `vp test run`, call `useMemo`, open `https://example.com/a.ts`, " +
            "ignore `/usr/bin/python3 -m venv .venv`, `localhost:3000/api`, and `/tmp/claude/...`."
        val annotated = inlineMarkdown(source, colors, allowFileLinks = true)

        assertTrue(annotated.getStringAnnotations(LINK_TAG, 0, annotated.length).isEmpty())
        assertTrue(annotated.getStringAnnotations(FILE_LINK_CHIP_TAG, 0, annotated.length).isEmpty())
    }

    @Test
    fun allSevenForgesEmitInlineLinkIconsAcrossMarkdownAndAutolinks() {
        val source = listOf(
            "[GH](https://github.com/a/b/pull/1)",
            "[GL](https://gitlab.com/a/b/-/merge_requests/2)",
            "[BB](https://bitbucket.org/a/b/pull-requests/3)",
            "[GC](https://git.cafe/a/b/pull/4)",
            "[FJ](https://codeberg.org/a/b/pulls/5)",
            "<https://dev.azure.com/org/proj/_git/repo/pullrequest/6>",
            "https://origin.cursor.com/a/b",
        ).joinToString(" ")

        val annotated = inlineMarkdown(source, colors)
        assertEquals(
            listOf("github", "gitlab", "bitbucket", "gitcafe", "forgejo", "azure-devops", "cursor-origin"),
            annotated.getStringAnnotations(LINK_ICON_TAG, 0, annotated.length).map { it.item },
        )
        assertEquals(7, annotated.getStringAnnotations(LINK_TAG, 0, annotated.length).size)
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

    private fun locateAndroidMainAssetsDir(): File {
        val candidates = listOf(
            File("src/main/assets"),
            File("app/src/main/assets"),
            File("apps/mobile-android/app/src/main/assets"),
        )
        return candidates.firstOrNull { it.isDirectory }
            ?: error("Could not locate app/src/main/assets from ${File(".").absolutePath}")
    }
}
