package si.goat.mobile.features.usage

import java.io.File
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.core.auth.AppPreferences
import si.goat.mobile.core.auth.AppThemeMode
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.core.rpc.UnboundGoatCoreClient
import si.goat.mobile.designsystem.theme.GoatThemePaletteId
import si.goat.mobile.designsystem.theme.GoatThemePalettes

/**
 * Pass-2 U1-40 verification: 6 curated Recessed Precision palettes + Material You gating
 * (Android 12 / SDK 31+) across preferences, core clients, palette tokens, and MainActivity.
 */
class ThemePaletteU140Test {

    private val curatedIds = listOf("stock", "goat-chat", "grove", "ocean", "ember", "iris")

    @Test
    fun normalizeThemeIdMapsCuratedAliasesAndMaterialYouAccurately() {
        val stockInputs = listOf(
            null,
            "",
            "   ",
            "stock",
            "STOCK",
            "  stock  ",
            "default",
            "goat-code",
            "goat-code-light",
            "goat-code-dark",
            "unknown-theme",
            "solarized",
        )
        stockInputs.forEach { raw ->
            assertEquals(
                "Expected Stock fallback for '$raw'",
                AppPreferences.DEFAULT_THEME_ID,
                AppPreferences.normalizeThemeId(raw),
            )
        }

        listOf("goat-chat", "GOAT-CHAT", "  goat-chat  ", "goat-chat-light", "goat-chat-dark").forEach { raw ->
            assertEquals("goat-chat", AppPreferences.normalizeThemeId(raw))
        }
        assertEquals("grove", AppPreferences.normalizeThemeId("grove"))
        assertEquals("grove", AppPreferences.normalizeThemeId("  GROVE "))
        assertEquals("ocean", AppPreferences.normalizeThemeId("ocean"))
        assertEquals("ocean", AppPreferences.normalizeThemeId("Ocean"))
        assertEquals("ember", AppPreferences.normalizeThemeId("ember"))
        assertEquals("iris", AppPreferences.normalizeThemeId("iris"))
        assertEquals(AppPreferences.MATERIAL_YOU_THEME_ID, AppPreferences.normalizeThemeId("material-you"))
        assertEquals(AppPreferences.MATERIAL_YOU_THEME_ID, AppPreferences.normalizeThemeId("  MATERIAL-YOU  "))
    }

    @Test
    fun isMaterialYouActiveRequiresMaterialYouOrLegacyFlagAndSdk31Plus() {
        val defaults = AppPreferences()
        assertFalse(defaults.isMaterialYouActive(sdkInt = 30))
        assertFalse(defaults.isMaterialYouActive(sdkInt = 31))
        assertFalse(defaults.isMaterialYouActive(sdkInt = 35))

        val materialYouById = AppPreferences(
            themeId = AppPreferences.MATERIAL_YOU_THEME_ID,
            dynamicColorEnabled = false,
        )
        assertFalse(materialYouById.isMaterialYouActive(sdkInt = 29))
        assertFalse(materialYouById.isMaterialYouActive(sdkInt = 30))
        assertTrue(materialYouById.isMaterialYouActive(sdkInt = 31))
        assertTrue(materialYouById.isMaterialYouActive(sdkInt = 35))

        val materialYouSynced = AppPreferences(
            themeId = AppPreferences.MATERIAL_YOU_THEME_ID,
            dynamicColorEnabled = true,
        )
        assertFalse(materialYouSynced.isMaterialYouActive(sdkInt = 30))
        assertTrue(materialYouSynced.isMaterialYouActive(sdkInt = 31))
        assertTrue(materialYouSynced.isMaterialYouActive(sdkInt = 35))

        val legacyDynamicFlag = AppPreferences(
            themeId = AppPreferences.DEFAULT_THEME_ID,
            dynamicColorEnabled = true,
        )
        assertFalse(legacyDynamicFlag.isMaterialYouActive(sdkInt = 30))
        assertTrue(legacyDynamicFlag.isMaterialYouActive(sdkInt = 31))
        assertTrue(legacyDynamicFlag.isMaterialYouActive(sdkInt = 35))

        curatedIds.forEach { paletteId ->
            val prefs = AppPreferences(themeId = paletteId, dynamicColorEnabled = false)
            assertFalse("$paletteId must not activate Material You on SDK 30", prefs.isMaterialYouActive(30))
            assertFalse("$paletteId must not activate Material You on SDK 31", prefs.isMaterialYouActive(31))
            assertFalse("$paletteId must not activate Material You on SDK 35", prefs.isMaterialYouActive(35))
        }
    }

    @Test
    fun previewClientAppliesAllPalettesAndMaterialYouWithDynamicColorSync() = runTest {
        assertThemePreferencesContract(PreviewGoatCoreClient())
    }

    @Test
    fun unboundClientAppliesAllPalettesAndMaterialYouWithDynamicColorSync() = runTest {
        assertThemePreferencesContract(UnboundGoatCoreClient())
    }

    @Test
    fun curatedPalettesProduceDistinctCanvasSurfaceAccentTokensAndStockDefault() {
        assertEquals(curatedIds, GoatThemePalettes.all.map { it.id.id })
        assertEquals(GoatThemePaletteId.STOCK.id, AppPreferences().themeId)

        val resolved = curatedIds.map { id ->
            val palette = GoatThemePalettes.resolve(id)
            assertEquals(id, palette.id.id)
            palette
        }

        listOf(false, true).forEach { darkTheme ->
            val tokens = resolved.map { it.tokens(darkTheme) }
            val mode = if (darkTheme) "Dark" else "Light"
            assertEquals("$mode canvas (screen) must be distinct", 6, tokens.map { it.screen }.toSet().size)
            assertEquals("$mode card surface must be distinct", 6, tokens.map { it.card }.toSet().size)
            assertEquals("$mode groupedCard surface must be distinct", 6, tokens.map { it.groupedCard }.toSet().size)
            assertEquals("$mode secondarySurface must be distinct", 6, tokens.map { it.secondarySurface }.toSet().size)
            assertEquals("$mode accent (focus) must be distinct", 6, tokens.map { it.focus }.toSet().size)
            assertEquals("$mode accent (link) must be distinct", 6, tokens.map { it.link }.toSet().size)
            tokens.forEach { token ->
                assertEquals("$mode focus and link must share palette accent", token.focus, token.link)
            }
        }

        resolved.forEach { palette ->
            assertNotEquals(
                "${palette.id.id} light and dark canvases must differ",
                palette.light.screen,
                palette.dark.screen,
            )
        }

        listOf(null, "", "default", "goat-code", "unknown", AppPreferences.MATERIAL_YOU_THEME_ID).forEach { fallback ->
            assertEquals(GoatThemePalettes.Stock, GoatThemePalettes.resolve(fallback))
        }
    }

    @Test
    fun separateLightAndDarkThemeIdsResolvePerAppearanceAndMaterialYouIndependently() {
        val mixed = AppPreferences(
            lightThemeId = "grove",
            darkThemeId = AppPreferences.MATERIAL_YOU_THEME_ID,
            dynamicColorEnabled = false,
        )
        assertEquals("grove", mixed.activeThemeId(darkTheme = false))
        assertEquals(AppPreferences.MATERIAL_YOU_THEME_ID, mixed.activeThemeId(darkTheme = true))
        assertFalse(mixed.isMaterialYouActive(darkTheme = false, sdkInt = 34))
        assertTrue(mixed.isMaterialYouActive(darkTheme = true, sdkInt = 34))
        assertFalse(mixed.isMaterialYouActive(darkTheme = true, sdkInt = 30))

        val bothCurated = AppPreferences(
            lightThemeId = "ocean",
            darkThemeId = "ember",
            dynamicColorEnabled = false,
        )
        assertEquals("ocean", bothCurated.activeThemeId(darkTheme = false))
        assertEquals("ember", bothCurated.activeThemeId(darkTheme = true))
        assertFalse(bothCurated.isMaterialYouActive(darkTheme = false, sdkInt = 34))
        assertFalse(bothCurated.isMaterialYouActive(darkTheme = true, sdkInt = 34))

        val legacyDynamicOnly = AppPreferences(
            themeId = AppPreferences.DEFAULT_THEME_ID,
            dynamicColorEnabled = true,
        )
        assertTrue(legacyDynamicOnly.isMaterialYouActive(darkTheme = false, sdkInt = 34))
        assertTrue(legacyDynamicOnly.isMaterialYouActive(darkTheme = true, sdkInt = 34))
        assertFalse(legacyDynamicOnly.isMaterialYouActive(darkTheme = false, sdkInt = 30))

        val legacyOverriddenLight = legacyDynamicOnly.withThemeIdForAppearance(darkTheme = false, rawThemeId = "grove")
        assertEquals("grove", legacyOverriddenLight.lightThemeId)
        assertEquals(AppPreferences.MATERIAL_YOU_THEME_ID, legacyOverriddenLight.darkThemeId)
        assertFalse(legacyOverriddenLight.isMaterialYouActive(darkTheme = false, sdkInt = 34))
        assertTrue(legacyOverriddenLight.isMaterialYouActive(darkTheme = true, sdkInt = 34))
    }

    @Test
    fun mainActivityRoutesCuratedPalettesAndMaterialYouWithoutModifyingUiTheme() {
        val mainActivity = readAndroidMainSource("app/app/MainActivity.kt")
        assertTrue(
            "MainActivity must gate Material You per appearance via isMaterialYouActive(darkTheme, Build.VERSION.SDK_INT)",
            mainActivity.contains("preferences.isMaterialYouActive(darkTheme, Build.VERSION.SDK_INT)"),
        )
        assertTrue(
            "MainActivity must resolve palette per appearance via preferences.activeThemeId(darkTheme)",
            mainActivity.contains("GoatThemePalettes.resolve(preferences.activeThemeId(darkTheme)).id"),
        )
        assertTrue(
            "MainActivity must preserve GoatNativeTheme(dynamicColor = false) for Stock default",
            mainActivity.contains("resolvedPaletteId == GoatThemePaletteId.STOCK"),
        )
        assertTrue(mainActivity.contains("dynamicColor = true"))
        assertTrue(mainActivity.contains("dynamicColor = false"))
        assertEquals(
            "GoatPaletteTheme must handle the 5 non-stock curated palettes",
            1,
            Regex("""GoatPaletteTheme\(""").findAll(mainActivity).count(),
        )

        // Lane A4 ownership guard: ui/theme/ stays decoupled from AppPreferences and Material You id routing.
        val themeSources = listOf(
            "designsystem/theme/GoatTheme.kt",
            "designsystem/theme/GoatThemePalettes.kt",
            "designsystem/theme/GoatTokens.kt",
        ).associateWith(::readAndroidMainSource)
        themeSources.forEach { (path, content) ->
            assertFalse("$path must not reference AppPreferences", content.contains("AppPreferences"))
            assertFalse("$path must not reference isMaterialYouActive", content.contains("isMaterialYouActive"))
            assertFalse("$path must not reference material-you", content.contains(AppPreferences.MATERIAL_YOU_THEME_ID))
        }
        val goatTheme = themeSources.getValue("designsystem/theme/GoatTheme.kt")
        assertTrue(goatTheme.contains("fun GoatNativeTheme("))
        assertTrue(goatTheme.contains("dynamicColor: Boolean = false"))
        assertTrue(goatTheme.contains("Build.VERSION.SDK_INT >= Build.VERSION_CODES.S"))
        assertFalse(goatTheme.contains("GoatPaletteTheme"))
        assertEquals(6, GoatThemePaletteId.entries.size)
    }

    @Suppress("DEPRECATION")
    private suspend fun assertThemePreferencesContract(client: GoatCoreClient) {
        assertEquals(AppPreferences.DEFAULT_THEME_ID, client.preferences.value.themeId)
        assertFalse(client.preferences.value.dynamicColorEnabled)

        curatedIds.forEach { id ->
            assertEquals(CoreActionResult.Accepted, client.setDynamicColorEnabled(true))
            assertEquals(AppPreferences.MATERIAL_YOU_THEME_ID, client.preferences.value.themeId)
            assertTrue(client.preferences.value.dynamicColorEnabled)

            assertEquals(CoreActionResult.Accepted, client.setThemeId(id))
            assertEquals(id, client.preferences.value.themeId)
            assertEquals(id, client.preferences.value.lightThemeId)
            assertEquals(
                "Legacy setThemeId must preserve the non-active appearance instead of clobbering it",
                AppPreferences.MATERIAL_YOU_THEME_ID,
                client.preferences.value.darkThemeId,
            )
            assertFalse("Curated palette '$id' must clear global dynamicColorEnabled", client.preferences.value.dynamicColorEnabled)
            assertFalse(client.preferences.value.isMaterialYouActive(darkTheme = false, sdkInt = 34))
            assertTrue(client.preferences.value.isMaterialYouActive(darkTheme = true, sdkInt = 34))
        }

        // Legacy alias normalization via setThemeId
        assertEquals(CoreActionResult.Accepted, client.setThemeId("goat-code-dark"))
        assertEquals(AppPreferences.DEFAULT_THEME_ID, client.preferences.value.themeId)
        assertFalse(client.preferences.value.dynamicColorEnabled)

        assertEquals(CoreActionResult.Accepted, client.setThemeId("GOAT-CHAT-LIGHT"))
        assertEquals("goat-chat", client.preferences.value.themeId)
        assertFalse(client.preferences.value.dynamicColorEnabled)

        // Backward-compatible setDynamicColorEnabled(true / false)
        assertEquals(CoreActionResult.Accepted, client.setThemeId("ocean"))
        assertEquals(CoreActionResult.Accepted, client.setDynamicColorEnabled(false))
        assertEquals("ocean", client.preferences.value.themeId)
        assertEquals("ocean", client.preferences.value.lightThemeId)
        assertEquals(AppPreferences.DEFAULT_THEME_ID, client.preferences.value.darkThemeId)
        assertFalse(client.preferences.value.dynamicColorEnabled)

        assertEquals(CoreActionResult.Accepted, client.setDynamicColorEnabled(true))
        assertEquals(AppPreferences.MATERIAL_YOU_THEME_ID, client.preferences.value.themeId)
        assertEquals(AppPreferences.MATERIAL_YOU_THEME_ID, client.preferences.value.lightThemeId)
        assertEquals(AppPreferences.MATERIAL_YOU_THEME_ID, client.preferences.value.darkThemeId)
        assertTrue(client.preferences.value.dynamicColorEnabled)

        assertEquals(CoreActionResult.Accepted, client.setDynamicColorEnabled(false))
        assertEquals(AppPreferences.DEFAULT_THEME_ID, client.preferences.value.themeId)
        assertEquals(AppPreferences.DEFAULT_THEME_ID, client.preferences.value.lightThemeId)
        assertEquals(AppPreferences.DEFAULT_THEME_ID, client.preferences.value.darkThemeId)
        assertFalse(client.preferences.value.dynamicColorEnabled)

        // Independent per-appearance light and dark theme IDs (N6-105)
        assertEquals(CoreActionResult.Accepted, client.setThemeIdForAppearance(darkTheme = false, themeId = "grove"))
        assertEquals("grove", client.preferences.value.lightThemeId)
        assertEquals(AppPreferences.DEFAULT_THEME_ID, client.preferences.value.darkThemeId)
        assertFalse(client.preferences.value.isMaterialYouActive(darkTheme = false, sdkInt = 34))
        assertFalse(client.preferences.value.isMaterialYouActive(darkTheme = true, sdkInt = 34))

        assertEquals(
            CoreActionResult.Accepted,
            client.setThemeIdForAppearance(darkTheme = true, themeId = AppPreferences.MATERIAL_YOU_THEME_ID),
        )
        assertEquals("grove", client.preferences.value.lightThemeId)
        assertEquals(AppPreferences.MATERIAL_YOU_THEME_ID, client.preferences.value.darkThemeId)
        assertFalse(client.preferences.value.isMaterialYouActive(darkTheme = false, sdkInt = 34))
        assertTrue(client.preferences.value.isMaterialYouActive(darkTheme = true, sdkInt = 34))
    }

    @Suppress("DEPRECATION")
    @Test
    fun legacySetThemeIdRoutesToActiveAppearanceWithoutClobberingOtherAppearance() = runTest {
        listOf<GoatCoreClient>(UnboundGoatCoreClient(), PreviewGoatCoreClient()).forEach { client ->
            assertEquals(CoreActionResult.Accepted, client.setThemeIdForAppearance(darkTheme = false, themeId = "grove"))
            assertEquals(CoreActionResult.Accepted, client.setThemeIdForAppearance(darkTheme = true, themeId = "ember"))

            // In Light mode, legacy setThemeId updates only lightThemeId and preserves darkThemeId.
            assertEquals(CoreActionResult.Accepted, client.updateAppTheme(AppThemeMode.LIGHT))
            assertEquals(CoreActionResult.Accepted, client.setThemeId("ocean"))
            assertEquals("ocean", client.preferences.value.lightThemeId)
            assertEquals("ember", client.preferences.value.darkThemeId)

            // In Dark mode, legacy setThemeId updates only darkThemeId and preserves lightThemeId.
            assertEquals(CoreActionResult.Accepted, client.updateAppTheme(AppThemeMode.DARK))
            assertEquals(CoreActionResult.Accepted, client.setThemeId(AppPreferences.MATERIAL_YOU_THEME_ID))
            assertEquals("ocean", client.preferences.value.lightThemeId)
            assertEquals(AppPreferences.MATERIAL_YOU_THEME_ID, client.preferences.value.darkThemeId)
            assertFalse(client.preferences.value.isMaterialYouActive(darkTheme = false, sdkInt = 34))
            assertTrue(client.preferences.value.isMaterialYouActive(darkTheme = true, sdkInt = 34))
        }

        // In System mode, AppPreferences.withThemeId routes according to systemDarkTheme without clobbering the other appearance.
        val systemPrefs = AppPreferences(
            themeMode = AppThemeMode.SYSTEM,
            lightThemeId = "grove",
            darkThemeId = "ember",
        )
        val updatedSystemLight = systemPrefs.withThemeId("ocean", systemDarkTheme = false)
        assertEquals("ocean", updatedSystemLight.lightThemeId)
        assertEquals("ember", updatedSystemLight.darkThemeId)
        val updatedSystemDark = systemPrefs.withThemeId("iris", systemDarkTheme = true)
        assertEquals("grove", updatedSystemDark.lightThemeId)
        assertEquals("iris", updatedSystemDark.darkThemeId)

        val coreClientSource = readAndroidMainSource("core/models/GoatCoreClient.kt")
        assertTrue(
            "GoatCoreClient.setThemeId must be @Deprecated in favor of setThemeIdForAppearance",
            coreClientSource.contains("ReplaceWith(\"setThemeIdForAppearance(darkTheme, themeId)\")"),
        )
        val modelsSource = readAndroidMainSource("core/auth/PairingAndSettingsModels.kt")
        assertTrue(
            "AppPreferences.withThemeId must be @Deprecated in favor of withThemeIdForAppearance",
            modelsSource.contains("ReplaceWith(\"withThemeIdForAppearance(darkTheme, rawThemeId)\")"),
        )
    }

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
