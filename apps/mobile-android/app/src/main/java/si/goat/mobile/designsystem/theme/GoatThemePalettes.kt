package si.goat.mobile.designsystem.theme

import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.remember
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.lerp
import java.util.concurrent.ConcurrentHashMap
import si.goat.mobile.core.ffi.DirectCoreUtilityUniFfi
import si.goat.mobile.core.ffi.UniFFINativeClientBridge
import si.goat.mobile.core.ffi.UniFFIReflectionSupport

/**
 * Canonical 6 curated Recessed Precision theme palettes (DESIGN.md §2.1.1, §2.2),
 * synced 1:1 with Rust `mobile_ui_contracts_ffi::resolve_mobile_theme_palette` (`LANE-RS-8`).
 */
enum class GoatThemePaletteId(
    val id: String,
    val displayName: String,
    val legacyAliases: Set<String> = emptySet(),
    internal val rustThemeId: String = id,
) {
    STOCK(
        id = "stock",
        displayName = "Stock",
        legacyAliases = setOf("goat-code", "goat-code-light", "goat-code-dark", "default", "goat"),
        rustThemeId = "goat-code",
    ),
    GOAT_CHAT(
        id = "goat-chat",
        displayName = "GOAT Chat",
        legacyAliases = setOf("goat-chat-light", "goat-chat-dark"),
    ),
    GROVE(
        id = "grove",
        displayName = "Grove",
        legacyAliases = setOf("grove-light", "grove-dark"),
    ),
    OCEAN(
        id = "ocean",
        displayName = "Ocean",
        legacyAliases = setOf("ocean-light", "ocean-dark"),
    ),
    EMBER(
        id = "ember",
        displayName = "Ember",
        legacyAliases = setOf("ember-light", "ember-dark"),
    ),
    IRIS(
        id = "iris",
        displayName = "Iris",
        legacyAliases = setOf("iris-light", "iris-dark"),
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

/** Platform-independent mirror of Rust `FfiMobileThemePaletteTokens` (`LANE-RS-8`). */
internal data class RustMobileThemePaletteTokens(
    val id: String,
    val label: String,
    val isDark: Boolean,
    val screen: String,
    val canvas: String,
    val surface: String,
    val surfaceRaised: String,
    val card: String,
    val groupedCard: String,
    val sidebar: String,
    val recessedTray: String,
    val border: String,
    val foreground: String,
    val foregroundMuted: String,
    val foregroundTertiary: String,
    val primary: String,
    val primaryForeground: String,
    val accent: String,
    val focus: String,
    val statusOnline: String,
    val error: String,
    val errorSurface: String,
    val warning: String,
    val warningSurface: String,
    val prOpen: String,
    val prOpenSurface: String,
    val prMerged: String,
    val prMergedSurface: String,
    val prClosed: String,
    val prClosedSurface: String,
    val prDraft: String,
    val prDraftSurface: String,
    val terminalBackground: String,
    val terminalForeground: String,
    val terminalMuted: String,
)

/**
 * Canonical bridge to Rust `mobile_ui_contracts_ffi` (`LANE-RS-8`: `normalize_mobile_theme_id`,
 * `resolve_mobile_theme_palette`). Routes production Android builds through UniFFI
 * `expo.modules.goatpenrs.core.Goat_client_coreKt`, keeping a compact JVM fallback only when
 * native `.so` is absent in Robolectric/JVM unit tests.
 */
internal object GoatThemePaletteBridge {
    private const val TOP_LEVEL_CLASS: String = "${UniFFINativeClientBridge.PKG}.Goat_client_coreKt"

    @Volatile
    private var normalizeOverride: ((String) -> GoatThemePaletteId)? = null

    @Volatile
    private var resolveOverride: ((String, Boolean) -> RustMobileThemePaletteTokens)? = null

    internal fun setRuntimeOverrideForTests(
        normalizeId: ((String) -> GoatThemePaletteId)?,
        resolvePalette: ((String, Boolean) -> RustMobileThemePaletteTokens)?,
    ) {
        normalizeOverride = normalizeId
        resolveOverride = resolvePalette
    }

    internal fun resetForTests() {
        normalizeOverride = null
        resolveOverride = null
    }

    fun normalizeThemeId(rawId: String?): GoatThemePaletteId {
        val trimmed = rawId?.trim().orEmpty()
        if (trimmed.isEmpty()) return GoatThemePaletteId.STOCK
        normalizeOverride?.let { return it(trimmed) }
        DirectCoreUtilityUniFfi.normalizeMobileThemeId(trimmed)?.let { return mapRustThemeEnumName(it) }
        if (UniFFINativeClientBridge.isAvailable()) {
            val topLevel = UniFFIReflectionSupport.loadClassOrNull(TOP_LEVEL_CLASS)
            if (topLevel != null && UniFFIReflectionSupport.findMethod(topLevel, "normalizeMobileThemeId", 1) != null) {
                val ffiEnum = runCatching {
                    UniFFIReflectionSupport.invokeStatic(topLevel, "normalizeMobileThemeId", trimmed)
                }.getOrNull()
                if (ffiEnum != null) {
                    return mapRustThemeEnumName(ffiEnum.toString())
                }
            }
        }
        return fallbackNormalizeThemeId(trimmed)
    }

    fun resolvePalette(id: GoatThemePaletteId, isDark: Boolean): RustMobileThemePaletteTokens {
        resolveOverride?.let { return it(id.rustThemeId, isDark) }
        DirectCoreUtilityUniFfi.resolveMobileThemePalette(id.rustThemeId, isDark)?.let { return it }
        if (UniFFINativeClientBridge.isAvailable()) {
            val topLevel = UniFFIReflectionSupport.loadClassOrNull(TOP_LEVEL_CLASS)
            if (topLevel != null && UniFFIReflectionSupport.findMethod(topLevel, "resolveMobileThemePalette", 2) != null) {
                val raw = runCatching {
                    UniFFIReflectionSupport.invokeStatic(topLevel, "resolveMobileThemePalette", id.rustThemeId, isDark)
                }.getOrNull()
                if (raw != null) {
                    return readRustPalette(raw, isDark)
                }
            }
        }
        return fallbackRustPalette(id, isDark)
    }

    internal fun fallbackNormalizeThemeId(rawId: String): GoatThemePaletteId {
        val lower = rawId.trim().lowercase()
        return GoatThemePaletteId.entries.firstOrNull { entry ->
            entry.id == lower || entry.rustThemeId == lower || lower in entry.legacyAliases
        } ?: GoatThemePaletteId.STOCK
    }

    private fun mapRustThemeEnumName(name: String): GoatThemePaletteId = when (name.uppercase()) {
        "GOAT_CHAT" -> GoatThemePaletteId.GOAT_CHAT
        "GROVE" -> GoatThemePaletteId.GROVE
        "OCEAN" -> GoatThemePaletteId.OCEAN
        "EMBER" -> GoatThemePaletteId.EMBER
        "IRIS" -> GoatThemePaletteId.IRIS
        else -> GoatThemePaletteId.STOCK
    }

    internal fun readRustPalette(raw: Any, isDark: Boolean): RustMobileThemePaletteTokens =
        RustMobileThemePaletteTokens(
            id = UniFFIReflectionSupport.readString(raw, "id", "goat-code"),
            label = UniFFIReflectionSupport.readString(raw, "label", "GOAT"),
            isDark = UniFFIReflectionSupport.readBoolean(raw, "isDark", isDark),
            screen = UniFFIReflectionSupport.readString(raw, "screen"),
            canvas = UniFFIReflectionSupport.readString(raw, "canvas"),
            surface = UniFFIReflectionSupport.readString(raw, "surface"),
            surfaceRaised = UniFFIReflectionSupport.readString(raw, "surfaceRaised"),
            card = UniFFIReflectionSupport.readString(raw, "card"),
            groupedCard = UniFFIReflectionSupport.readString(raw, "groupedCard"),
            sidebar = UniFFIReflectionSupport.readString(raw, "sidebar"),
            recessedTray = UniFFIReflectionSupport.readString(raw, "recessedTray"),
            border = UniFFIReflectionSupport.readString(raw, "border"),
            foreground = UniFFIReflectionSupport.readString(raw, "foreground"),
            foregroundMuted = UniFFIReflectionSupport.readString(raw, "foregroundMuted"),
            foregroundTertiary = UniFFIReflectionSupport.readString(raw, "foregroundTertiary"),
            primary = UniFFIReflectionSupport.readString(raw, "primary"),
            primaryForeground = UniFFIReflectionSupport.readString(raw, "primaryForeground"),
            accent = UniFFIReflectionSupport.readString(raw, "accent"),
            focus = UniFFIReflectionSupport.readString(raw, "focus"),
            statusOnline = UniFFIReflectionSupport.readString(raw, "statusOnline"),
            error = UniFFIReflectionSupport.readString(raw, "error"),
            errorSurface = UniFFIReflectionSupport.readString(raw, "errorSurface"),
            warning = UniFFIReflectionSupport.readString(raw, "warning"),
            warningSurface = UniFFIReflectionSupport.readString(raw, "warningSurface"),
            prOpen = UniFFIReflectionSupport.readString(raw, "prOpen"),
            prOpenSurface = UniFFIReflectionSupport.readString(raw, "prOpenSurface"),
            prMerged = UniFFIReflectionSupport.readString(raw, "prMerged"),
            prMergedSurface = UniFFIReflectionSupport.readString(raw, "prMergedSurface"),
            prClosed = UniFFIReflectionSupport.readString(raw, "prClosed"),
            prClosedSurface = UniFFIReflectionSupport.readString(raw, "prClosedSurface"),
            prDraft = UniFFIReflectionSupport.readString(raw, "prDraft"),
            prDraftSurface = UniFFIReflectionSupport.readString(raw, "prDraftSurface"),
            terminalBackground = UniFFIReflectionSupport.readString(raw, "terminalBackground"),
            terminalForeground = UniFFIReflectionSupport.readString(raw, "terminalForeground"),
            terminalMuted = UniFFIReflectionSupport.readString(raw, "terminalMuted"),
        )

    private data class FallbackQuad(
        val canvas: String,
        val surface: String,
        val surfaceRaised: String,
        val accent: String,
    )

    private fun fallbackQuad(id: GoatThemePaletteId, isDark: Boolean): FallbackQuad = when (id) {
        GoatThemePaletteId.STOCK -> if (isDark) {
            FallbackQuad("#16171A", "#24262C", "#2B2E35", "#83C1FF")
        } else {
            FallbackQuad("#FBFCFD", "#EFF1F5", "#FDFDFE", "#115EA6")
        }
        GoatThemePaletteId.GOAT_CHAT -> if (isDark) {
            FallbackQuad("#19161A", "#28242C", "#302B34", "#F3A1C5")
        } else {
            FallbackQuad("#FDFBFC", "#F3EEF2", "#FEFCFD", "#9E315C")
        }
        GoatThemePaletteId.GROVE -> if (isDark) {
            FallbackQuad("#141916", "#222924", "#29322C", "#80D6A1")
        } else {
            FallbackQuad("#F9FCFA", "#ECF2EE", "#FCFEFD", "#126847")
        }
        GoatThemePaletteId.OCEAN -> if (isDark) {
            FallbackQuad("#14181D", "#222831", "#29303B", "#84C5FF")
        } else {
            FallbackQuad("#F9FBFE", "#ECF1F6", "#FCFDFD", "#105E9C")
        }
        GoatThemePaletteId.EMBER -> if (isDark) {
            FallbackQuad("#1B1614", "#2B2521", "#342D28", "#F8B08A")
        } else {
            FallbackQuad("#FDFBF9", "#F4EFEB", "#FEFDFC", "#99421C")
        }
        GoatThemePaletteId.IRIS -> if (isDark) {
            FallbackQuad("#18161E", "#272431", "#302C3A", "#C1AFFF")
        } else {
            FallbackQuad("#FBFAFE", "#F0EEF7", "#FDFCFF", "#6242A6")
        }
    }

    /** Exact mirror of Rust `crates/goat2-client-core/src/mobile_ui_contracts/theme_registry.rs` for pure-JVM tests. */
    internal fun fallbackRustPalette(id: GoatThemePaletteId, isDark: Boolean): RustMobileThemePaletteTokens {
        val q = fallbackQuad(id, isDark)
        return if (isDark) {
            RustMobileThemePaletteTokens(
                id = id.rustThemeId,
                label = id.displayName,
                isDark = true,
                screen = "#0B0B0D",
                canvas = q.canvas,
                surface = q.surface,
                surfaceRaised = q.surfaceRaised,
                card = q.surface,
                groupedCard = q.surfaceRaised,
                sidebar = "#101013",
                recessedTray = "#23262D",
                border = "#2D3038",
                foreground = "#F1F2F5",
                foregroundMuted = "#BCC2CF",
                foregroundTertiary = "#9BA3B3",
                primary = "#F1F2F5",
                primaryForeground = "#15171B",
                accent = q.accent,
                focus = q.accent,
                statusOnline = "#6EE7B7",
                error = "#FF7B86",
                errorSurface = "#3A1E22",
                warning = "#FCD34D",
                warningSurface = "#382C16",
                prOpen = "#6EE7B7",
                prOpenSurface = "#132A22",
                prMerged = "#C1AFFF",
                prMergedSurface = "#261F38",
                prClosed = "#FF7B86",
                prClosedSurface = "#3A1E22",
                prDraft = "#BCC2CF",
                prDraftSurface = "#282C34",
                terminalBackground = "#101114",
                terminalForeground = "#F1F2F5",
                terminalMuted = "#9BA3B3",
            )
        } else {
            RustMobileThemePaletteTokens(
                id = id.rustThemeId,
                label = id.displayName,
                isDark = false,
                screen = "#F1F2F4",
                canvas = q.canvas,
                surface = q.surface,
                surfaceRaised = q.surfaceRaised,
                card = q.surfaceRaised,
                groupedCard = q.surface,
                sidebar = "#F6F6F8",
                recessedTray = "#E0E4EB",
                border = "#DCDFE5",
                foreground = "#15171B",
                foregroundMuted = "#363E49",
                foregroundTertiary = "#555E6B",
                primary = "#15171B",
                primaryForeground = "#FFFFFF",
                accent = q.accent,
                focus = q.accent,
                statusOnline = "#0F6D43",
                error = "#B51D2B",
                errorSurface = "#FBECEF",
                warning = "#9A4708",
                warningSurface = "#FBF3E6",
                prOpen = "#0F6D43",
                prOpenSurface = "#E9F5EF",
                prMerged = "#6242A6",
                prMergedSurface = "#F2EEF9",
                prClosed = "#B51D2B",
                prClosedSurface = "#FBECEF",
                prDraft = "#555E6B",
                prDraftSurface = "#EFF1F5",
                terminalBackground = "#F5F6F8",
                terminalForeground = "#15171B",
                terminalMuted = "#555E6B",
            )
        }
    }
}

/**
 * Curated 6-palette Recessed Precision registry for Native Android, backed canonically by Rust
 * `resolveMobileThemePalette` (`LANE-RS-8`).
 *
 * Invariants (DESIGN.md §1.2, §2.1.1, §2.2, PHIL-03):
 * - All 6 palettes share neutral Recessed Precision inks, chrome, and signal tokens and vary
 *   `screen`/`canvas`, `card`, `groupedCard`, and `accent` (focus/link).
 * - Primary controls and active switches remain strictly monochrome ink in every palette.
 * - Every text token meets WCAG 2.2 AA (>= 4.5:1) on screen, card, groupedCard, and navSurface,
 *   every UI control token meets >= 3.0:1, and light porcelain elevation maintains >= 1.08:1 across
 *   all 12 Light/Dark combinations.
 * - Zero legacy dark canvas (`#181818`) or pure `#000000` surfaces.
 */
object GoatThemePalettes {
    private val cache = ConcurrentHashMap<GoatThemePaletteId, GoatThemePalette>()

    val Stock: GoatThemePalette get() = paletteFor(GoatThemePaletteId.STOCK)
    val GoatChat: GoatThemePalette get() = paletteFor(GoatThemePaletteId.GOAT_CHAT)
    val Grove: GoatThemePalette get() = paletteFor(GoatThemePaletteId.GROVE)
    val Ocean: GoatThemePalette get() = paletteFor(GoatThemePaletteId.OCEAN)
    val Ember: GoatThemePalette get() = paletteFor(GoatThemePaletteId.EMBER)
    val Iris: GoatThemePalette get() = paletteFor(GoatThemePaletteId.IRIS)

    /** All 6 curated palettes in canonical DESIGN.md §2.1.1 order. */
    val all: List<GoatThemePalette>
        get() = GoatThemePaletteId.entries.map(::paletteFor)

    fun paletteFor(id: GoatThemePaletteId): GoatThemePalette =
        cache.computeIfAbsent(id, ::resolveFromRust)

    /** Resolves a canonical or legacy theme identifier via Rust `normalizeMobileThemeId`, falling back to [Stock]. */
    fun resolve(rawId: String?): GoatThemePalette =
        paletteFor(GoatThemePaletteBridge.normalizeThemeId(rawId))

    fun tokensFor(id: GoatThemePaletteId, darkTheme: Boolean): GoatColorTokens =
        paletteFor(id).tokens(darkTheme)

    fun tokensFor(rawId: String?, darkTheme: Boolean): GoatColorTokens =
        resolve(rawId).tokens(darkTheme)

    internal fun resetCacheForTests() {
        cache.clear()
    }

    private fun resolveFromRust(id: GoatThemePaletteId): GoatThemePalette {
        val rustLight = GoatThemePaletteBridge.resolvePalette(id, isDark = false)
        val rustDark = GoatThemePaletteBridge.resolvePalette(id, isDark = true)
        val lightTokens = mapRustTokens(rustLight)
        val darkTokens = mapRustTokens(rustDark)
        return GoatThemePalette(
            id = id,
            light = lightTokens,
            dark = darkTokens,
            lightSwatch = lightTokens.screen,
            darkSwatch = darkTokens.screen,
            lightAccent = lightTokens.focus,
            darkAccent = darkTokens.focus,
        )
    }

    private fun mapRustTokens(rust: RustMobileThemePaletteTokens): GoatColorTokens {
        val border = parseHexColor(rust.border, if (rust.isDark) Color(0xFF2D3038) else Color(0xFFDCDFE5))
        val divider = border.copy(alpha = 0.7f)
        val surface = parseHexColor(rust.surface, if (rust.isDark) Color(0xFF24262C) else Color(0xFFEFF1F5))
        val surfaceRaised = parseHexColor(rust.surfaceRaised, if (rust.isDark) Color(0xFF2B2E35) else Color(0xFFFDFDFE))
        val canvas = parseHexColor(rust.canvas, if (rust.isDark) Color(0xFF16171A) else Color(0xFFFBFCFD))
        val recessedTray = parseHexColor(rust.recessedTray, if (rust.isDark) Color(0xFF23262D) else Color(0xFFE0E4EB))
        val accent = parseHexColor(rust.accent, if (rust.isDark) Color(0xFF83C1FF) else Color(0xFF115EA6))
        val focus = parseHexColor(rust.focus, accent)
        val warning = parseHexColor(rust.warning, if (rust.isDark) Color(0xFFFCD34D) else Color(0xFF9A4708))
        val warningSurface = parseHexColor(rust.warningSurface, if (rust.isDark) Color(0xFF382C16) else Color(0xFFFBF3E6))
        val danger = parseHexColor(rust.error, if (rust.isDark) Color(0xFFFF7B86) else Color(0xFFB51D2B))
        val dangerSurface = parseHexColor(rust.errorSurface, if (rust.isDark) Color(0xFF3A1E22) else Color(0xFFFBECEF))
        val primary = parseHexColor(rust.primary, if (rust.isDark) Color(0xFFF1F2F5) else Color(0xFF15171B))
        val onPrimary = parseHexColor(rust.primaryForeground, if (rust.isDark) Color(0xFF15171B) else Color(0xFFFFFFFF))
        val fg = parseHexColor(rust.foreground, if (rust.isDark) Color(0xFFF1F2F5) else Color(0xFF15171B))
        val fgMuted = parseHexColor(rust.foregroundMuted, if (rust.isDark) Color(0xFFBCC2CF) else Color(0xFF363E49))
        val fgTertiary = parseHexColor(rust.foregroundTertiary, if (rust.isDark) Color(0xFF9BA3B3) else Color(0xFF555E6B))
        val statusOnline = parseHexColor(rust.statusOnline, if (rust.isDark) Color(0xFF6EE7B7) else Color(0xFF0F6D43))
        val prOpen = parseHexColor(rust.prOpen, if (rust.isDark) Color(0xFF6EE7B7) else Color(0xFF0F6D43))
        val prOpenSurface = parseHexColor(rust.prOpenSurface, if (rust.isDark) Color(0xFF132A22) else Color(0xFFE9F5EF))

        // Dark stepping: screen (canvas) < card (surface) < groupedCard (surfaceRaised).
        // Light porcelain stepping (P0-16): card (surfaceRaised) > screen (surface, >= 1.08:1 contrast)
        // > groupedCard (42% recessed step toward recessedTray), keeping all 6 palettes distinct.
        val screenColor = if (rust.isDark) canvas else surface
        val cardColor = parseHexColor(rust.card, if (rust.isDark) Color(0xFF24262C) else Color(0xFFFDFDFE))
        val groupedCardColor = if (rust.isDark) {
            parseHexColor(rust.groupedCard, Color(0xFF2B2E35))
        } else {
            lerp(surface, recessedTray, 0.42f)
        }
        val secondarySurfaceColor = if (rust.isDark) surfaceRaised else groupedCardColor

        return GoatColorTokens(
            isDark = rust.isDark,
            screen = screenColor,
            card = cardColor,
            groupedCard = groupedCardColor,
            border = border,
            divider = divider,
            navSurface = parseHexColor(rust.sidebar, if (rust.isDark) Color(0xFF101013) else Color(0xFFF6F6F8)),
            navSelectedIndicator = recessedTray,
            foreground = fg,
            foregroundMuted = fgMuted,
            foregroundTertiary = fgTertiary,
            primary = primary,
            onPrimary = onPrimary,
            secondarySurface = secondarySurfaceColor,
            onSecondarySurface = fg,
            switchActiveTrack = primary,
            switchActiveThumb = onPrimary,
            switchInactiveTrack = if (rust.isDark) surfaceRaised else border,
            switchInactiveThumb = if (rust.isDark) fgMuted else Color(0xFF52525B),
            focus = focus,
            link = accent,
            attention = warning,
            attentionSurface = warningSurface,
            statusOnline = statusOnline,
            statusOnlineSurface = prOpenSurface,
            warning = warning,
            warningSurface = warningSurface,
            warningBorder = warning.copy(alpha = 0.32f),
            danger = danger,
            dangerSurface = dangerSurface,
            dangerBorder = danger.copy(alpha = 0.32f),
            prOpen = prOpen,
            prOpenSurface = prOpenSurface,
            prClosed = parseHexColor(rust.prClosed, if (rust.isDark) Color(0xFFFF7B86) else Color(0xFFB51D2B)),
            prClosedSurface = parseHexColor(rust.prClosedSurface, if (rust.isDark) Color(0xFF3A1E22) else Color(0xFFFBECEF)),
            prMerged = parseHexColor(rust.prMerged, if (rust.isDark) Color(0xFFC1AFFF) else Color(0xFF6242A6)),
            prMergedSurface = parseHexColor(rust.prMergedSurface, if (rust.isDark) Color(0xFF261F38) else Color(0xFFF2EEF9)),
            prDraft = parseHexColor(rust.prDraft, if (rust.isDark) Color(0xFFBCC2CF) else Color(0xFF555E6B)),
            prDraftSurface = parseHexColor(rust.prDraftSurface, if (rust.isDark) Color(0xFF282C34) else Color(0xFFEFF1F5)),
            diffAddForeground = if (rust.isDark) statusOnline else Color(0xFF047857),
            diffAddSurface = if (rust.isDark) prOpenSurface else Color(0xFFECFDF5),
            diffRemoveForeground = if (rust.isDark) danger else Color(0xFFB91C1C),
            diffRemoveSurface = if (rust.isDark) Color(0xFF30181A) else Color(0xFFFEF2F2),
            diffHunkForeground = if (rust.isDark) Color(0xFF83C1FF) else Color(0xFF0169CC),
            diffHunkSurface = if (rust.isDark) Color(0xFF192433) else Color(0xFFEFF6FF),
            terminalCanvas = parseHexColor(rust.terminalBackground, if (rust.isDark) Color(0xFF101114) else Color(0xFFF5F6F8)),
            terminalForeground = parseHexColor(rust.terminalForeground, if (rust.isDark) Color(0xFFF1F2F5) else Color(0xFF15171B)),
            terminalMuted = parseHexColor(rust.terminalMuted, if (rust.isDark) Color(0xFF9BA3B3) else Color(0xFF555E6B)),
        )
    }

    private fun parseHexColor(raw: String, fallback: Color): Color {
        val trimmed = raw.trim()
        val hex = trimmed.removePrefix("#")
        if (hex.length != 6) return fallback
        val rgb = hex.toLongOrNull(16) ?: return fallback
        return Color((0xFF000000L or rgb).toInt())
    }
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
    val activeLocale = rememberActiveThemeLocale()
    val typography = remember(activeLocale) { GoatTokens.typographyForLocale(activeLocale) }
    val typeScale = remember(activeLocale) { GoatType.scaleForLocale(activeLocale) }
    CompositionLocalProvider(
        LocalGoatColors provides tokens,
        LocalGoatType provides typeScale,
    ) {
        MaterialTheme(
            colorScheme = tokens.toMaterialColorScheme(),
            typography = typography,
            content = content,
        )
    }
}
