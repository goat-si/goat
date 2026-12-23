package si.goat.mobile.features.bots.tab

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.layout.size
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.drawscope.scale
import androidx.compose.ui.graphics.drawscope.translate
import androidx.compose.ui.unit.Dp
import si.goat.mobile.designsystem.theme.GoatTheme

internal data class BotArtPath(val data: String, val color: Color, val strokeWidth: Float? = null)
internal data class BotAvatarArt(val left: Float, val top: Float, val width: Float, val height: Float,
    val scale: Float, val paths: List<BotArtPath>)

private fun composePath(ops: List<RosterPathOp>) = Path().apply {
    ops.forEach { when (it) {
        is RosterPathOp.Move -> moveTo(it.x.toFloat(), it.y.toFloat())
        is RosterPathOp.Line -> lineTo(it.x.toFloat(), it.y.toFloat())
        is RosterPathOp.Cubic -> cubicTo(it.x1.toFloat(), it.y1.toFloat(), it.x2.toFloat(), it.y2.toFloat(), it.x.toFloat(), it.y.toFloat())
        is RosterPathOp.Quad -> quadraticTo(it.x1.toFloat(), it.y1.toFloat(), it.x.toFloat(), it.y.toFloat())
        RosterPathOp.Close -> close()
    } }
}

/**
 * The plain still drawing, for a build without the shared face library. [BotDrawnFace] draws every face otherwise.
 * RN MobileBotRosterNativeView.tsx:70-109; native RosterAvatarView.kt:127-181.
 */
@Composable
internal fun BotAvatar(art: BotAvatarArt, size: Dp, needsYou: Boolean, modifier: Modifier = Modifier) {
    val colors = GoatTheme.colors
    val paths = remember(art) { art.paths.map { composePath(requireNotNull(RosterSvgPath.parse(it.data))) to it } }
    Canvas(modifier.size(size)) {
        val side = this.size.width * art.scale
        val dx = (this.size.width - side) / 2f
        val dy = (this.size.height - side) / 2f
        translate(dx, dy) {
            scale(side / art.width, side / art.height, Offset.Zero) {
                translate(-art.left, -art.top) { paths.forEach { (path, item) ->
                    val width = item.strokeWidth
                    if (width == null) drawPath(path, item.color)
                    else drawPath(path, item.color, style = Stroke(width, cap = StrokeCap.Round, join = StrokeJoin.Round))
                } }
            }
        }
        if (needsYou) {
            val bounds = paths.first().first.getBounds()
            val corner = Offset(dx + (bounds.right - art.left) * side / art.width, dy + (bounds.top - art.top) * side / art.height)
            needsYouDot(size, colors.attention, colors.screen, corner)
        }
    }
}

/** RN BotsTabScreen.tsx:178-195 anchors the badge to the visible face: its top right [corner]. */
internal fun DrawScope.needsYouDot(size: Dp, color: Color, ring: Color, corner: Offset) {
    val radius = if (size.value >= 66) 6f * density else 5f * density
    val center = Offset(corner.x - radius + 2 * density, corner.y + radius - 2 * density)
    drawCircle(ring, radius, center)
    drawCircle(color, (radius - 2 * density).coerceAtLeast(0f), center)
}
