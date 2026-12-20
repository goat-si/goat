package si.goat.mobile.ui.components

import android.os.Build
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxScope
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.ClipOp
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Outline
import androidx.compose.ui.graphics.Paint
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.Shape
import androidx.compose.ui.graphics.drawOutline
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.drawscope.clipPath
import androidx.compose.ui.graphics.drawscope.drawIntoCanvas
import androidx.compose.ui.graphics.toArgb
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import si.goat.mobile.ui.theme.GoatColorTokens
import si.goat.mobile.ui.theme.GoatGlass
import si.goat.mobile.ui.theme.GoatLayout
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.glassBorder
import si.goat.mobile.ui.theme.glassTint

/**
 * A soft drop shadow drawn outside [shape] only (the inside stays clear so translucent fills do not
 * turn muddy), matching SwiftUI's `.shadow(color:radius:x:y:)`. API 28+ draws a real blurred
 * shadow layer; older devices fall back to Compose elevation.
 */
fun Modifier.goatDropShadow(
    shape: Shape,
    color: Color,
    radius: Dp,
    offsetY: Dp,
): Modifier = if (color.alpha <= 0f || radius <= 0.dp) {
    this
} else if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
    drawBehind { drawShadowOutside(shape, color, radius, offsetY) }
} else {
    shadow(elevation = radius / 2, shape = shape, ambientColor = color, spotColor = color)
}

private fun DrawScope.drawShadowOutside(shape: Shape, color: Color, radius: Dp, offsetY: Dp) {
    val outline = shape.createOutline(size, layoutDirection, this)
    val outlinePath = Path().apply { addOutline(outline) }
    clipPath(outlinePath, clipOp = ClipOp.Difference) {
        drawIntoCanvas { canvas ->
            val paint = Paint()
            paint.asFrameworkPaint().apply {
                isAntiAlias = true
                this.color = android.graphics.Color.TRANSPARENT
                setShadowLayer(radius.toPx(), 0f, offsetY.toPx(), color.toArgb())
            }
            canvas.drawOutline(outline, paint)
        }
    }
}

private fun Path.addOutline(outline: Outline) {
    when (outline) {
        is Outline.Rectangle -> addRect(outline.rect)
        is Outline.Rounded -> addRoundRect(outline.roundRect)
        is Outline.Generic -> addPath(outline.path, Offset.Zero)
    }
}

/**
 * Floating chrome surface: the iOS fallback glass (WorkspaceGlassChrome.swift:92-122) as a
 * translucent tint of the card colour, a hairline border, a thin top highlight and the L3 shadow.
 * Android draws no backdrop blur (no cheap backdrop blur exists for Compose content). In place of
 * the blur, a screen-colour underlay at [GoatGlass.UnderlayAlpha] sits under the iOS tint so muted
 * labels keep 4.5:1 and muted icons 3:1 over any content (ChromeContrastTest). Use for floating chrome only (dock, header circle
 * buttons, floating pills); lists and cards stay opaque.
 */
fun Modifier.goatFloatingSurface(
    colors: GoatColorTokens,
    shape: Shape,
    elevated: Boolean = true,
    shadowRadius: Dp = GoatGlass.ShadowRadius,
    shadowOffsetY: Dp = GoatGlass.ShadowOffsetY,
): Modifier {
    val shadowed = if (elevated) {
        goatDropShadow(
            shape = shape,
            color = Color.Black.copy(alpha = GoatGlass.shadowAlpha(colors.isDark)),
            radius = shadowRadius,
            offsetY = shadowOffsetY,
        )
    } else {
        this
    }
    return shadowed
        .clip(shape)
        .background(colors.screen.copy(alpha = GoatGlass.UnderlayAlpha), shape)
        .background(colors.glassTint, shape)
        .border(GoatLayout.BorderWidth, colors.glassBorder, shape)
        .goatGlassHighlight(colors, shape)
}

/** Thin specular rim, bright at the top and fading down (WorkspaceGlassChrome.swift:24-34, :109-114). */
fun Modifier.goatGlassHighlight(colors: GoatColorTokens, shape: Shape): Modifier = drawBehind {
    val inset = GoatLayout.BorderWidth.toPx()
    val width = GoatGlass.HighlightWidth.toPx()
    val brush = Brush.verticalGradient(
        listOf(
            Color.White.copy(alpha = GoatGlass.highlightTop(colors.isDark)),
            Color.White.copy(alpha = GoatGlass.highlightBottom(colors.isDark)),
        ),
    )
    val innerSize = size.copy(width = size.width - inset * 2, height = size.height - inset * 2)
    if (innerSize.width <= 0f || innerSize.height <= 0f) return@drawBehind
    val outline = shape.createOutline(innerSize, layoutDirection, this)
    drawContext.transform.translate(inset, inset)
    drawOutline(outline, brush, style = androidx.compose.ui.graphics.drawscope.Stroke(width))
    drawContext.transform.translate(-inset, -inset)
}

/** Stateless floating surface container; see [goatFloatingSurface]. */
@Composable
fun GoatFloatingSurface(
    modifier: Modifier = Modifier,
    shape: Shape = CircleShape,
    elevated: Boolean = true,
    content: @Composable BoxScope.() -> Unit,
) {
    Box(
        modifier = modifier.goatFloatingSurface(GoatTheme.colors, shape, elevated),
        content = content,
    )
}
