package si.goat.mobile.designsystem.components

import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.requiredSize
import androidx.compose.foundation.layout.size
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.graphics.BlendMode
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Paint
import androidx.compose.ui.graphics.withSaveLayer
import androidx.compose.ui.platform.LocalLayoutDirection
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.LayoutDirection
import androidx.compose.ui.unit.dp

/** `#rrggbb` as a colour, or null for anything else. */
fun providerAccentColorOrNull(hex: String?): Color? =
    hex?.takeIf { it.length == 7 && it[0] == '#' }?.drop(1)?.toLongOrNull(16)?.let { Color(0xFF000000 or it) }

/**
 * A provider's mark with the account's colour as a dot in its lower end corner (PC `ProviderInstanceIcon`). The ring around the
 * dot is cut out of the mark, so it is right on any surface. Without an [accentHex] this is the plain mark; the
 * space it takes is the same either way.
 */
@Composable
fun GoatProviderInstanceBadgeGlyph(
    kind: GoatProviderKind,
    accentHex: String?,
    modifier: Modifier = Modifier,
    size: Dp = 16.dp,
    renderingMode: GoatGlyphRenderingMode = GoatGlyphRenderingMode.MONOCHROME,
    tint: Color = Color.Unspecified,
    contentDescription: String? = null,
) {
    val accent = remember(accentHex) { providerAccentColorOrNull(accentHex) }
    if (accent == null) {
        GoatProviderGlyph(kind, modifier, size, renderingMode, tint, contentDescription)
        return
    }
    val rtl = LocalLayoutDirection.current == LayoutDirection.Rtl
    val overhang = size * DOT_OVERHANG
    Box(modifier = modifier.size(size), contentAlignment = Alignment.Center) {
        Box(
            modifier = Modifier
                .requiredSize(size + overhang * 2)
                .drawWithContent {
                    val radius = size.toPx() * DOT_RADIUS
                    val ring = 1.5.dp.toPx()
                    val center = Offset(if (rtl) radius + ring else this.size.width - radius - ring, this.size.height - radius - ring)
                    // A layer of its own, so that the ring erases the mark and nothing behind it.
                    drawContext.canvas.withSaveLayer(Rect(Offset.Zero, this.size), Paint()) {
                        drawContent()
                        drawCircle(Color.Black, radius + ring, center, blendMode = BlendMode.Clear)
                    }
                    drawCircle(accent, radius, center)
                },
            contentAlignment = Alignment.Center,
        ) {
            GoatProviderGlyph(kind, Modifier, size, renderingMode, tint, contentDescription)
        }
    }
}

private const val DOT_RADIUS = 0.2f
private const val DOT_OVERHANG = 0.2f
