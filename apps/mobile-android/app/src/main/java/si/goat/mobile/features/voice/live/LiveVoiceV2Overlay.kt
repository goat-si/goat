package si.goat.mobile.features.voice.live

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.VolumeOff
import androidx.compose.material.icons.automirrored.rounded.VolumeUp
import androidx.compose.material.icons.rounded.CallEnd
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.GraphicEq
import androidx.compose.material.icons.rounded.Key
import androidx.compose.material.icons.rounded.KeyboardArrowDown
import androidx.compose.material.icons.rounded.Mic
import androidx.compose.material.icons.rounded.MicOff
import androidx.compose.material.icons.rounded.PanTool
import androidx.compose.material.icons.rounded.Refresh
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import si.goat.mobile.features.voice.VoiceLevelMeter
import si.goat.mobile.designsystem.theme.GoatColorTokens
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatRadius
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

/**
 * Typography tokens for [LiveVoiceV2Overlay]. Every style enforces the GOAT 2 `>= 12.sp` floor.
 */
object LiveVoiceV2OverlayTokens {
    val TitleStyle = TextStyle(
        fontFamily = FontFamily.SansSerif,
        fontWeight = FontWeight.SemiBold,
        fontSize = 18.sp,
        lineHeight = 24.sp,
    )

    val SubtitleStyle = TextStyle(
        fontFamily = FontFamily.SansSerif,
        fontWeight = FontWeight.Normal,
        fontSize = 12.sp,
        lineHeight = 16.sp,
        fontFeatureSettings = GoatTokens.TabularFontFeature,
    )

    val StatusBadgeStyle = TextStyle(
        fontFamily = FontFamily.SansSerif,
        fontWeight = FontWeight.SemiBold,
        fontSize = 12.sp,
        lineHeight = 16.sp,
    )

    val CaptionRoleStyle = TextStyle(
        fontFamily = FontFamily.SansSerif,
        fontWeight = FontWeight.SemiBold,
        fontSize = 12.sp,
        lineHeight = 16.sp,
    )

    val CaptionBodyStyle = TextStyle(
        fontFamily = FontFamily.SansSerif,
        fontWeight = FontWeight.Normal,
        fontSize = 15.sp,
        lineHeight = 22.sp,
    )

    val ControlLabelStyle = TextStyle(
        fontFamily = FontFamily.SansSerif,
        fontWeight = FontWeight.Medium,
        fontSize = 13.sp,
        lineHeight = 18.sp,
    )

    val ProviderChipStyle = TextStyle(
        fontFamily = FontFamily.SansSerif,
        fontWeight = FontWeight.Medium,
        fontSize = 12.sp,
        lineHeight = 16.sp,
    )

    val ErrorBodyStyle = TextStyle(
        fontFamily = FontFamily.SansSerif,
        fontWeight = FontWeight.Normal,
        fontSize = 13.sp,
        lineHeight = 18.sp,
    )
}

data class LiveVoiceStatusPalette(
    val label: String,
    val indicator: Color,
    val content: Color,
    val container: Color,
    val border: Color,
)

/**
 * Resolves WCAG AA-verified (`>= 4.5:1`) badge colors for each [LiveVoiceV2SessionState] in both
 * Light and Dark GOAT 2 Recessed Precision palettes.
 */
fun resolveLiveVoiceStatusPalette(
    state: LiveVoiceV2SessionState,
    colors: GoatColorTokens,
    strings: LiveVoiceStrings = LiveVoiceStrings.English,
): LiveVoiceStatusPalette = when (state) {
    LiveVoiceV2SessionState.IDLE -> LiveVoiceStatusPalette(
        label = strings.session(state),
        indicator = colors.foregroundMuted,
        content = colors.foreground,
        container = colors.groupedCard,
        border = colors.border,
    )
    LiveVoiceV2SessionState.CONNECTING -> LiveVoiceStatusPalette(
        label = strings.session(state),
        indicator = colors.focus,
        content = colors.foreground,
        container = colors.groupedCard,
        border = colors.border,
    )
    LiveVoiceV2SessionState.LISTENING -> LiveVoiceStatusPalette(
        label = strings.session(state),
        indicator = colors.statusOnline,
        content = colors.statusOnline,
        container = colors.statusOnlineSurface,
        border = colors.statusOnline.copy(alpha = 0.32f),
    )
    LiveVoiceV2SessionState.THINKING -> LiveVoiceStatusPalette(
        label = strings.session(state),
        indicator = colors.attention,
        content = colors.attention,
        container = colors.attentionSurface,
        border = colors.warningBorder,
    )
    LiveVoiceV2SessionState.SPEAKING -> LiveVoiceStatusPalette(
        label = strings.session(state),
        indicator = colors.focus,
        content = colors.focus,
        container = colors.groupedCard,
        border = colors.focus.copy(alpha = 0.36f),
    )
    LiveVoiceV2SessionState.RECONNECTING -> LiveVoiceStatusPalette(
        label = strings.session(state),
        indicator = colors.warning,
        content = colors.warning,
        container = colors.warningSurface,
        border = colors.warningBorder,
    )
    LiveVoiceV2SessionState.ERROR -> LiveVoiceStatusPalette(
        label = strings.session(state),
        indicator = colors.danger,
        content = colors.danger,
        container = colors.dangerSurface,
        border = colors.dangerBorder,
    )
}

/**
 * GOAT 2 Recessed Precision Compose overlay for full-duplex Live Voice v2 + BYOK provider setup.
 *
 * Design invariants:
 * - Opaque raised card surface on recessed well; zero gradients, zero one-sided accent stripes.
 * - Neutral ink chrome with semantic color strictly for status indicators and danger states.
 * - Minimum `12.sp` typography floor and `48.dp` Android touch targets across all controls.
 */
@Composable
fun LiveVoiceV2Overlay(
    snapshot: LiveVoiceV2UiSnapshot,
    onStart: () -> Unit,
    onStop: () -> Unit,
    onToggleMute: () -> Unit,
    onBargeIn: () -> Unit,
    onRetry: () -> Unit,
    onSelectByokProvider: (LiveVoiceByokProvider) -> Unit,
    onSaveByokKey: (LiveVoiceByokProvider, String) -> Unit,
    onRemoveByokKey: (LiveVoiceByokProvider) -> Unit,
    modifier: Modifier = Modifier,
    initialShowByokSettings: Boolean = false,
    onDismiss: (() -> Unit)? = null,
    onMinimize: (() -> Unit)? = null,
) {
    val colors = GoatTheme.colors
    val statusPalette = resolveLiveVoiceStatusPalette(snapshot.sessionState, colors, liveVoiceStrings())
    var showByokSettings by remember { mutableStateOf(initialShowByokSettings) }

    Surface(
        modifier = modifier.fillMaxWidth(),
        shape = RoundedCornerShape(GoatRadius.ExpandedCard),
        color = colors.card,
        border = BorderStroke(GoatLayout.BorderWidth, colors.border),
        shadowElevation = 0.dp,
    ) {
        Column(
            modifier = Modifier.fillMaxWidth().padding(GoatLayout.CardPadding),
            verticalArrangement = Arrangement.spacedBy(GoatLayout.SectionSpacing),
        ) {
            LiveVoiceHeaderRow(
                snapshot = snapshot,
                statusPalette = statusPalette,
                showByokSettings = showByokSettings,
                onToggleByokSettings = { showByokSettings = !showByokSettings },
                onDismiss = onDismiss,
                onMinimize = onMinimize,
            )

            LiveVoiceSignalStrip(snapshot = snapshot)

            if (snapshot.sessionState == LiveVoiceV2SessionState.ERROR && snapshot.error != null) {
                LiveVoiceErrorCard(
                    error = snapshot.error,
                    onRetry = onRetry,
                )
            }

            // Short windows take the height from here, so the call controls below always stay reachable.
            LiveVoiceTranscript(snapshot = snapshot, modifier = Modifier.weight(1f, fill = false))

            LiveVoiceActiveWork(snapshot = snapshot, modifier = Modifier.weight(1f, fill = false))

            if (showByokSettings) {
                HorizontalDivider(thickness = GoatLayout.HairlineWidth, color = colors.divider)
                LiveVoiceByokSection(
                    byok = snapshot.byok,
                    onSelectProvider = onSelectByokProvider,
                    onSaveKey = onSaveByokKey,
                    onRemoveKey = onRemoveByokKey,
                )
            }

            HorizontalDivider(thickness = GoatLayout.HairlineWidth, color = colors.divider)

            LiveVoiceControlBar(
                snapshot = snapshot,
                onStart = onStart,
                onStop = onStop,
                onToggleMute = onToggleMute,
                onBargeIn = onBargeIn,
            )
        }
    }
}

@Composable
private fun LiveVoiceHeaderRow(
    snapshot: LiveVoiceV2UiSnapshot,
    statusPalette: LiveVoiceStatusPalette,
    showByokSettings: Boolean,
    onToggleByokSettings: () -> Unit,
    onDismiss: (() -> Unit)? = null,
    onMinimize: (() -> Unit)? = null,
) {
    val colors = GoatTheme.colors
    val strings = liveVoiceStrings()
    Row(
        modifier = Modifier.fillMaxWidth(),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.SpaceBetween,
    ) {
        Column(
            modifier = Modifier.weight(1f),
            verticalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Text(
                    text = strings.title,
                    style = LiveVoiceV2OverlayTokens.TitleStyle,
                    color = colors.foreground,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f, fill = false),
                )
                Surface(
                    shape = RoundedCornerShape(GoatRadius.Chip),
                    color = statusPalette.container,
                    border = BorderStroke(GoatLayout.HairlineWidth, statusPalette.border),
                    modifier = Modifier.semantics {
                        liveRegion = LiveRegionMode.Polite
                    },
                ) {
                    Row(
                        modifier = Modifier.padding(horizontal = 8.dp, vertical = 3.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        Box(
                            modifier = Modifier
                                .size(7.dp)
                                .clip(CircleShape)
                                .background(statusPalette.indicator),
                        )
                        Text(
                            text = if (snapshot.sessionState == LiveVoiceV2SessionState.RECONNECTING && snapshot.reconnectAttempt > 0) {
                                "${statusPalette.label} (${snapshot.reconnectAttempt})"
                            } else {
                                statusPalette.label
                            },
                            style = LiveVoiceV2OverlayTokens.StatusBadgeStyle,
                            color = statusPalette.content,
                            maxLines = 1,
                        )
                    }
                }
            }
            Text(
                text = buildSubtitle(snapshot, strings),
                style = LiveVoiceV2OverlayTokens.SubtitleStyle,
                color = colors.foregroundMuted,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }

        Row(verticalAlignment = Alignment.CenterVertically) {
            if (onMinimize != null) {
                IconButton(onClick = onMinimize, modifier = Modifier.size(GoatTokens.MinTouchTarget)) {
                    Box(modifier = Modifier.size(36.dp).clip(CircleShape).background(colors.groupedCard), contentAlignment = Alignment.Center) {
                        Icon(Icons.Rounded.KeyboardArrowDown, strings.minimize, tint = colors.foreground, modifier = Modifier.size(20.dp))
                    }
                }
            }
            IconButton(onClick = onToggleByokSettings, modifier = Modifier.size(GoatTokens.MinTouchTarget)) {
                Box(
                    modifier = Modifier.size(36.dp).clip(CircleShape).background(if (showByokSettings) colors.primary else colors.groupedCard),
                    contentAlignment = Alignment.Center,
                ) {
                    Icon(Icons.Rounded.Key, "Voice provider keys", tint = if (showByokSettings) colors.onPrimary else colors.foreground, modifier = Modifier.size(18.dp))
                }
            }
            if (onDismiss != null) {
                IconButton(onClick = onDismiss, modifier = Modifier.size(GoatTokens.MinTouchTarget)) {
                    Box(modifier = Modifier.size(36.dp).clip(CircleShape).background(colors.groupedCard), contentAlignment = Alignment.Center) {
                        Icon(Icons.Rounded.Close, strings.close, tint = colors.foreground, modifier = Modifier.size(18.dp))
                    }
                }
            }
        }
    }
}

private fun buildSubtitle(snapshot: LiveVoiceV2UiSnapshot, strings: LiveVoiceStrings): String {
    val provider = snapshot.byok.selectedProvider.displayName
    val keyBadge = if (snapshot.byok.isProviderConfigured(snapshot.byok.selectedProvider)) {
        strings.ownKey
    } else {
        strings.hostDefault
    }
    return "$provider \u00B7 $keyBadge"
}

@Composable
private fun LiveVoiceSignalStrip(snapshot: LiveVoiceV2UiSnapshot) {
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
                                Text(
                                    text = if (snapshot.isSpeakerMuted) "${strings.micMuted} \u00B7 ${strings.repliesOff}" else strings.micMuted,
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

@Composable
private fun LiveVoiceErrorCard(
    error: LiveVoiceV2Error,
    onRetry: () -> Unit,
) {
    val colors = GoatTheme.colors
    Surface(
        modifier = Modifier.fillMaxWidth(),
        shape = RoundedCornerShape(GoatRadius.SegmentedTrack),
        color = colors.dangerSurface,
        border = BorderStroke(GoatLayout.BorderWidth, colors.dangerBorder),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 12.dp, vertical = 10.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.SpaceBetween,
        ) {
            Text(
                text = liveVoiceStrings().error(error),
                style = LiveVoiceV2OverlayTokens.ErrorBodyStyle,
                color = colors.danger,
                modifier = Modifier.weight(1f),
            )
            Spacer(modifier = Modifier.width(8.dp))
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
private fun LiveVoiceByokSection(
    byok: LiveVoiceByokUiState,
    onSelectProvider: (LiveVoiceByokProvider) -> Unit,
    onSaveKey: (LiveVoiceByokProvider, String) -> Unit,
    onRemoveKey: (LiveVoiceByokProvider) -> Unit,
) {
    val colors = GoatTheme.colors
    var draftKey by remember(byok.selectedProvider) { mutableStateOf("") }
    val selected = byok.selectedProvider
    val maskedHint = byok.maskedHints[selected]
    val hasLocalKey = selected in byok.configuredLocalProviders
    val hasHostKey = byok.hostSnapshot?.providers?.any { it.provider == selected && it.hasStoredKey } == true
    val hasKey = hasLocalKey || hasHostKey

    Column(
        modifier = Modifier.fillMaxWidth(),
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Text(
            text = "BYOK Voice Provider",
            style = LiveVoiceV2OverlayTokens.CaptionRoleStyle,
            color = colors.foreground,
        )

        FlowRow(
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            LiveVoiceByokProvider.entries.forEach { provider ->
                val isSelected = provider == selected
                val chipShape = RoundedCornerShape(GoatRadius.Chip)
                Surface(
                    shape = chipShape,
                    color = if (isSelected) colors.primary else colors.groupedCard,
                    border = BorderStroke(GoatLayout.HairlineWidth, colors.border),
                    modifier = Modifier
                        .heightIn(min = GoatTokens.MinTouchTarget)
                        .widthIn(min = GoatTokens.MinTouchTarget)
                        .clip(chipShape)
                        .selectable(
                            selected = isSelected,
                            role = Role.RadioButton,
                            onClick = { onSelectProvider(provider) },
                        ),
                ) {
                    Box(
                        modifier = Modifier.padding(horizontal = 12.dp, vertical = 10.dp),
                        contentAlignment = Alignment.Center,
                    ) {
                        Text(
                            text = provider.displayName,
                            style = LiveVoiceV2OverlayTokens.ProviderChipStyle,
                            color = if (isSelected) colors.onPrimary else colors.foreground,
                            maxLines = 1,
                        )
                    }
                }
            }
        }

        Text(
            text = when {
                hasLocalKey && hasHostKey ->
                    "Key stored in Keystore${maskedHint?.let { " ($it)" }.orEmpty()} and paired host vault. Consumer OAuth proxying is disabled."
                hasLocalKey ->
                    "Key stored in Keystore${maskedHint?.let { " ($it)" }.orEmpty()}. Consumer OAuth proxying is disabled."
                hasHostKey ->
                    "Key stored in paired host vault. Consumer OAuth proxying is disabled."
                else ->
                    "Enter an explicit ${selected.displayName} API key (never OAuth tokens)."
            },
            style = LiveVoiceV2OverlayTokens.SubtitleStyle,
            color = colors.foregroundMuted,
        )

        OutlinedTextField(
            value = draftKey,
            onValueChange = { draftKey = it },
            singleLine = true,
            visualTransformation = PasswordVisualTransformation(),
            keyboardOptions = KeyboardOptions(
                keyboardType = KeyboardType.Password,
                autoCorrectEnabled = false,
            ),
            label = {
                Text(
                    text = "${selected.displayName} API key",
                    style = LiveVoiceV2OverlayTokens.SubtitleStyle,
                )
            },
            modifier = Modifier.fillMaxWidth(),
        )

        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.End),
        ) {
            if (hasKey) {
                OverlayPillButton(
                    label = "Remove key",
                    icon = null,
                    prominent = false,
                    onClick = { onRemoveKey(selected) },
                )
            }
            OverlayPillButton(
                label = "Save key",
                icon = Icons.Rounded.Key,
                prominent = true,
                enabled = draftKey.trim().isNotEmpty(),
                onClick = {
                    val value = draftKey.trim()
                    if (value.isNotEmpty()) {
                        onSaveKey(selected, value)
                        draftKey = ""
                    }
                },
            )
        }
    }
}

@Composable
private fun LiveVoiceControlBar(
    snapshot: LiveVoiceV2UiSnapshot,
    onStart: () -> Unit,
    onStop: () -> Unit,
    onToggleMute: () -> Unit,
    onBargeIn: () -> Unit,
) {
    val strings = liveVoiceStrings()
    Row(
        modifier = Modifier.fillMaxWidth(),
        horizontalArrangement = Arrangement.SpaceBetween,
        verticalAlignment = Alignment.CenterVertically,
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
            } else {
                Spacer(modifier = Modifier.width(8.dp))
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
