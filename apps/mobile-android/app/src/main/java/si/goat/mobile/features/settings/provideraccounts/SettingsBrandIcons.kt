package si.goat.mobile.features.settings.provideraccounts

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Extension
import androidx.compose.material3.Icon
import androidx.compose.material3.Surface
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.settings.SettingsChannelPlatform

// Official brand marks (RN MobileBotSvgChips.tsx & MobileConnectorBrandChip.tsx).
private val SlackBlue = Color(0xFF36C5F0)
private val SlackGreen = Color(0xFF2EB67D)
private val SlackYellow = Color(0xFFECB22E)
private val SlackRed = Color(0xFFE01E5A)
private val DiscordBlurple = Color(0xFF5865F2)
private val TelegramBlue = Color(0xFF26A5E4)

/** Colored or monochrome channel platform logo matching RN MobileChannelPlatformLogo. */
@Composable
internal fun ChannelPlatformBrandIcon(
    platform: SettingsChannelPlatform,
    modifier: Modifier = Modifier,
    size: Dp = 22.dp,
    monochromeTint: Color? = null,
) {
    when (platform) {
        SettingsChannelPlatform.SLACK -> SlackMark(modifier.size(size), monochromeTint)
        SettingsChannelPlatform.DISCORD -> DiscordMark(modifier.size(size), monochromeTint)
        SettingsChannelPlatform.TELEGRAM -> TelegramMark(modifier.size(size), monochromeTint)
    }
}

/** 32x32 rounded-square bordered icon chip matching RN MobileConnectorBrandChip. */
@Composable
internal fun ConnectorBrandChip(
    brandId: String,
    modifier: Modifier = Modifier,
    size: Dp = 32.dp,
) {
    val colors = GoatTheme.colors
    val normalized = brandId.trim().lowercase()
    val iconSize = if (size >= 30.dp) 18.dp else 14.dp
    val chipShape = RoundedCornerShape(8.dp)
    Surface(
        color = colors.card,
        shape = chipShape,
        modifier = modifier
            .size(size)
            .border(1.dp, colors.border, chipShape),
    ) {
        Box(contentAlignment = Alignment.Center) {
            when {
                normalized.contains("github") -> GitHubMark(Modifier.size(iconSize), colors.foreground)
                normalized.contains("slack") -> SlackMark(Modifier.size(iconSize), colors.foreground)
                normalized.contains("discord") -> DiscordMark(Modifier.size(iconSize), colors.foreground)
                normalized.contains("telegram") -> TelegramMark(Modifier.size(iconSize), colors.foreground)
                else -> Icon(
                    imageVector = Icons.Outlined.Extension,
                    contentDescription = null,
                    tint = colors.foreground,
                    modifier = Modifier.size(iconSize),
                )
            }
        }
    }
}

@Composable
private fun SlackMark(modifier: Modifier, monochromeTint: Color?) {
    val cBlue = monochromeTint ?: SlackBlue
    val cGreen = monochromeTint ?: SlackGreen
    val cYellow = monochromeTint ?: SlackYellow
    val cRed = monochromeTint ?: SlackRed
    Canvas(modifier) {
        val u = size.minDimension / 24f
        val r = CornerRadius(2.2f * u, 2.2f * u)
        // Top-left blue horizontal bar + dot
        drawRoundRect(cBlue, Offset(3f * u, 9.2f * u), Size(7.5f * u, 3.6f * u), r)
        drawCircle(cBlue, 1.8f * u, Offset(8.7f * u, 5.2f * u))
        // Top-right green vertical bar + dot
        drawRoundRect(cGreen, Offset(11.2f * u, 3f * u), Size(3.6f * u, 7.5f * u), r)
        drawCircle(cGreen, 1.8f * u, Offset(18.8f * u, 8.7f * u))
        // Bottom-right yellow horizontal bar + dot
        drawRoundRect(cYellow, Offset(13.5f * u, 11.2f * u), Size(7.5f * u, 3.6f * u), r)
        drawCircle(cYellow, 1.8f * u, Offset(15.3f * u, 18.8f * u))
        // Bottom-left red vertical bar + dot
        drawRoundRect(cRed, Offset(9.2f * u, 13.5f * u), Size(3.6f * u, 7.5f * u), r)
        drawCircle(cRed, 1.8f * u, Offset(5.2f * u, 15.3f * u))
    }
}

@Composable
private fun DiscordMark(modifier: Modifier, monochromeTint: Color?) {
    val fill = monochromeTint ?: DiscordBlurple
    val eyeColor = if (monochromeTint != null) GoatTheme.colors.card else Color.White
    Canvas(modifier) {
        val w = size.width
        val h = size.height
        val path = Path().apply {
            moveTo(w * 0.28f, h * 0.22f)
            quadraticTo(w * 0.50f, h * 0.16f, w * 0.72f, h * 0.22f)
            lineTo(w * 0.84f, h * 0.30f)
            quadraticTo(w * 0.94f, h * 0.52f, w * 0.86f, h * 0.76f)
            lineTo(w * 0.71f, h * 0.83f)
            lineTo(w * 0.65f, h * 0.74f)
            quadraticTo(w * 0.50f, h * 0.78f, w * 0.35f, h * 0.74f)
            lineTo(w * 0.29f, h * 0.83f)
            lineTo(w * 0.14f, h * 0.76f)
            quadraticTo(w * 0.06f, h * 0.52f, w * 0.16f, h * 0.30f)
            close()
        }
        drawPath(path, color = fill)
        drawCircle(eyeColor, radius = w * 0.085f, center = Offset(w * 0.37f, h * 0.53f))
        drawCircle(eyeColor, radius = w * 0.085f, center = Offset(w * 0.63f, h * 0.53f))
    }
}

@Composable
private fun TelegramMark(modifier: Modifier, monochromeTint: Color?) {
    val fg = monochromeTint ?: Color.White
    Canvas(modifier) {
        val w = size.width
        val h = size.height
        if (monochromeTint == null) {
            drawCircle(TelegramBlue, radius = size.minDimension / 2f)
            val plane = Path().apply {
                moveTo(w * 0.76f, h * 0.27f)
                lineTo(w * 0.19f, h * 0.49f)
                lineTo(w * 0.38f, h * 0.56f)
                lineTo(w * 0.45f, h * 0.74f)
                lineTo(w * 0.54f, h * 0.62f)
                lineTo(w * 0.67f, h * 0.72f)
                close()
            }
            drawPath(plane, color = fg)
        } else {
            val outline = Path().apply {
                moveTo(w * 0.86f, h * 0.16f)
                lineTo(w * 0.14f, h * 0.46f)
                lineTo(w * 0.42f, h * 0.56f)
                lineTo(w * 0.72f, h * 0.82f)
                close()
            }
            drawPath(
                outline,
                color = fg,
                style = Stroke(width = w * 0.09f, cap = StrokeCap.Round, join = StrokeJoin.Round),
            )
            drawLine(
                color = fg,
                start = Offset(w * 0.84f, h * 0.18f),
                end = Offset(w * 0.42f, h * 0.56f),
                strokeWidth = w * 0.085f,
                cap = StrokeCap.Round,
            )
        }
    }
}

@Composable
private fun GitHubMark(modifier: Modifier, tint: Color) {
    val inner = GoatTheme.colors.card
    Canvas(modifier) {
        val w = size.width
        val h = size.height
        // Outer circle silhouette with inner cat head cutout matching GitHub octocat mark
        drawCircle(tint, radius = size.minDimension * 0.46f)
        val cat = Path().apply {
            moveTo(w * 0.34f, h * 0.78f)
            lineTo(w * 0.34f, h * 0.66f)
            quadraticTo(w * 0.24f, h * 0.62f, w * 0.25f, h * 0.48f)
            quadraticTo(w * 0.25f, h * 0.40f, w * 0.30f, h * 0.36f)
            lineTo(w * 0.31f, h * 0.26f)
            lineTo(w * 0.40f, h * 0.32f)
            quadraticTo(w * 0.50f, h * 0.30f, w * 0.60f, h * 0.32f)
            lineTo(w * 0.69f, h * 0.26f)
            lineTo(w * 0.70f, h * 0.36f)
            quadraticTo(w * 0.75f, h * 0.40f, w * 0.75f, h * 0.48f)
            quadraticTo(w * 0.76f, h * 0.62f, w * 0.66f, h * 0.66f)
            lineTo(w * 0.66f, h * 0.78f)
            close()
        }
        drawPath(cat, color = inner)
    }
}
