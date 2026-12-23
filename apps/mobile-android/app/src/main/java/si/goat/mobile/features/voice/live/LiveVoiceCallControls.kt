package si.goat.mobile.features.voice.live

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.VolumeOff
import androidx.compose.material.icons.automirrored.rounded.VolumeUp
import androidx.compose.material.icons.rounded.CallEnd
import androidx.compose.material.icons.rounded.GraphicEq
import androidx.compose.material.icons.rounded.Headset
import androidx.compose.material.icons.rounded.Keyboard
import androidx.compose.material.icons.rounded.Mic
import androidx.compose.material.icons.rounded.MicOff
import androidx.compose.material.icons.rounded.PanTool
import androidx.compose.material.icons.rounded.PhoneInTalk
import androidx.compose.material.icons.rounded.Refresh
import androidx.compose.material.icons.rounded.SpeakerPhone
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatRadius
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.voice.VoiceLevelMeter
import si.goat.mobile.features.voice.openApplicationDetailsSettings

@Composable
internal fun LiveVoiceSignalStrip(snapshot: LiveVoiceV2UiSnapshot) {
    val colors = GoatTheme.colors
    val strings = liveVoiceStrings()
    Surface(
        modifier = Modifier.fillMaxWidth(),
        shape = RoundedCornerShape(GoatRadius.SegmentedTrack),
        color = colors.groupedCard,
        border = BorderStroke(GoatLayout.HairlineWidth, colors.border),
    ) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Box(
                modifier = Modifier
                    .weight(1f)
                    .heightIn(min = 40.dp)
                    .padding(horizontal = 12.dp, vertical = 6.dp),
                contentAlignment = Alignment.Center,
            ) {
                when (snapshot.sessionState) {
                    LiveVoiceV2SessionState.CONNECTING,
                    LiveVoiceV2SessionState.RECONNECTING -> {
                        Row(
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                        ) {
                            CircularProgressIndicator(
                                modifier = Modifier.size(16.dp),
                                strokeWidth = 2.dp,
                                color = colors.foreground,
                            )
                            Text(
                                text = if (snapshot.sessionState == LiveVoiceV2SessionState.CONNECTING) {
                                    strings.negotiating
                                } else {
                                    strings.restoring
                                },
                                style = LiveVoiceV2OverlayTokens.SubtitleStyle,
                                color = colors.foregroundMuted,
                            )
                        }
                    }
                    LiveVoiceV2SessionState.LISTENING,
                    LiveVoiceV2SessionState.THINKING,
                    LiveVoiceV2SessionState.SPEAKING -> {
                        if (snapshot.isMuted) {
                            Row(
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(6.dp),
                            ) {
                                Icon(
                                    imageVector = Icons.Rounded.MicOff,
                                    contentDescription = null,
                                    tint = colors.foregroundMuted,
                                    modifier = Modifier.size(16.dp),
                                )
                                val muted = if (snapshot.headsetLost) stringResource(R.string.b22_voice_headset_lost) else strings.micMuted
                                Text(
                                    text = if (snapshot.isSpeakerMuted) "$muted \u00B7 ${strings.repliesOff}" else muted,
                                    style = LiveVoiceV2OverlayTokens.SubtitleStyle,
                                    color = colors.foregroundMuted,
                                )
                            }
                        } else if (snapshot.isSpeakerMuted) {
                            Column(horizontalAlignment = Alignment.CenterHorizontally) {
                                VoiceLevelMeter(level = snapshot.inputLevel.toDouble())
                                Text(strings.repliesOff, style = LiveVoiceV2OverlayTokens.SubtitleStyle, color = colors.foregroundMuted)
                            }
                        } else {
                            VoiceLevelMeter(level = snapshot.inputLevel.toDouble())
                        }
                    }
                    LiveVoiceV2SessionState.IDLE,
                    LiveVoiceV2SessionState.ERROR -> {
                        Row(
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(6.dp),
                        ) {
                            Icon(
                                imageVector = Icons.Rounded.GraphicEq,
                                contentDescription = null,
                                tint = colors.foregroundMuted,
                                modifier = Modifier.size(16.dp),
                            )
                            Text(
                                text = strings.tapStart,
                                style = LiveVoiceV2OverlayTokens.SubtitleStyle,
                                color = colors.foregroundMuted,
                            )
                        }
                    }
                }
            }
            val actions = snapshot.actions
            if (snapshot.isActive && actions != null) {
                snapshot.audioRoute?.let { route -> LiveVoiceRouteButton(route, actions::setSpeakerOn) }
                IconButton(onClick = actions::toggleSpeaker, modifier = Modifier.size(GoatTokens.MinTouchTarget)) {
                    Icon(
                        if (snapshot.isSpeakerMuted) Icons.AutoMirrored.Rounded.VolumeOff else Icons.AutoMirrored.Rounded.VolumeUp,
                        if (snapshot.isSpeakerMuted) strings.speakReplies else strings.silenceReplies,
                        tint = if (snapshot.isSpeakerMuted) colors.foregroundMuted else colors.foreground,
                        modifier = Modifier.size(18.dp),
                    )
                }
            }
        }
    }
}

/** Switches between the loudspeaker and the private output: the headset, or the earpiece without one. */
@Composable
private fun LiveVoiceRouteButton(route: LiveVoiceAudioRoute, onSpeaker: (Boolean) -> Unit) {
    val quietOutput = route.privateOutput ?: return
    val onSpeakerNow = route.output == LiveVoiceAudioOutput.SPEAKER
    IconButton(onClick = { onSpeaker(!onSpeakerNow) }, modifier = Modifier.size(GoatTokens.MinTouchTarget)) {
        Icon(
            imageVector = when (route.output) {
                LiveVoiceAudioOutput.SPEAKER -> Icons.Rounded.SpeakerPhone
                LiveVoiceAudioOutput.EARPIECE -> Icons.Rounded.PhoneInTalk
                LiveVoiceAudioOutput.HEADSET -> Icons.Rounded.Headset
            },
            contentDescription = stringResource(
                when {
                    !onSpeakerNow -> R.string.b22_voice_use_speaker
                    quietOutput == LiveVoiceAudioOutput.HEADSET -> R.string.b22_voice_use_headset
                    else -> R.string.b22_voice_use_earpiece
                },
            ),
            tint = GoatTheme.colors.foreground,
            modifier = Modifier.size(18.dp),
        )
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun LiveVoiceErrorCard(
    error: LiveVoiceV2Error,
    onRetry: () -> Unit,
) {
    val colors = GoatTheme.colors
    val context = LocalContext.current
    val micDenied = error.code == LiveV2ErrorCode.MIC_DENIED
    Surface(
        modifier = Modifier.fillMaxWidth(),
        shape = RoundedCornerShape(GoatRadius.SegmentedTrack),
        color = colors.dangerSurface,
        border = BorderStroke(GoatLayout.BorderWidth, colors.dangerBorder),
    ) {
        FlowRow(
            modifier = Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 10.dp),
            horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.End),
        ) {
            Text(
                text = if (error.needsWebRtc) stringResource(R.string.b25_voice_needs_webview) else liveVoiceStrings().error(error),
                style = LiveVoiceV2OverlayTokens.ErrorBodyStyle,
                color = colors.danger,
                modifier = (if (micDenied || error.needsWebRtc) Modifier.fillMaxWidth() else Modifier.weight(1f)).align(Alignment.CenterVertically),
            )
            // Android asks for the microphone only so often. After that, the switch is in the app's settings.
            if (micDenied) {
                OverlayPillButton(
                    label = stringResource(R.string.b22_voice_open_settings),
                    icon = null,
                    prominent = true,
                    onClick = { openApplicationDetailsSettings(context) },
                )
            }
            OverlayPillButton(
                label = liveVoiceStrings().retry,
                icon = Icons.Rounded.Refresh,
                prominent = false,
                onClick = onRetry,
            )
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun LiveVoiceControlBar(
    snapshot: LiveVoiceV2UiSnapshot,
    onStart: () -> Unit,
    onStop: () -> Unit,
    onToggleMute: () -> Unit,
    onBargeIn: () -> Unit,
    onType: (() -> Unit)? = null,
) {
    val strings = liveVoiceStrings()
    FlowRow(
        modifier = Modifier.fillMaxWidth(),
        horizontalArrangement = Arrangement.SpaceBetween,
    ) {
        if (snapshot.isActive) {
            OverlayPillButton(
                label = if (snapshot.isMuted) strings.unmute else strings.mute,
                icon = if (snapshot.isMuted) Icons.Rounded.MicOff else Icons.Rounded.Mic,
                prominent = false,
                onClick = onToggleMute,
            )

            if (snapshot.canBargeIn) {
                OverlayPillButton(
                    label = strings.interrupt,
                    icon = Icons.Rounded.PanTool,
                    prominent = false,
                    onClick = onBargeIn,
                )
            }

            if (onType != null) {
                OverlayPillButton(
                    label = stringResource(R.string.b22_voice_type),
                    icon = Icons.Rounded.Keyboard,
                    prominent = false,
                    onClick = onType,
                )
            }

            OverlayPillButton(
                label = strings.end,
                icon = Icons.Rounded.CallEnd,
                prominent = true,
                destructive = true,
                onClick = onStop,
            )
        } else {
            Spacer(modifier = Modifier.width(1.dp))
            OverlayPillButton(
                label = strings.start,
                icon = Icons.Rounded.Mic,
                prominent = true,
                onClick = onStart,
            )
        }
    }
}

@Composable
internal fun OverlayPillButton(
    label: String,
    icon: androidx.compose.ui.graphics.vector.ImageVector?,
    prominent: Boolean,
    onClick: () -> Unit,
    enabled: Boolean = true,
    destructive: Boolean = false,
    quietContainer: Color = GoatTheme.colors.groupedCard,
) {
    val colors = GoatTheme.colors
    val containerColor = when { destructive -> colors.dangerSurface; prominent -> colors.primary; else -> quietContainer }
    val contentColor = when { destructive -> colors.danger; prominent -> colors.onPrimary; else -> colors.foreground }
    val borderColor = if (destructive) colors.dangerBorder else colors.border
    val alpha = if (enabled) 1f else 0.42f
    Box(
        modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget).widthIn(min = GoatTokens.MinTouchTarget)
            .clickable(enabled = enabled, role = Role.Button, onClick = onClick),
        contentAlignment = Alignment.Center,
    ) {
        Surface(
            shape = RoundedCornerShape(GoatRadius.Chip),
            color = containerColor.copy(alpha = alpha),
            border = BorderStroke(GoatLayout.HairlineWidth, borderColor.copy(alpha = alpha)),
        ) {
            Row(
                modifier = Modifier.padding(horizontal = 14.dp, vertical = 9.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                if (icon != null) Icon(icon, null, tint = contentColor.copy(alpha = alpha), modifier = Modifier.size(16.dp))
                Text(label, style = LiveVoiceV2OverlayTokens.ControlLabelStyle, color = contentColor.copy(alpha = alpha), maxLines = 1)
            }
        }
    }
}
