package si.goat.mobile.features.voice.live

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.Key
import androidx.compose.material.icons.rounded.KeyboardArrowDown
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
import androidx.compose.ui.res.stringResource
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
import si.goat.mobile.R
import si.goat.mobile.designsystem.l10n.filesCopy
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
    call: LiveVoiceCallDetails? = null,
) {
    val colors = GoatTheme.colors
    val actions = snapshot.actions
    val ownDraft = remember { LiveVoiceTypedDraft() }
    val typed = call?.typed ?: ownDraft
    val typing = typed.isOpen && snapshot.isActive && actions != null
    // A voice service that takes no typed words leaves them to the conversation's own composer.
    val onType: ((threadId: String?) -> Unit)? = if (snapshot.canType && actions != null) ({ typed.isOpen = true }) else call?.onTypeElsewhere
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
                call = call,
            )

            if (call?.viewedTitle != null) LiveVoiceMoveRow(call.viewedTitle, call.onMoveHere)

            LiveVoiceSignalStrip(snapshot = snapshot)

            if (snapshot.sessionState == LiveVoiceV2SessionState.ERROR && snapshot.error != null) {
                LiveVoiceErrorCard(
                    error = snapshot.error,
                    onRetry = onRetry,
                )
            }

            LiveVoiceConversation(
                snapshot = snapshot,
                modifier = Modifier.weight(1f, fill = false),
                onOpenThread = call?.onOpenThread,
                onType = onType.takeUnless { typing },
            )

            if (typing) LiveVoiceTypedReply(typed, onSend = actions::typeReply, onClose = { typed.isOpen = false })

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
                onType = onType?.takeUnless { typing }?.let { type -> { type(null) } },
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
    call: LiveVoiceCallDetails? = null,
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
                    text = call?.target?.title?.takeIf(String::isNotBlank) ?: strings.title,
                    style = LiveVoiceV2OverlayTokens.TitleStyle,
                    color = colors.foreground,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f, fill = false),
                )
                // A thread's name needs the whole line.
                if (call == null) LiveVoiceStatusBadge(snapshot, statusPalette)
            }
            if (call != null) LiveVoiceCallPlace(call) { LiveVoiceStatusBadge(snapshot, statusPalette) }
            Text(
                text = voiceServiceName(snapshot, strings),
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
                    Icon(Icons.Rounded.Key, filesCopy()("Voice provider keys"), tint = if (showByokSettings) colors.onPrimary else colors.foreground, modifier = Modifier.size(18.dp))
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

@Composable
private fun LiveVoiceStatusBadge(snapshot: LiveVoiceV2UiSnapshot, statusPalette: LiveVoiceStatusPalette) {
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

/** The state of the call, its length, and the computer it runs on. */
@Composable
private fun LiveVoiceCallPlace(call: LiveVoiceCallDetails, status: @Composable () -> Unit) {
    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        status()
        call.startedAtMs?.let { LiveVoiceElapsed(it, call.clockMs) }
        call.target.computer?.let { computer ->
            Text(
                text = computer,
                style = LiveVoiceV2OverlayTokens.SubtitleStyle,
                color = GoatTheme.colors.foreground,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f, fill = false),
            )
        }
    }
}

/** The voice service the call really uses. Before it has one, the person's choice, or that the app picks. */
@Composable
private fun voiceServiceName(snapshot: LiveVoiceV2UiSnapshot, strings: LiveVoiceStrings): String = when (snapshot.transport) {
    LiveV2Transport.CODEX_WEBRTC -> "ChatGPT"
    LiveV2Transport.OPENAI_WEBRTC -> LiveVoiceByokProvider.OPENAI.displayName
    LiveV2Transport.GEMINI_PCM -> LiveVoiceByokProvider.GEMINI.displayName
    LiveV2Transport.XAI_PCM -> LiveVoiceByokProvider.GROK.displayName
    LiveV2Transport.LOCAL_STT -> stringResource(R.string.b25_voice_computer_speech)
    null -> if (!snapshot.byok.isProviderChosen) stringResource(R.string.b25_voice_automatic) else {
        val provider = snapshot.byok.selectedProvider
        "${provider.displayName} \u00B7 ${if (snapshot.byok.isProviderConfigured(provider)) strings.ownKey else strings.hostDefault}"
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
            text = stringResource(R.string.label_voice_provider),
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
            text = filesCopy()(when {
                hasLocalKey && hasHostKey ->
                    "Key stored in Keystore${maskedHint?.let { " ($it)" }.orEmpty()} and paired host vault. Consumer OAuth proxying is disabled."
                hasLocalKey ->
                    "Key stored in Keystore${maskedHint?.let { " ($it)" }.orEmpty()}. Consumer OAuth proxying is disabled."
                hasHostKey ->
                    "Key stored in paired host vault. Consumer OAuth proxying is disabled."
                else ->
                    "Enter an explicit ${selected.displayName} API key (never OAuth tokens)."
            }),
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
                    text = stringResource(R.string.a8_media_provider_api_key_a11y, selected.displayName),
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
                    label = filesCopy()("Remove key"),
                    icon = null,
                    prominent = false,
                    onClick = { onRemoveKey(selected) },
                )
            }
            OverlayPillButton(
                label = filesCopy()("Save key"),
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
