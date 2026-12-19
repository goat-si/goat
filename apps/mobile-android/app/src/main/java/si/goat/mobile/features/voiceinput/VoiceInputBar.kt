package si.goat.mobile.features.voiceinput

import android.content.Context
import android.content.Intent
import android.net.Uri
import android.provider.Settings
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.ErrorOutline
import androidx.compose.material.icons.rounded.Mic
import androidx.compose.material.icons.rounded.MicOff
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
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
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

private val VoiceMeterHeight = 26.dp
private const val VoiceWaveformMaxBars = 28
private val VoiceWaveformBarWidth = 2.5.dp
private val VoiceWaveformBarGap = 3.dp
private val VoiceWaveformMinBarHeight = 2.dp
private val VoiceControlVisualSize = 34.dp

private val VoiceCaptionStyle = TextStyle(
    fontFamily = FontFamily.SansSerif,
    fontWeight = FontWeight.Normal,
    fontSize = 13.sp,
    lineHeight = 17.sp,
)

private val VoiceBadgeStyle = TextStyle(
    fontFamily = FontFamily.SansSerif,
    fontWeight = FontWeight.SemiBold,
    fontSize = 12.sp,
    lineHeight = 15.sp,
)

private val VoicePillStyle = TextStyle(
    fontFamily = FontFamily.SansSerif,
    fontWeight = FontWeight.Medium,
    fontSize = 13.sp,
    lineHeight = 17.sp,
)

private enum class VoiceButtonVariant {
    PLAIN,
    SUBTLE,
    PRIMARY,
}

/**
 * Recessed Precision monochrome voice dictation bar aligned with iOS `VoiceInputBarView.swift`
 * and RN `ComposerDictationControl.tsx`.
 *
 * Labels follow ComposerDictationControl.tsx: mic "Start dictation", or
 * "Open microphone settings" when the error action is SETTINGS (cancel, then
 * ACTION_APPLICATION_DETAILS_SETTINGS). Cancel is "Cancel dictation".
 * Confirm is "Finish dictation" when it can commit, otherwise the status label.
 */
@Composable
fun VoiceInputBar(
    viewModel: VoiceInputViewModel,
    onSend: (() -> Unit)?,
    modifier: Modifier = Modifier,
) {
    val state by viewModel.state.collectAsState()
    val presentation = voicePresentation(state)
    val colors = GoatTheme.colors
    val context = LocalContext.current
    val lifecycleOwner = LocalLifecycleOwner.current

    DisposableEffect(lifecycleOwner, viewModel) {
        val observer = LifecycleEventObserver { _, event ->
            if (event == Lifecycle.Event.ON_STOP) {
                viewModel.onAppBackground()
            }
        }
        lifecycleOwner.lifecycle.addObserver(observer)
        onDispose { lifecycleOwner.lifecycle.removeObserver(observer) }
    }

    Surface(
        modifier = modifier.fillMaxWidth(),
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
    ) {
        Box(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = GoatTokens.MinTouchTarget)
                .padding(horizontal = 10.dp, vertical = 6.dp),
            contentAlignment = Alignment.CenterStart,
        ) {
            when (state.phase) {
                VoicePhase.IDLE -> IdleVoiceRow(
                    showSend = presentation.showSend && onSend != null,
                    onSend = onSend,
                    onStart = viewModel::start,
                )
                VoicePhase.PREPARING -> ActiveStatusVoiceRow(
                    label = presentation.status ?: "Preparing",
                    confirmLabel = presentation.status ?: "Preparing voice input",
                    onCancel = viewModel::cancel,
                    onConfirm = viewModel::stopAndCommit,
                )
                VoicePhase.RECORDING -> RecordingVoiceRow(
                    state = state,
                    presentation = presentation,
                    onCancel = viewModel::cancel,
                    onConfirm = viewModel::stopAndCommit,
                )
                VoicePhase.TRANSCRIBING -> ActiveStatusVoiceRow(
                    label = presentation.status ?: "Transcribing",
                    confirmLabel = presentation.status ?: "Preparing voice input",
                    onCancel = viewModel::cancel,
                    onConfirm = viewModel::stopAndCommit,
                )
                VoicePhase.ERROR -> ErrorVoiceRow(
                    state = state,
                    presentation = presentation,
                    showSend = presentation.showSend && onSend != null,
                    onSend = onSend,
                    onRetry = viewModel::start,
                    onOpenSettings = {
                        viewModel.cancel()
                        openApplicationDetailsSettings(context)
                    },
                    onDismiss = viewModel::cancel,
                )
            }
        }
    }
}

@Composable
private fun IdleVoiceRow(
    showSend: Boolean,
    onSend: (() -> Unit)?,
    onStart: () -> Unit,
) {
    val colors = GoatTheme.colors
    Row(
        modifier = Modifier.fillMaxWidth(),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Text(
            text = "Dictate into composer",
            style = VoiceCaptionStyle,
            color = colors.foregroundMuted,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier
                .weight(1f)
                .padding(start = 4.dp),
        )
        if (showSend && onSend != null) {
            FlatTonalActionButton(
                title = "Send",
                onClick = onSend,
            )
        }
        VoiceIconButton(
            onClick = onStart,
            icon = Icons.Rounded.Mic,
            contentDescription = "Start dictation",
            variant = VoiceButtonVariant.PRIMARY,
        )
    }
}

@Composable
private fun RecordingVoiceRow(
    state: VoiceInputState,
    presentation: VoicePresentation,
    onCancel: () -> Unit,
    onConfirm: () -> Unit,
) {
    val colors = GoatTheme.colors
    val destination = voiceDestinationLabel(state.location)
    val statusDescription = presentation.status
    Row(
        modifier = Modifier.fillMaxWidth(),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        VoiceIconButton(
            onClick = onCancel,
            icon = Icons.Rounded.Close,
            contentDescription = "Cancel dictation",
            variant = VoiceButtonVariant.PLAIN,
        )
        VoiceLevelMeter(
            level = state.level,
            modifier = Modifier.weight(1f),
        )
        Column(
            horizontalAlignment = Alignment.End,
            verticalArrangement = Arrangement.spacedBy(1.dp),
            modifier = Modifier
                .widthIn(max = 120.dp)
                .semantics(mergeDescendants = true) {
                    if (statusDescription != null) {
                        contentDescription = statusDescription
                    }
                },
        ) {
            Text(
                text = formatVoiceRecordingTime(state.elapsedSeconds),
                style = VoiceCaptionStyle.copy(fontFeatureSettings = GoatTokens.TabularFontFeature),
                color = colors.foreground,
                maxLines = 1,
                softWrap = false,
            )
            if (destination != null) {
                Text(
                    text = destination,
                    style = VoiceBadgeStyle,
                    color = colors.foregroundMuted,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }
        VoiceIconButton(
            onClick = onConfirm,
            icon = Icons.Rounded.Check,
            contentDescription = if (presentation.confirmEnabled) {
                "Finish dictation"
            } else {
                presentation.status ?: "Preparing voice input"
            },
            variant = VoiceButtonVariant.PRIMARY,
            enabled = presentation.confirmEnabled,
        )
    }
}

@Composable
private fun ActiveStatusVoiceRow(
    label: String,
    confirmLabel: String,
    onCancel: () -> Unit,
    onConfirm: () -> Unit,
) {
    val colors = GoatTheme.colors
    Row(
        modifier = Modifier.fillMaxWidth(),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        VoiceIconButton(
            onClick = onCancel,
            icon = Icons.Rounded.Close,
            contentDescription = "Cancel dictation",
            variant = VoiceButtonVariant.PLAIN,
        )
        Row(
            modifier = Modifier.weight(1f),
            horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.CenterHorizontally),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            CircularProgressIndicator(
                modifier = Modifier.size(16.dp),
                strokeWidth = 2.dp,
                color = colors.primary,
            )
            Text(
                text = label,
                style = VoiceCaptionStyle,
                color = colors.foregroundMuted,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
            )
        }
        VoiceIconButton(
            onClick = onConfirm,
            icon = Icons.Rounded.Check,
            contentDescription = confirmLabel,
            variant = VoiceButtonVariant.SUBTLE,
            enabled = false,
        )
    }
}

@Composable
private fun ErrorVoiceRow(
    state: VoiceInputState,
    presentation: VoicePresentation,
    showSend: Boolean,
    onSend: (() -> Unit)?,
    onRetry: () -> Unit,
    onOpenSettings: () -> Unit,
    onDismiss: () -> Unit,
) {
    val colors = GoatTheme.colors
    val openSettings = state.errorAction == VoiceErrorAction.SETTINGS
    Row(
        modifier = Modifier.fillMaxWidth(),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        Icon(
            imageVector = if (openSettings) Icons.Rounded.MicOff else Icons.Rounded.ErrorOutline,
            contentDescription = null,
            tint = if (openSettings) colors.warning else colors.danger,
            modifier = Modifier
                .padding(start = 4.dp)
                .size(18.dp),
        )
        if (openSettings) {
            Column(
                modifier = Modifier.weight(1f),
                verticalArrangement = Arrangement.spacedBy(2.dp),
            ) {
                Text(
                    text = "Microphone access",
                    style = VoicePillStyle,
                    color = colors.foreground,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                Text(
                    text = presentation.status ?: VoiceInputMessages.MIC_REQUIRED,
                    style = VoiceCaptionStyle,
                    color = colors.foregroundMuted,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
                )
            }
            FlatTonalActionButton(
                title = "Settings",
                contentDescription = "Open microphone settings",
                onClick = onOpenSettings,
            )
        } else {
            Text(
                text = presentation.status ?: "Could not complete voice input.",
                style = VoiceCaptionStyle,
                color = colors.danger,
                maxLines = 2,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier
                    .weight(1f)
                    .semantics { liveRegion = LiveRegionMode.Polite },
            )
            if (state.errorAction == VoiceErrorAction.RETRY) {
                FlatTonalActionButton(
                    title = "Retry",
                    contentDescription = "Start dictation",
                    onClick = onRetry,
                )
            } else if (presentation.showMic) {
                VoiceIconButton(
                    onClick = onRetry,
                    icon = Icons.Rounded.Mic,
                    contentDescription = "Start dictation",
                    variant = VoiceButtonVariant.SUBTLE,
                )
            }
        }
        if (showSend && onSend != null) {
            FlatTonalActionButton(
                title = "Send",
                onClick = onSend,
            )
        }
        VoiceIconButton(
            onClick = onDismiss,
            icon = Icons.Rounded.Close,
            contentDescription = "Dismiss voice input error",
            variant = VoiceButtonVariant.PLAIN,
        )
    }
}

@Composable
private fun FlatTonalActionButton(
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
private fun VoiceIconButton(
    onClick: () -> Unit,
    icon: ImageVector,
    contentDescription: String,
    variant: VoiceButtonVariant,
    enabled: Boolean = true,
) {
    val colors = GoatTheme.colors
    val alpha = if (enabled) 1f else 0.38f
    val iconTint = when (variant) {
        VoiceButtonVariant.PRIMARY -> colors.onPrimary
        VoiceButtonVariant.SUBTLE, VoiceButtonVariant.PLAIN -> colors.foreground
    }
    val iconSize = if (variant == VoiceButtonVariant.PRIMARY) 16.dp else 18.dp
    IconButton(
        onClick = onClick,
        enabled = enabled,
        modifier = Modifier.size(GoatTokens.MinTouchTarget),
    ) {
        Box(
            modifier = when (variant) {
                VoiceButtonVariant.PLAIN -> Modifier.size(VoiceControlVisualSize)
                VoiceButtonVariant.SUBTLE -> Modifier
                    .size(VoiceControlVisualSize)
                    .clip(CircleShape)
                    .background(colors.groupedCard.copy(alpha = alpha))
                VoiceButtonVariant.PRIMARY -> Modifier
                    .size(VoiceControlVisualSize)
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
private fun VoiceLevelMeter(level: Double, modifier: Modifier = Modifier) {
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
            .height(VoiceMeterHeight)
            .clearAndSetSemantics { },
    ) {
        val barWidth = VoiceWaveformBarWidth.toPx()
        val gap = VoiceWaveformBarGap.toPx()
        val minHeight = VoiceWaveformMinBarHeight.toPx()
        val visibleCount = ((size.width + gap) / (barWidth + gap))
            .toInt()
            .coerceIn(1, VoiceWaveformMaxBars)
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

private fun voiceDestinationLabel(location: VoiceLocation?): String? = when (location) {
    null -> null
    VoiceLocation.ThisDevice -> "on this device"
    is VoiceLocation.Remote -> {
        val trimmed = location.label.trim()
        if (trimmed.isEmpty()) "on remote host" else "on $trimmed"
    }
}

private fun openApplicationDetailsSettings(context: Context) {
    val intent = Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS).apply {
        data = Uri.fromParts("package", context.packageName, null)
        addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
    }
    context.startActivity(intent)
}
