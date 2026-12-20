package si.goat.mobile.features.pullrequests.ui

import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.lerp
import kotlin.math.max
import kotlin.math.min
import kotlin.math.pow
import si.goat.mobile.features.pullrequests.data.PullRequestStateTone
import si.goat.mobile.ui.theme.GoatColorTokens

internal const val WCAG_AA_TEXT_CONTRAST: Double = 4.5

/** Opaque foreground + background pair guaranteed to meet WCAG 2.2 AA (>= 4.5:1) across all 12 palettes. */
internal data class PullRequestBadgeColors(
    val foreground: Color,
    val background: Color,
    val dot: Color? = null,
)

/** WCAG 2.x relative luminance for an sRGB [Color]. */
internal fun relativeLuminance(color: Color): Double {
    fun linear(channel: Float): Double {
        val c = channel.toDouble().coerceIn(0.0, 1.0)
        return if (c <= 0.04045) c / 12.92 else ((c + 0.055) / 1.055).pow(2.4)
    }
    return 0.2126 * linear(color.red) + 0.7152 * linear(color.green) + 0.0722 * linear(color.blue)
}

/** WCAG 2.x contrast ratio between two opaque colors (returns 1.0..21.0). */
internal fun contrastRatio(foreground: Color, background: Color): Double {
    val l1 = relativeLuminance(foreground)
    val l2 = relativeLuminance(background)
    val lighter = max(l1, l2)
    val darker = min(l1, l2)
    return (lighter + 0.05) / (darker + 0.05)
}

/** Alpha-composites [foreground] over opaque [background], returning an opaque [Color]. */
internal fun compositeOver(foreground: Color, background: Color): Color {
    val a = foreground.alpha.coerceIn(0f, 1f)
    val inv = 1f - a
    return Color(
        red = (foreground.red * a + background.red * inv).coerceIn(0f, 1f),
        green = (foreground.green * a + background.green * inv).coerceIn(0f, 1f),
        blue = (foreground.blue * a + background.blue * inv).coerceIn(0f, 1f),
        alpha = 1f,
    )
}

/**
 * Adjusts [candidate] toward the high-contrast target ([Color.White] in dark mode, [fallback] ink in light
 * mode) by the smallest step needed so `contrastRatio(result, background) >= minRatio`.
 */
internal fun ensureWcagAaForeground(
    candidate: Color,
    background: Color,
    isDark: Boolean,
    fallback: Color,
    minRatio: Double = WCAG_AA_TEXT_CONTRAST,
): Color {
    val opaqueCandidate = candidate.copy(alpha = 1f)
    if (contrastRatio(opaqueCandidate, background) >= minRatio) return opaqueCandidate
    val target = if (isDark) Color(0xFFF8FAFC) else fallback.copy(alpha = 1f)
    var lo = 0f
    var hi = 1f
    var best = target
    repeat(12) {
        val mid = (lo + hi) * 0.5f
        val blended = lerp(opaqueCandidate, target, mid)
        if (contrastRatio(blended, background) >= minRatio) {
            best = blended
            hi = mid
        } else {
            lo = mid
        }
    }
    return if (contrastRatio(best, background) >= minRatio) best else fallback.copy(alpha = 1f)
}

/**
 * Resolves PR state badge (Open, Merged, Closed, Draft) foreground/background colors using an opaque
 * palette-anchored base (`screen` in dark mode to avoid grouped-card luminance lift; `card` in light mode
 * to prevent light-floor contrast collapse) and enforces WCAG 2.2 AA (>= 4.5:1) across all 6 dark & 6 light
 * Recessed Precision palettes.
 */
internal fun pullRequestStateBadgeColors(
    colors: GoatColorTokens,
    tone: PullRequestStateTone,
): PullRequestBadgeColors {
    val (rawFg, tintAlpha) = when (tone) {
        PullRequestStateTone.OPEN -> colors.prOpen to (if (colors.isDark) 0.14f else 0.10f)
        PullRequestStateTone.MERGED -> colors.prMerged to (if (colors.isDark) 0.14f else 0.10f)
        PullRequestStateTone.CLOSED -> colors.prClosed to (if (colors.isDark) 0.14f else 0.10f)
        PullRequestStateTone.DRAFT -> (if (colors.isDark) colors.foregroundMuted else colors.prDraft) to
            (if (colors.isDark) 0.12f else 0.10f)
    }
    val base = if (colors.isDark) colors.screen else colors.card
    val background = compositeOver(rawFg.copy(alpha = tintAlpha), base)
    val foreground = ensureWcagAaForeground(
        candidate = rawFg,
        background = background,
        isDark = colors.isDark,
        fallback = colors.foreground,
    )
    return PullRequestBadgeColors(foreground = foreground, background = background)
}

/**
 * Resolves PR label chip colors for arbitrary 24-bit GitHub/GitLab label colors while guaranteeing
 * >= 4.5:1 text contrast on all 6 dark and 6 light palettes.
 */
internal fun pullRequestLabelBadgeColors(
    colors: GoatColorTokens,
    labelColor: Color?,
): PullRequestBadgeColors {
    val base = if (colors.isDark) colors.screen else colors.card
    val background = if (labelColor != null) {
        compositeOver(labelColor.copy(alpha = if (colors.isDark) 0.14f else 0.12f), base)
    } else {
        colors.groupedCard
    }
    val preferredInk = colors.foregroundMuted
    val foreground = ensureWcagAaForeground(
        candidate = preferredInk,
        background = background,
        isDark = colors.isDark,
        fallback = colors.foreground,
    )
    val dot = labelColor?.let {
        if (contrastRatio(it.copy(alpha = 1f), background) >= 3.0) {
            it.copy(alpha = 1f)
        } else {
            ensureWcagAaForeground(it, background, colors.isDark, colors.foreground, minRatio = 3.0)
        }
    }
    return PullRequestBadgeColors(foreground = foreground, background = background, dot = dot)
}

/**
 * Resolves PR reaction pill colors (reacted vs idle) with opaque recessed tinting and >= 4.5:1 text contrast.
 */
internal fun pullRequestReactionBadgeColors(
    colors: GoatColorTokens,
    reacted: Boolean,
): PullRequestBadgeColors {
    val base = if (colors.isDark) colors.screen else colors.card
    val background = if (reacted) {
        compositeOver(colors.focus.copy(alpha = if (colors.isDark) 0.16f else 0.12f), base)
    } else {
        colors.groupedCard
    }
    val preferredInk = if (reacted) colors.foreground else colors.foregroundMuted
    val foreground = ensureWcagAaForeground(
        candidate = preferredInk,
        background = background,
        isDark = colors.isDark,
        fallback = colors.foreground,
    )
    return PullRequestBadgeColors(foreground = foreground, background = background)
}
