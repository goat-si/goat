package si.goat.mobile

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.features.threads.ComposerModelOption
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.designsystem.components.GoatChannelKind
import si.goat.mobile.designsystem.components.GoatGlyphRenderingMode
import si.goat.mobile.designsystem.components.GoatProviderKind
import si.goat.mobile.designsystem.components.GoatProviderVectorCatalog
import si.goat.mobile.designsystem.components.GoatSvgPathCommand
import si.goat.mobile.designsystem.components.GoatSvgPathParser
import si.goat.mobile.features.threads.detail.ModelPickerProviderTab
import si.goat.mobile.features.threads.detail.ModelPickerStage
import si.goat.mobile.features.threads.detail.ModelPickerState
import java.io.File
import kotlin.math.abs

/**
 * Wave 7I-Android: Official Provider & Channel pure Jetpack Compose SVG vector glyphs +
 * Option A Picker Stage 2 Provider Dock & Favorites Parity (1:1 mirror of iOS Wave 7I PR #6484).
 */
class Wave7IProviderGlyphTest {

    private val sonnet = ComposerModelOption(
        id = "claude-sonnet-4",
        label = "Claude Sonnet 4",
        provider = "Anthropic",
        efforts = listOf("Standard", "High", "Max"),
        modes = listOf("Code", "Plan", "Ask"),
    )
    private val opus = ComposerModelOption(
        id = "claude-opus-4-6",
        label = "Claude Opus 4.6",
        provider = "Anthropic",
        efforts = listOf("Standard", "High", "Max"),
        modes = listOf("Code", "Plan"),
    )
    private val astra = ComposerModelOption(
        id = "gpt-6.3-astra",
        label = "GPT-6.3 Astra",
        provider = "OpenAI",
        efforts = listOf("Medium", "High", "Extra High", "Persistent"),
        modes = listOf("Standard", "Fast", "Ultrafast", "Persistent"),
    )
    private val neon = ComposerModelOption(
        id = "gemini-4-neon",
        label = "Gemini 4 Neon",
        provider = "Google",
        efforts = listOf("Low", "Medium"),
        modes = listOf("Code", "Research"),
    )
    private val grok = ComposerModelOption(
        id = "grok-4",
        label = "Grok 4",
        provider = "xAI",
        efforts = listOf("Standard", "High"),
        modes = listOf("Code"),
    )
    private val catalog = listOf(sonnet, opus, astra, neon, grok)
    private val initialSelection = ComposerSelection(
        modelId = sonnet.id,
        modelLabel = sonnet.label,
        effort = "High",
        mode = "Code",
    )

    // --- 15 Provider Aliases & Vector Catalog ---

    @Test
    fun retiredProvidersKeepReadableNamesAndGenericGlyphs() {
        for (raw in listOf("cursor", "cursorCloud", "gemini-cli", "geminiCli", "acpRegistry_gemini")) {
            assertEquals(raw, GoatProviderKind.GENERIC, GoatProviderKind.resolve(raw))
        }
        assertEquals(GoatProviderKind.GENERIC, GoatProviderKind.resolveInstance("acpRegistry", "acpRegistry_gemini", "Gemini CLI"))
        assertEquals(GoatProviderKind.GENERIC, GoatProviderKind.resolveInstance(null, "cursor", "Claude"))
        assertEquals("Cursor", si.goat.mobile.features.threads.providerDriverLabel("cursor"))
        assertEquals("Gemini CLI", si.goat.mobile.features.threads.providerDriverLabel("gemini-cli"))
        assertEquals("Gemini CLI", si.goat.mobile.features.threads.providerInstanceDisplayName("acpRegistry", "acpRegistry_gemini", null))
    }

    @Test
    fun everyCoreProviderIdAndAliasResolvesToCanonicalKind() {
        val cases = listOf(
            "codex" to GoatProviderKind.CODEX,
            "codex-cli" to GoatProviderKind.CODEX,
            "openai" to GoatProviderKind.CODEX,
            "OpenAI" to GoatProviderKind.CODEX,
            "OpenAI Codex" to GoatProviderKind.CODEX,
            "chatgpt" to GoatProviderKind.CODEX,
            "gpt" to GoatProviderKind.CODEX,
            "claude" to GoatProviderKind.CLAUDE,
            "claudeAgent" to GoatProviderKind.CLAUDE,
            "claudeCloud" to GoatProviderKind.CLAUDE,
            "claude-code" to GoatProviderKind.CLAUDE,
            "anthropic" to GoatProviderKind.CLAUDE,
            "Anthropic" to GoatProviderKind.CLAUDE,
            "grok" to GoatProviderKind.GROK,
            "xai" to GoatProviderKind.GROK,
            "xAI" to GoatProviderKind.GROK,
            "x.ai" to GoatProviderKind.GROK,
            "grok-build" to GoatProviderKind.GROK,
            "antigravity" to GoatProviderKind.ANTIGRAVITY,
            "Antigravity" to GoatProviderKind.ANTIGRAVITY,
            "agy" to GoatProviderKind.ANTIGRAVITY,
            "gemini" to GoatProviderKind.GEMINI,
            "Gemini" to GoatProviderKind.GEMINI,
            "Google" to GoatProviderKind.GEMINI,
            "google-ai" to GoatProviderKind.GEMINI,
            "opencode" to GoatProviderKind.OPENCODE,
            "OpenCode" to GoatProviderKind.OPENCODE,
            "open-code" to GoatProviderKind.OPENCODE,
            "opencode-v2" to GoatProviderKind.OPENCODE,
            "pi" to GoatProviderKind.PI,
            "Pi" to GoatProviderKind.PI,
            "pi-acp" to GoatProviderKind.PI,
            "oh-my-pi" to GoatProviderKind.PI,
            "muse" to GoatProviderKind.MUSE,
            "Muse Code" to GoatProviderKind.MUSE,
            "meta" to GoatProviderKind.MUSE,
            "fx" to GoatProviderKind.FX,
            "acp" to GoatProviderKind.ACP,
            "acpRegistry" to GoatProviderKind.ACP,
            "ACP Registry" to GoatProviderKind.ACP,
            "omo" to GoatProviderKind.OMO,
            "OmO" to GoatProviderKind.OMO,
            "mhc" to GoatProviderKind.MHC,
            "devin" to GoatProviderKind.DEVIN,
            "devinCloud" to GoatProviderKind.DEVIN,
            "Devin Cloud" to GoatProviderKind.DEVIN,
            "aside" to GoatProviderKind.ASIDE,
            "Aside" to GoatProviderKind.ASIDE,
        )

        assertEquals("all 15 canonical provider kinds must exist", 15, GoatProviderKind.entries.size)
        cases.forEach { (raw, expected) ->
            val resolved = GoatProviderKind.resolve(raw)
            assertEquals("Expected '$raw' to resolve to $expected", expected, resolved)
            assertNotEquals("Known provider '$raw' must not fall back to GENERIC", GoatProviderKind.GENERIC, resolved)
        }

        // Model ID fallback when provider label is blank.
        assertEquals(GoatProviderKind.CODEX, GoatProviderKind.resolve("", "gpt-6.3-astra"))
        assertEquals(GoatProviderKind.CLAUDE, GoatProviderKind.resolve("", "claude-sonnet-4"))
        assertEquals(GoatProviderKind.GEMINI, GoatProviderKind.resolve("", "gemini-4-neon"))
        assertEquals(GoatProviderKind.GROK, GoatProviderKind.resolve("", "grok-4"))
    }

    @Test
    fun remoteNumberedProviderAccountsResolveWithoutCatalogEntry() {
        val cases = listOf(
            "antigravity-2" to GoatProviderKind.ANTIGRAVITY,
            "antigravity-3" to GoatProviderKind.ANTIGRAVITY,
            "antigravity_3" to GoatProviderKind.ANTIGRAVITY,
            "antigravity3" to GoatProviderKind.ANTIGRAVITY,
            "codex-2" to GoatProviderKind.CODEX,
            "codex2" to GoatProviderKind.CODEX,
            "claude-2" to GoatProviderKind.CLAUDE,
            "claudeAgent-2" to GoatProviderKind.CLAUDE,
            "claudeCloud-2" to GoatProviderKind.CLAUDE,
            "devinCloud-2" to GoatProviderKind.DEVIN,
            "acpRegistry-2" to GoatProviderKind.ACP,
            "grok-2" to GoatProviderKind.GROK,
            "opencode-2" to GoatProviderKind.OPENCODE,
            "aside-2" to GoatProviderKind.ASIDE,
            "pi-2" to GoatProviderKind.PI,
            "muse-2" to GoatProviderKind.MUSE,
            "fx-2" to GoatProviderKind.FX,
            "omo-2" to GoatProviderKind.OMO,
            "mhc-2" to GoatProviderKind.MHC,
        )
        cases.forEach { (raw, expected) ->
            assertEquals("Expected '$raw' to resolve to $expected", expected, GoatProviderKind.resolve(raw))
        }
        for (retired in listOf("cursor-2", "cursor2", "gemini-cli-2", "geminiCli2")) {
            assertEquals("Retired '$retired' must remain GENERIC", GoatProviderKind.GENERIC, GoatProviderKind.resolve(retired))
        }
        assertEquals(GoatProviderKind.GENERIC, GoatProviderKind.resolve("cursor-2", "claude-opus-4"))
        assertEquals(GoatProviderKind.GENERIC, GoatProviderKind.resolve("gemini-cli-2", "gemini-2.5-pro"))
        assertEquals(GoatProviderKind.GENERIC, GoatProviderKind.resolveInstance(null, "cursor-2", "Claude", "gpt-5"))
        assertEquals(
            GoatProviderKind.GENERIC,
            GoatProviderKind.resolveInstance("acpRegistry", "acpRegistry_gemini-2", "Gemini CLI 2"),
        )
    }

    @Test
    fun asideProviderKindResolvesAndExposesOfficial138x138VectorAsset() {
        assertEquals(GoatProviderKind.ASIDE, GoatProviderKind.resolve("aside"))
        assertEquals("Aside", GoatProviderKind.ASIDE.displayName)
        val asset = GoatProviderVectorCatalog.asset(GoatProviderKind.ASIDE)
        assertEquals(0f, asset.viewBox.minX, 0f)
        assertEquals(0f, asset.viewBox.minY, 0f)
        assertEquals(138f, asset.viewBox.width, 0f)
        assertEquals(138f, asset.viewBox.height, 0f)
        assertTrue("Aside vector asset must define at least one layer", asset.layers.isNotEmpty())
        assertTrue("Aside vector asset must parse cleanly: ${asset.parseIssues}", asset.parseIssues.isEmpty())
    }

    @Test
    fun unknownOrEmptyProviderIdsFallBackGracefullyToGenericCpuVector() {
        listOf(null, "", "   ", "unknown-vendor-xyz", "custom/local-model").forEach { raw ->
            val resolved = GoatProviderKind.resolve(raw)
            assertEquals("Expected '${raw ?: "<nil>"}' to resolve to GENERIC", GoatProviderKind.GENERIC, resolved)
            val bounds = resolved.vectorAsset.transformedBounds(size = 16f)
            assertNotNull("GENERIC fallback must produce non-empty bounds", bounds)
            assertTrue(bounds!!.width > 4f)
            assertTrue(bounds.height > 4f)
            assertTrue(bounds.minX >= -0.5f && bounds.maxX <= 16.5f)
            assertTrue(bounds.minY >= -0.5f && bounds.maxY <= 16.5f)
        }
    }

    @Test
    fun everyProviderGlyphProducesNonEmptyBoundedVectorPathsAndImageVectorsAcrossSizes() {
        val sizes = listOf(14f, 16f, 18f, 20f, 24f)
        GoatProviderKind.entries.forEach { provider ->
            val asset = provider.vectorAsset
            assertTrue("Provider $provider must define at least one layer", asset.layers.isNotEmpty())
            assertTrue("Provider $provider viewBox width must be positive", asset.viewBox.width > 0f)
            assertTrue("Provider $provider viewBox height must be positive", asset.viewBox.height > 0f)
            assertTrue(
                "Provider $provider had SVG parse issues: ${asset.parseIssues}",
                asset.parseIssues.isEmpty(),
            )
            assertTrue("Provider $provider displayName must be non-blank", provider.displayName.isNotBlank())

            sizes.forEach { size ->
                val bounds = asset.transformedBounds(size)
                assertNotNull("Provider $provider must have non-empty bounds at $size", bounds)
                val b = bounds!!
                assertTrue("Provider $provider finite bounds", b.isFinite)
                assertTrue("Provider $provider width > 25% at $size (got ${b.width})", b.width > size * 0.25f)
                assertTrue("Provider $provider height > 25% at $size (got ${b.height})", b.height > size * 0.25f)
                // Small margin for cubic handles extending slightly beyond nominal viewBox (e.g. Antigravity).
                assertTrue("Provider $provider minX within bounds at $size (${b.minX})", b.minX >= -size * 0.15f)
                assertTrue("Provider $provider minY within bounds at $size (${b.minY})", b.minY >= -size * 0.15f)
                assertTrue("Provider $provider maxX within bounds at $size (${b.maxX})", b.maxX <= size * 1.15f)
                assertTrue("Provider $provider maxY within bounds at $size (${b.maxY})", b.maxY <= size * 1.15f)
            }

            listOf(GoatGlyphRenderingMode.MONOCHROME, GoatGlyphRenderingMode.BRAND).forEach { mode ->
                listOf(false, true).forEach { isDark ->
                    val vector = provider.toImageVector(renderingMode = mode, isDark = isDark)
                    assertTrue(
                        "Provider $provider ImageVector ($mode, dark=$isDark) must have vector nodes",
                        vector.root.size > 0,
                    )
                }
            }
        }
    }

    @Test
    fun nonSquareProviderViewBoxesPreserveAspectRatioAndCentering() {
        val size = 24f
        // OpenCode: 32x40 portrait (aspect 0.8) -> width < height, centered horizontally
        val opencodeBounds = GoatProviderKind.OPENCODE.vectorAsset.transformedBounds(size)!!
        assertEquals(0.8f, opencodeBounds.width / opencodeBounds.height, 0.05f)
        assertEquals(size / 2f, (opencodeBounds.minX + opencodeBounds.maxX) / 2f, 0.5f)

        // Muse: 287.56x191 landscape (aspect ~1.505) -> width > height, centered vertically
        val museBounds = GoatProviderKind.MUSE.vectorAsset.transformedBounds(size)!!
        assertTrue("Muse must remain landscape", museBounds.width > museBounds.height)
        assertEquals(size / 2f, (museBounds.minY + museBounds.maxY) / 2f, 0.5f)

        // ACP: 576x220 wide landscape -> width > 2x height, centered vertically
        val acpBounds = GoatProviderKind.ACP.vectorAsset.transformedBounds(size)!!
        assertTrue("ACP must remain wide landscape", acpBounds.width > acpBounds.height * 2f)
        assertEquals(size / 2f, (acpBounds.minY + acpBounds.maxY) / 2f, 0.5f)
    }

    // --- 3 Channel Aliases & Vector Catalog ---

    @Test
    fun allThreeChannelAliasesResolveAndProduceBoundedVectorPathsAndImageVectors() {
        assertEquals(3, GoatChannelKind.entries.size)
        assertEquals(GoatChannelKind.SLACK, GoatChannelKind.resolve("slack"))
        assertEquals(GoatChannelKind.SLACK, GoatChannelKind.resolve(" Slack "))
        assertEquals(GoatChannelKind.DISCORD, GoatChannelKind.resolve("discord"))
        assertEquals(GoatChannelKind.DISCORD, GoatChannelKind.resolve("Discord"))
        assertEquals(GoatChannelKind.TELEGRAM, GoatChannelKind.resolve("telegram"))
        assertEquals(GoatChannelKind.TELEGRAM, GoatChannelKind.resolve("TELEGRAM"))
        assertNull(GoatChannelKind.resolve(null))
        assertNull(GoatChannelKind.resolve(""))
        assertNull(GoatChannelKind.resolve("irc"))

        val sizes = listOf(14f, 16f, 18f, 20f, 24f)
        GoatChannelKind.entries.forEach { channel ->
            val asset = channel.vectorAsset
            assertTrue("Channel $channel must define layers", asset.layers.isNotEmpty())
            assertTrue("Channel $channel parse issues: ${asset.parseIssues}", asset.parseIssues.isEmpty())
            sizes.forEach { size ->
                val bounds = asset.transformedBounds(size)
                assertNotNull("Channel $channel bounds at $size", bounds)
                assertTrue(bounds!!.width > size * 0.5f)
                assertTrue(bounds.height > size * 0.5f)
                assertTrue(bounds.minX >= -0.5f && bounds.maxX <= size + 0.5f)
                assertTrue(bounds.minY >= -0.5f && bounds.maxY <= size + 0.5f)
            }
            listOf(GoatGlyphRenderingMode.MONOCHROME, GoatGlyphRenderingMode.BRAND).forEach { mode ->
                val vector = channel.toImageVector(renderingMode = mode, isDark = false)
                assertTrue("Channel $channel ImageVector ($mode) must have nodes", vector.root.size > 0)
            }
        }

        // Telegram monochrome cutout combines circle + paper plane for crisp even-odd rendering.
        val telegramCutout = GoatChannelKind.TELEGRAM.vectorAsset.monochromeCutout
        assertNotNull("Telegram must provide a monochrome even-odd cutout", telegramCutout)
        assertTrue(telegramCutout!!.issues.isEmpty())
        assertTrue(telegramCutout.commands.count { it is GoatSvgPathCommand.Move } >= 2)
    }

    // --- SVG Path Parser Edge Cases ---

    @Test
    fun svgPathParserHandlesAllCommandsConcatenatedArcFlagsAndMalformedInput() {
        val concatenatedArc = GoatSvgPathParser.parse("M2.033 9.867l2.554 1.483a.589.589 0 00.592 0z")
        assertTrue("Concatenated arc flags must parse cleanly: ${concatenatedArc.issues}", concatenatedArc.issues.isEmpty())
        assertTrue(concatenatedArc.commands.any { it is GoatSvgPathCommand.Cubic })

        // Small-radius quarter arc converts to cubic Bezier rather than collapsing to a line.
        val tinyArc = GoatSvgPathParser.parse("M0 0 A0.001 0.001 0 0 1 0.001 0.001")
        assertTrue(tinyArc.issues.isEmpty())
        assertTrue(
            "Valid 0.001-radius quarter arc must emit a cubic curve",
            tinyArc.commands.any { it is GoatSvgPathCommand.Cubic },
        )

        // Smooth cubic, quad, smooth quad, H/V relative & absolute.
        val fullGrammar = GoatSvgPathParser.parse("M0 0 H10 h5 V10 v5 Q20 15 20 20 T25 25 C25 20 20 20 15 20 S5 15 0 10 Z")
        assertTrue(fullGrammar.issues.isEmpty())
        assertTrue(fullGrammar.commands.any { it is GoatSvgPathCommand.Quad })
        assertTrue(fullGrammar.commands.any { it is GoatSvgPathCommand.Cubic })
        assertTrue(fullGrammar.commands.any { it is GoatSvgPathCommand.Close })

        // Malformed or float-overflow inputs record issues without throwing.
        listOf("10 20", "M10", "L5", "C1 2 3", "A10 10 0 0 1", "M1e100 0").forEach { bad ->
            val parsed = GoatSvgPathParser.parse(bad)
            assertTrue("Malformed SVG '$bad' must record parse issue", parsed.issues.isNotEmpty())
        }
    }

    // --- Option A Picker Stage 2 Provider Dock & Favorites Parity ---

    @Test
    fun stageTwoProviderDockOrdersFavoritesFirstThenCatalogProvidersAndFollowsActiveModel() {
        val state = ModelPickerState.open(initialSelection).openModelList()
        assertEquals(ModelPickerStage.MODELS, state.stage)
        assertEquals(
            listOf(
                ModelPickerProviderTab.Favorites,
                ModelPickerProviderTab.Provider("Anthropic"),
                ModelPickerProviderTab.Provider("OpenAI"),
                ModelPickerProviderTab.Provider("Google"),
                ModelPickerProviderTab.Provider("xAI"),
            ),
            ModelPickerState.dockTabs(catalog),
        )
        assertEquals(
            "Opening Stage 2 follows the current model's provider",
            ModelPickerProviderTab.Provider("Anthropic"),
            state.activeTab(catalog),
        )
        assertEquals(listOf(sonnet.id, opus.id), state.visibleModels(catalog).map { it.id })
        assertEquals("Search Anthropic models", state.searchPlaceholder(catalog))

        val onOpenAi = state.updateQuery("sonnet").selectTab(ModelPickerProviderTab.Provider("OpenAI"))
        assertEquals("Switching dock tabs clears search query", "", onOpenAi.query)
        assertEquals(ModelPickerProviderTab.Provider("OpenAI"), onOpenAi.activeTab(catalog))
        assertEquals(listOf(astra.id), onOpenAi.visibleModels(catalog).map { it.id })
        assertEquals("Search OpenAI models", onOpenAi.searchPlaceholder(catalog))
    }

    @Test
    fun favoritesToggleFiltersFavoritesTabSearchesAllModelsAndDoesNotDirtyCommittedSelection() {
        val opened = ModelPickerState.open(initialSelection).openModelList()
        val favTab = opened.selectTab(ModelPickerProviderTab.Favorites)
        assertTrue("Favorites tab starts empty", favTab.visibleModels(catalog).isEmpty())
        assertEquals("No favorite models", favTab.emptyStateText(catalog))
        assertEquals("Search all models", favTab.searchPlaceholder(catalog))

        // Searching from Favorites tab searches across every model in the catalog (iOS Wave 7A/7I parity).
        val searchingFromFav = favTab.updateQuery("neon")
        assertEquals(listOf(neon.id), searchingFromFav.visibleModels(catalog).map { it.id })

        // Star Astra and Neon, then clear search.
        val starred = favTab.toggleFavorite(astra.id).toggleFavorite(neon.id)
        assertTrue(starred.isFavorite(astra.id))
        assertTrue(starred.isFavorite(neon.id))
        assertFalse(starred.isFavorite(sonnet.id))
        assertEquals(listOf(astra.id, neon.id), starred.visibleModels(catalog).map { it.id })
        assertNull("Toggling favorites alone must not dirty committedSelection", starred.committedSelection())

        // Folding back to Stage 1 and reopening Stage 2 preserves favorites while resetting tab to current model's provider.
        val folded = starred.back()!!
        assertEquals(ModelPickerStage.EFFORT, folded.stage)
        assertTrue(folded.isFavorite(astra.id))
        val reopened = folded.openModelList()
        assertEquals(ModelPickerProviderTab.Provider("Anthropic"), reopened.activeTab(catalog))
        assertEquals(listOf(astra.id, neon.id), reopened.selectTab(ModelPickerProviderTab.Favorites).visibleModels(catalog).map { it.id })

        // Unstarring removes the model cleanly.
        val unstarred = starred.toggleFavorite(astra.id)
        assertFalse(unstarred.isFavorite(astra.id))
        assertEquals(listOf(neon.id), unstarred.visibleModels(catalog).map { it.id })
    }

    @Test
    fun staleChosenProviderTabFallsBackCleanlyWhenCatalogChanges() {
        val state = ModelPickerState.open(initialSelection)
            .openModelList()
            .selectTab(ModelPickerProviderTab.Provider("xAI"))
        val reducedCatalog = listOf(sonnet, astra)
        assertEquals(
            "Removed provider falls back to the current model's provider",
            ModelPickerProviderTab.Provider("Anthropic"),
            state.activeTab(reducedCatalog),
        )
    }

    // --- Wiring & Zero External SVG Dependency Checks ---

    @Test
    fun glyphFileHasZeroExternalSvgDepsAndComposerAndSheetsWireGoatProviderGlyph() {
        val glyphSource = readMainSource("designsystem/components/GoatProviderGlyph.kt")
        assertFalse("Zero Coil SVG dependency", glyphSource.contains("coil", ignoreCase = true))
        assertFalse("Zero AndroidSVG dependency", glyphSource.contains("androidsvg", ignoreCase = true))
        assertFalse("Zero Lottie dependency", glyphSource.contains("lottie", ignoreCase = true))

        val componentsSource = readMainSource("features/threads/detail/ThreadComposerComponents.kt")
        assertTrue("Composer components must wire GoatProviderGlyph", componentsSource.contains("GoatProviderGlyph("))
        assertFalse("Legacy Hexagon fallback must be replaced by GoatProviderGlyph", componentsSource.contains("Icons.Outlined.Hexagon"))

        val sheetsSource = readMainSource("features/threads/detail/ThreadComposerSheets.kt")
        assertTrue("Stage 1/2 sheets must wire the account glyph", sheetsSource.contains("ProviderAccountGlyph("))
        assertTrue("Stage 2 must render provider dock tabs", sheetsSource.contains("ModelPickerProviderTab"))
        assertTrue("Stage 2 must wire favorites toggle", sheetsSource.contains("toggleFavorite"))
    }

    private fun readMainSource(relativeToPackage: String): String {
        val rel = "src/main/java/si/goat/mobile/$relativeToPackage"
        val file = listOf(File(rel), File("app/$rel"), File("apps/mobile-android/app/$rel"))
            .firstOrNull { it.isFile } ?: error("Missing $rel")
        return file.readText()
    }
}
