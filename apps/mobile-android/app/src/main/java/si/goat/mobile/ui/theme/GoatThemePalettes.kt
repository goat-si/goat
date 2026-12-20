package si.goat.mobile.ui.theme

import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.Immutable
import androidx.compose.ui.graphics.Color

/**
 * Canonical 6 curated Recessed Precision theme palettes (DESIGN.md §2.1.1, §2.2),
 * synced 1:1 with `@goat2/client/theme-palettes` and iOS Wave 8C/8D.
 */
enum class GoatThemePaletteId(
    val id: String,
    val displayName: String,
    val legacyAliases: Set<String> = emptySet(),
) {
    STOCK(
        id = "stock",
        displayName = "Stock",
        legacyAliases = setOf("goat-code", "goat-code-light", "goat-code-dark", "default"),
    ),
    GOAT_CHAT(
        id = "goat-chat",
        displayName = "GOAT Chat",
        legacyAliases = setOf("goat-chat-light", "goat-chat-dark"),
    ),
    GROVE(
        id = "grove",
        displayName = "Grove",
    ),
    OCEAN(
        id = "ocean",
        displayName = "Ocean",
    ),
    EMBER(
        id = "ember",
        displayName = "Ember",
    ),
    IRIS(
        id = "iris",
        displayName = "Iris",
    ),
}

@Immutable
data class GoatThemePalette(
    val id: GoatThemePaletteId,
    val light: GoatColorTokens,
    val dark: GoatColorTokens,
    val lightSwatch: Color,
    val darkSwatch: Color,
    val lightAccent: Color,
    val darkAccent: Color,
) {
    fun tokens(darkTheme: Boolean): GoatColorTokens = if (darkTheme) dark else light
}

private data class RecessedPaletteQuad(
    val canvas: Color,
    val surface: Color,
    val surfaceRaised: Color,
    val accent: Color,
)

/**
 * Curated 6-palette Recessed Precision registry for Native Android.
 *
 * Invariants (DESIGN.md §1.2, §2.1.1, §2.2, PHIL-03):
 * - All 6 palettes share neutral Recessed Precision inks, chrome, and signal tokens and vary
 *   only `canvas`, `surface`, `surfaceRaised`, and `accent` (focus/link).
 * - Primary controls and active switches remain strictly monochrome ink in every palette.
 * - Every text token meets WCAG 2.2 AA (>= 4.5:1) on screen, card, groupedCard, and navSurface,
 *   and every UI control token meets >= 3.0:1 across all 12 Light/Dark combinations.
 * - Zero legacy dark canvas (`#181818`) or pure `#000000` surfaces.
 */
object GoatThemePalettes {
    // Shared Recessed Precision Light tokens (DESIGN.md §2.1-§2.2)
    private val LightPrimaryInk = Color(0xFF15171B)
    private val LightMutedInk = Color(0xFF363E49)
    private val LightFaintInk = Color(0xFF555E6B)
    private val LightOnPrimary = Color(0xFFFFFFFF)
    private val LightBorder = Color(0xFFDCDFE5)
    // iOS hairlineColor: the border at 70% (GoatTokens.swift:181-184), visible on cards and the page.
    private val LightDivider = LightBorder.copy(alpha = 0.7f)
    private val LightNavSurface = Color(0xFFF6F6F8)
    private val LightNavSelected = Color(0xFFE0E4EB)
    private val LightSwitchInactiveThumb = Color(0xFF52525B)
    private val LightStatusOnline = Color(0xFF0F6D43)
    private val LightWarning = Color(0xFF9A4708)
    private val LightDanger = Color(0xFFB51D2B)
    private val LightPrMerged = Color(0xFF6D28D9)

    // Shared Recessed Precision Dark tokens (DESIGN.md §2.1-§2.2)
    private val DarkPrimaryInk = Color(0xFFF1F2F5)
    private val DarkMutedInk = Color(0xFFBCC2CF)
    private val DarkFaintInk = Color(0xFF9BA3B3)
    private val DarkOnPrimary = Color(0xFF15171B)
    private val DarkBorder = Color(0xFF2D3038)
    private val DarkDivider = DarkBorder.copy(alpha = 0.7f)
    private val DarkNavSurface = Color(0xFF101013)
    private val DarkNavSelected = Color(0xFF23262D)
    private val DarkStatusOnline = Color(0xFF6EE7B7)
    private val DarkWarning = Color(0xFFFCD34D)
    private val DarkDanger = Color(0xFFFF7B86)
    private val DarkPrMerged = Color(0xFFC4B5FD)
    private val TerminalCanvasDark = Color(0xFF101114)

    val Stock: GoatThemePalette = createPalette(
        id = GoatThemePaletteId.STOCK,
        light = RecessedPaletteQuad(
            canvas = Color(0xFFF1F2F4),
            surface = Color(0xFFE6E9EE),
            surfaceRaised = Color(0xFFFDFDFE),
            accent = Color(0xFF115EA6),
        ),
        dark = RecessedPaletteQuad(
            canvas = Color(0xFF16171A),
            surface = Color(0xFF24262C),
            surfaceRaised = Color(0xFF2B2E35),
            accent = Color(0xFF83C1FF),
        ),
    )

    val GoatChat: GoatThemePalette = createPalette(
        id = GoatThemePaletteId.GOAT_CHAT,
        light = RecessedPaletteQuad(
            canvas = Color(0xFFF4EFF2),
            surface = Color(0xFFEAE2E7),
            surfaceRaised = Color(0xFFFEFCFD),
            accent = Color(0xFF9E315C),
        ),
        dark = RecessedPaletteQuad(
            canvas = Color(0xFF19161A),
            surface = Color(0xFF28242C),
            surfaceRaised = Color(0xFF302B34),
            accent = Color(0xFFF3A1C5),
        ),
    )

    val Grove: GoatThemePalette = createPalette(
        id = GoatThemePaletteId.GROVE,
        light = RecessedPaletteQuad(
            canvas = Color(0xFFEEF3F0),
            surface = Color(0xFFE2EAE5),
            surfaceRaised = Color(0xFFFCFEFD),
            accent = Color(0xFF126847),
        ),
        dark = RecessedPaletteQuad(
            canvas = Color(0xFF141916),
            surface = Color(0xFF222924),
            surfaceRaised = Color(0xFF29322C),
            accent = Color(0xFF80D6A1),
        ),
    )

    val Ocean: GoatThemePalette = createPalette(
        id = GoatThemePaletteId.OCEAN,
        light = RecessedPaletteQuad(
            canvas = Color(0xFFEEF2F6),
            surface = Color(0xFFE2E8F0),
            surfaceRaised = Color(0xFFFCFDFD),
            accent = Color(0xFF105E9C),
        ),
        dark = RecessedPaletteQuad(
            canvas = Color(0xFF14181D),
            surface = Color(0xFF222831),
            surfaceRaised = Color(0xFF29303B),
            accent = Color(0xFF84C5FF),
        ),
    )

    val Ember: GoatThemePalette = createPalette(
        id = GoatThemePaletteId.EMBER,
        light = RecessedPaletteQuad(
            canvas = Color(0xFFF4F0EC),
            surface = Color(0xFFEAE3DD),
            surfaceRaised = Color(0xFFFEFDFC),
            accent = Color(0xFF99421C),
        ),
        dark = RecessedPaletteQuad(
            canvas = Color(0xFF1B1614),
            surface = Color(0xFF2B2521),
            surfaceRaised = Color(0xFF342D28),
            accent = Color(0xFFF8B08A),
        ),
    )

    val Iris: GoatThemePalette = createPalette(
        id = GoatThemePaletteId.IRIS,
        light = RecessedPaletteQuad(
            canvas = Color(0xFFF1EFF7),
            surface = Color(0xFFE6E2F0),
            surfaceRaised = Color(0xFFFDFCFF),
            accent = Color(0xFF6242A6),
        ),
        dark = RecessedPaletteQuad(
            canvas = Color(0xFF18161E),
            surface = Color(0xFF272431),
            surfaceRaised = Color(0xFF302C3A),
            accent = Color(0xFFC1AFFF),
        ),
    )

    /** All 6 curated palettes in canonical DESIGN.md §2.1.1 order. */
    val all: List<GoatThemePalette> = listOf(
        Stock,
        GoatChat,
        Grove,
        Ocean,
        Ember,
        Iris,
    )

    fun paletteFor(id: GoatThemePaletteId): GoatThemePalette = when (id) {
        GoatThemePaletteId.STOCK -> Stock
        GoatThemePaletteId.GOAT_CHAT -> GoatChat
        GoatThemePaletteId.GROVE -> Grove
        GoatThemePaletteId.OCEAN -> Ocean
        GoatThemePaletteId.EMBER -> Ember
        GoatThemePaletteId.IRIS -> Iris
    }

    /** Resolves a canonical or legacy theme identifier, falling back cleanly to [Stock]. */
    fun resolve(rawId: String?): GoatThemePalette {
        val normalized = rawId?.trim()?.lowercase().orEmpty()
        if (normalized.isEmpty()) return Stock
        return all.firstOrNull { palette ->
            palette.id.id == normalized || normalized in palette.id.legacyAliases
        } ?: Stock
    }

    fun tokensFor(id: GoatThemePaletteId, darkTheme: Boolean): GoatColorTokens =
        paletteFor(id).tokens(darkTheme)

    fun tokensFor(rawId: String?, darkTheme: Boolean): GoatColorTokens =
        resolve(rawId).tokens(darkTheme)

    private fun createPalette(
        id: GoatThemePaletteId,
        light: RecessedPaletteQuad,
        dark: RecessedPaletteQuad,
    ): GoatThemePalette = GoatThemePalette(
        id = id,
        light = buildLightTokens(light),
        dark = buildDarkTokens(dark),
        lightSwatch = light.canvas,
        darkSwatch = dark.canvas,
        lightAccent = light.accent,
        darkAccent = dark.accent,
    )

    private fun buildLightTokens(quad: RecessedPaletteQuad): GoatColorTokens = GoatColorTokens(
        isDark = false,
        // Light stepping: card (surfaceRaised) > screen (canvas) > groupedCard (surface).
        screen = quad.canvas,
        card = quad.surfaceRaised,
        groupedCard = quad.surface,
        border = LightBorder,
        divider = LightDivider,
        navSurface = LightNavSurface,
        navSelectedIndicator = LightNavSelected,
        foreground = LightPrimaryInk,
        foregroundMuted = LightMutedInk,
        foregroundTertiary = LightFaintInk,
        // Pure monochrome primary controls (FE-COLOR-RESTRAINT-01 / PHIL-03)
        primary = LightPrimaryInk,
        onPrimary = LightOnPrimary,
        secondarySurface = quad.surface,
        onSecondarySurface = LightPrimaryInk,
        switchActiveTrack = LightPrimaryInk,
        switchActiveThumb = LightOnPrimary,
        switchInactiveTrack = LightBorder,
        switchInactiveThumb = LightSwitchInactiveThumb,
        // Palette accent reserved strictly for focus & hyperlinks
        focus = quad.accent,
        link = quad.accent,
        attention = LightWarning,
        attentionSurface = Color(0xFFFBF3E6),
        statusOnline = LightStatusOnline,
        statusOnlineSurface = Color(0xFFECFDF5),
        warning = LightWarning,
        warningSurface = Color(0xFFFBF3E6),
        warningBorder = Color(0x529A4708),
        danger = LightDanger,
        dangerSurface = Color(0xFFFBECEF),
        dangerBorder = Color(0x52B51D2B),
        prOpen = LightStatusOnline,
        prOpenSurface = Color(0xFFECFDF5),
        prClosed = LightDanger,
        prClosedSurface = Color(0xFFFBECEF),
        prMerged = LightPrMerged,
        prMergedSurface = Color(0xFFF3EEFF),
        prDraft = LightFaintInk,
        prDraftSurface = Color(0xFFEFF1F4),
        diffAddForeground = Color(0xFF047857),
        diffAddSurface = Color(0xFFECFDF5),
        diffRemoveForeground = Color(0xFFB91C1C),
        diffRemoveSurface = Color(0xFFFEF2F2),
        diffHunkForeground = Color(0xFF0169CC),
        diffHunkSurface = Color(0xFFEFF6FF),
        terminalCanvas = TerminalCanvasDark,
        terminalForeground = DarkPrimaryInk,
        terminalMuted = DarkFaintInk,
    )

    private fun buildDarkTokens(quad: RecessedPaletteQuad): GoatColorTokens = GoatColorTokens(
        isDark = true,
        // Dark stepping: screen (canvas) < card (surface) < groupedCard (surfaceRaised).
        screen = quad.canvas,
        card = quad.surface,
        groupedCard = quad.surfaceRaised,
        border = DarkBorder,
        divider = DarkDivider,
        navSurface = DarkNavSurface,
        navSelectedIndicator = DarkNavSelected,
        foreground = DarkPrimaryInk,
        foregroundMuted = DarkMutedInk,
        foregroundTertiary = DarkFaintInk,
        // Pure monochrome primary controls (FE-COLOR-RESTRAINT-01 / PHIL-03)
        primary = DarkPrimaryInk,
        onPrimary = DarkOnPrimary,
        secondarySurface = quad.surfaceRaised,
        onSecondarySurface = DarkPrimaryInk,
        switchActiveTrack = DarkPrimaryInk,
        switchActiveThumb = DarkOnPrimary,
        switchInactiveTrack = quad.surfaceRaised,
        switchInactiveThumb = DarkMutedInk,
        // Palette accent reserved strictly for focus & hyperlinks
        focus = quad.accent,
        link = quad.accent,
        attention = DarkWarning,
        attentionSurface = Color(0xFF382C16),
        statusOnline = DarkStatusOnline,
        statusOnlineSurface = Color(0xFF132A22),
        warning = DarkWarning,
        warningSurface = Color(0xFF382C16),
        warningBorder = Color(0x52FCD34D),
        danger = DarkDanger,
        dangerSurface = Color(0xFF3A1E22),
        dangerBorder = Color(0x52FF7B86),
        prOpen = DarkStatusOnline,
        prOpenSurface = Color(0xFF132A22),
        prClosed = DarkDanger,
        prClosedSurface = Color(0xFF3A1E22),
        prMerged = DarkPrMerged,
        prMergedSurface = Color(0xFF27213A),
        prDraft = DarkMutedInk,
        prDraftSurface = Color(0xFF23262D),
        diffAddForeground = DarkStatusOnline,
        diffAddSurface = Color(0xFF132A22),
        diffRemoveForeground = DarkDanger,
        diffRemoveSurface = Color(0xFF30181A),
        diffHunkForeground = Color(0xFF83C1FF),
        diffHunkSurface = Color(0xFF192433),
        terminalCanvas = TerminalCanvasDark,
        terminalForeground = DarkPrimaryInk,
        terminalMuted = DarkFaintInk,
    )
}

/**
 * Applies any of the 6 curated Recessed Precision palettes to a Compose subtree without
 * modifying the global [GoatNativeTheme] entry point.
 */
@Composable
fun GoatPaletteTheme(
    paletteId: GoatThemePaletteId = GoatThemePaletteId.STOCK,
    darkTheme: Boolean = isSystemInDarkTheme(),
    content: @Composable () -> Unit,
) {
    val tokens = GoatThemePalettes.tokensFor(paletteId, darkTheme)
    CompositionLocalProvider(LocalGoatColors provides tokens) {
        MaterialTheme(
            colorScheme = tokens.toMaterialColorScheme(),
            typography = GoatTokens.TypographySet,
            content = content,
        )
    }
}
