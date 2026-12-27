package si.goat.mobile.features.voice

import android.content.Context
import android.content.Intent
import android.net.Uri
import android.provider.Settings
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

internal val VoiceMeterHeight = 26.dp
internal const val VoiceWaveformMaxBars = 28
internal val VoiceWaveformBarWidth = 2.5.dp
internal val VoiceWaveformBarGap = 3.dp
internal val VoiceWaveformMinBarHeight = 2.dp
internal val VoiceControlVisualSize = 34.dp

internal val VoiceCaptionStyle = TextStyle(
    fontFamily = FontFamily.SansSerif,
    fontWeight = FontWeight.Normal,
    fontSize = 13.sp,
    lineHeight = 17.sp,
)

internal val VoiceBadgeStyle = TextStyle(
    fontFamily = FontFamily.SansSerif,
    fontWeight = FontWeight.SemiBold,
    fontSize = 12.sp,
    lineHeight = 15.sp,
)

internal val VoicePillStyle = TextStyle(
    fontFamily = FontFamily.SansSerif,
    fontWeight = FontWeight.Medium,
    fontSize = 13.sp,
    lineHeight = 17.sp,
)

internal enum class VoiceButtonVariant {
    PLAIN,
    SUBTLE,
    PRIMARY,
}

@Composable
internal fun FlatTonalActionButton(
    title: String,
    onClick: () -> Unit,
    contentDescription: String? = null,
) {
    val colors = GoatTheme.colors
    Box(
        modifier = Modifier
            .heightIn(min = GoatTokens.MinTouchTarget)
            .widthIn(min = GoatTokens.MinTouchTarget)
            .semantics {
                if (contentDescription != null) {
                    this.contentDescription = contentDescription
                }
            }
            .clickable(role = Role.Button, onClick = onClick),
        contentAlignment = Alignment.Center,
    ) {
        Box(
            modifier = Modifier
                .height(VoiceControlVisualSize)
                .clip(CircleShape)
                .background(colors.groupedCard)
                .padding(horizontal = 12.dp),
            contentAlignment = Alignment.Center,
        ) {
            Text(
                text = title,
                style = VoicePillStyle,
                color = colors.foreground,
                maxLines = 1,
                softWrap = false,
            )
        }
    }
}

@Composable
internal fun VoiceIconButton(
    onClick: () -> Unit,
    icon: ImageVector,
    contentDescription: String,
    variant: VoiceButtonVariant,
    enabled: Boolean = true,
    visualSize: Dp = VoiceControlVisualSize,
    iconSizeOverride: Dp? = null,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val alpha = if (enabled) 1f else 0.38f
    val iconTint = when (variant) {
        VoiceButtonVariant.PRIMARY -> colors.onPrimary
        VoiceButtonVariant.SUBTLE, VoiceButtonVariant.PLAIN -> colors.foreground
    }
    val iconSize = iconSizeOverride ?: if (variant == VoiceButtonVariant.PRIMARY) 16.dp else 18.dp
    IconButton(
        onClick = onClick,
        enabled = enabled,
        modifier = modifier.size(GoatTokens.MinTouchTarget),
    ) {
        Box(
            modifier = when (variant) {
                VoiceButtonVariant.PLAIN -> Modifier.size(visualSize)
                VoiceButtonVariant.SUBTLE -> Modifier
                    .size(visualSize)
                    .clip(CircleShape)
                    .background(colors.groupedCard.copy(alpha = alpha))
                VoiceButtonVariant.PRIMARY -> Modifier
                    .size(visualSize)
                    .clip(CircleShape)
                    .background(colors.primary.copy(alpha = alpha))
            },
            contentAlignment = Alignment.Center,
        ) {
            Icon(
                imageVector = icon,
                contentDescription = contentDescription,
                tint = iconTint.copy(alpha = alpha),
                modifier = Modifier.size(iconSize),
            )
        }
    }
}

@Composable
internal fun VoiceLevelMeter(
    level: Double,
    modifier: Modifier = Modifier,
    maxBars: Int = VoiceWaveformMaxBars,
    meterHeight: Dp = VoiceMeterHeight,
    barWidthDp: Dp = VoiceWaveformBarWidth,
    barGapDp: Dp = VoiceWaveformBarGap,
) {
    val color = GoatTheme.colors.foreground
    var samples by remember { mutableStateOf(FloatArray(VOICE_WAVEFORM_SAMPLES)) }
    LaunchedEffect(level) {
        val next = FloatArray(VOICE_WAVEFORM_SAMPLES)
        samples.copyInto(next, destinationOffset = 0, startIndex = 1, endIndex = samples.size)
        next[next.lastIndex] = level.toFloat().coerceIn(0f, 1f)
        samples = next
    }
    Canvas(
        modifier
            .fillMaxWidth()
            .height(meterHeight)
            .clearAndSetSemantics { },
    ) {
        val barWidth = barWidthDp.toPx()
        val gap = barGapDp.toPx()
        val minHeight = VoiceWaveformMinBarHeight.toPx()
        val visibleCount = ((size.width + gap) / (barWidth + gap))
            .toInt()
            .coerceIn(1, maxBars)
        val totalWidth = visibleCount * barWidth + (visibleCount - 1) * gap
        val startX = ((size.width - totalWidth) / 2f).coerceAtLeast(0f)
        val startIndex = samples.size - visibleCount
        for (i in 0 until visibleCount) {
            val sample = samples[startIndex + i]
            val barHeight = minHeight + sample * (size.height - minHeight)
            val left = startX + i * (barWidth + gap)
            drawRoundRect(
                color = color.copy(alpha = 0.22f + sample * 0.78f),
                topLeft = Offset(left, (size.height - barHeight) / 2f),
                size = Size(barWidth, barHeight),
                cornerRadius = CornerRadius(barWidth / 2f, barWidth / 2f),
            )
        }
    }
}

internal fun openApplicationDetailsSettings(context: Context) {
    val intent = Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS).apply {
        data = Uri.fromParts("package", context.packageName, null)
        addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
    }
    runCatching { context.startActivity(intent) }
}
