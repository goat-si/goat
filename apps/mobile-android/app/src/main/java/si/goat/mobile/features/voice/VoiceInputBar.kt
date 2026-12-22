package si.goat.mobile.features.voice

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.ArrowUpward
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.ErrorOutline
import androidx.compose.material.icons.rounded.Mic
import androidx.compose.material.icons.rounded.MicOff
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.features.liveview.overlay.resolve
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

/**
 * Composer-scoped dictation bar backed by the app-root hoisted [GlobalVoiceInputRegistry],
 * aligned with RN `useVoiceInputController.ts:12-112`, `ComposerDictationControl.tsx`, and
 * `ThreadComposer.tsx:1152-1178`.
 *
 * Leaving a thread screen unfocuses [ownerKey] without stopping active recording so
 * [EdgeDictationPill] stays active. Pass `unregisterDraftOnDispose = true` for ephemeral composers
 * whose draft does not survive navigation; keep the default `false` when [draft] reads and writes
 * a hoisted draft store (such as `ThreadDraftStore`).
 */
@Composable
fun VoiceInputBar(
    ownerKey: String,
    draft: VoiceDraftBinding,
    onSend: (() -> Unit)?,
    modifier: Modifier = Modifier,
    transcriber: VoiceTranscriber? = defaultVoiceTranscriber(),
    locale: String = "auto",
    location: VoiceLocation = VoiceLocation.ThisDevice,
    label: String? = null,
    isAvailable: Boolean? = null,
    showIdleSend: Boolean = onSend != null,
    disabled: Boolean = false,
    isFocused: Boolean = true,
    unregisterDraftOnDispose: Boolean = false,
    registry: GlobalVoiceInputRegistry = LocalGlobalVoiceInputRegistry.current,
    embedded: Boolean = false,
) {
    // A new onSend lambda on recomposition must not recreate the controller: that detaches the owner and drops a
    // pending Stop and send (RN useVoiceInputController.ts:42-50 clears it on real focus loss only).
    val currentOnSend by rememberUpdatedState(onSend)
    val hasOnSend = onSend != null
    val controller = remember(ownerKey, draft, transcriber, locale, location, hasOnSend, label, registry) {
        VoiceComposerController(
            ownerKey = ownerKey,
            draft = draft,
            transcriber = transcriber,
            locale = locale,
            location = location,
            onSend = if (hasOnSend) ({ currentOnSend?.invoke() }) else null,
            label = label,
            registry = registry,
            clock = VoiceRecordingClock.Default,
        )
    }
    val globalSnapshot by registry.snapshot.collectAsStateWithLifecycle()
    val state = if (globalSnapshot.ownerKey == ownerKey) globalSnapshot.state else VoiceInputState()
    val effectiveAvailable = isAvailable ?: run {
        @Suppress("UNUSED_VARIABLE")
        val observeGlobalOwner = globalSnapshot.activeOwnerId
        controller.isAvailable
    }

    DisposableEffect(controller, unregisterDraftOnDispose) {
        controller.attach(focused = isFocused)
        onDispose { controller.detach(unregisterDraft = unregisterDraftOnDispose) }
    }

    DisposableEffect(controller, isFocused) {
        controller.setFocused(isFocused)
        onDispose { }
    }

    VoiceInputBarContent(
        state = state,
        effectiveAvailable = effectiveAvailable,
        onSend = onSend,
        showIdleSend = showIdleSend,
        disabled = disabled,
        onStart = controller::start,
        onCancel = controller::cancel,
        onConfirm = controller::stopAndCommit,
        // The controller's own send reads the latest onSend when transcription finishes (RN
        // useVoiceInputController.ts:103), so a callback replaced mid-transcription is never called stale.
        onStopAndSend = if (onSend != null) {
            { controller.stopAndSend() }
        } else {
            null
        },
        embedded = embedded,
        modifier = modifier,
    )
}

/**
 * Recessed Precision monochrome voice dictation bar aligned with iOS `VoiceInputBarView.swift`
 * and RN `ComposerDictationControl.tsx` + `ThreadComposer.tsx:1152-1178`.
 *
 * Labels follow ComposerDictationControl.tsx & ThreadComposer.tsx: mic "Start dictation" (hidden
 * when unavailable, ComposerDictationControl.tsx:446), or "Open microphone settings" when the
 * error action is SETTINGS (cancel, then ACTION_APPLICATION_DETAILS_SETTINGS). Cancel is
 * "Cancel dictation". Confirm is "Finish dictation" when it can commit, otherwise the status
 * label. While recording with a send action, "Stop and send" is the primary trailing action.
 *
 * Prefer the `ownerKey` overload for screen composers so recording survives back navigation.
 */
@Composable
fun VoiceInputBar(
    viewModel: VoiceInputViewModel,
    onSend: (() -> Unit)?,
    modifier: Modifier = Modifier,
    isAvailable: Boolean? = null,
    showIdleSend: Boolean = onSend != null,
    disabled: Boolean = false,
    ownerKey: String? = null,
    isFocused: Boolean = true,
    registry: GlobalVoiceInputRegistry = LocalGlobalVoiceInputRegistry.current,
) {
    val state by viewModel.state.collectAsStateWithLifecycle()
    val globalSnapshot by registry.snapshot.collectAsStateWithLifecycle()
    val effectiveAvailable = isAvailable ?: run {
        @Suppress("UNUSED_VARIABLE")
        val observeGlobalOwner = globalSnapshot.activeOwnerId
        viewModel.isAvailable
    }

    DisposableEffect(viewModel, ownerKey, isFocused) {
        viewModel.setOwnerFocused(focused = isFocused, ownerKey = ownerKey)
        onDispose { viewModel.setOwnerFocused(focused = false, ownerKey = ownerKey) }
    }

    val recording = state.phase == VoicePhase.RECORDING
    LaunchedEffect(viewModel, recording) {
        if (recording) countRecordingSeconds(viewModel::onElapsed)
    }

    VoiceInputBarContent(
        state = state,
        effectiveAvailable = effectiveAvailable,
        onSend = onSend,
        showIdleSend = showIdleSend,
        disabled = disabled,
        onStart = viewModel::start,
        onCancel = viewModel::cancel,
        onConfirm = viewModel::stopAndCommit,
        onStopAndSend = if (onSend != null) {
            { viewModel.stopAndSend(onSend) }
        } else {
            null
        },
        modifier = modifier,
    )
}

@Composable
private fun VoiceInputBarContent(
    state: VoiceInputState,
    effectiveAvailable: Boolean,
    onSend: (() -> Unit)?,
    showIdleSend: Boolean,
    disabled: Boolean,
    onStart: () -> Unit,
    onCancel: () -> Unit,
    onConfirm: () -> Unit,
    onStopAndSend: (() -> Unit)?,
    embedded: Boolean = false,
    modifier: Modifier = Modifier,
) {
    val presentation = voicePresentation(
        state = state,
        isAvailable = effectiveAvailable,
        canStopAndSend = onSend != null && !disabled,
    )
    val colors = GoatTheme.colors
    val context = LocalContext.current

    if (state.phase == VoicePhase.IDLE && !presentation.showMic && !(showIdleSend && onSend != null)) {
        return
    }

    // Embedded in the composer's toolbar row (RN ComposerDictationPrimaryAction and ComposerDictationToolbar,
    // ThreadComposer.tsx:1150-1197): idle is the mic button among the trailing actions, and an active dictation takes
    // over the row, both with no card of their own.
    if (embedded && state.phase == VoicePhase.IDLE) {
        if (presentation.showMic) {
            Box(modifier = modifier) {
                VoiceIconButton(
                    onClick = onStart,
                    icon = Icons.Rounded.Mic,
                    contentDescription = stringResource(R.string.w11f_voice_start_dictation),
                    variant = VoiceButtonVariant.PLAIN,
                    enabled = !disabled,
                )
            }
        }
        return
    }

    val rows: @Composable () -> Unit = {
        when (state.phase) {
            VoicePhase.IDLE -> IdleVoiceRow(
                showMic = presentation.showMic,
                showSend = showIdleSend && presentation.showSend && onSend != null,
                disabled = disabled,
                onSend = onSend,
                onStart = onStart,
            )
            VoicePhase.PREPARING -> {
                val statusText = presentation.resolveStatus()
                ActiveStatusVoiceRow(
                    label = statusText ?: stringResource(R.string.w11f_voice_preparing),
                    confirmLabel = statusText ?: stringResource(R.string.w11f_voice_preparing_voice_input),
                    onCancel = onCancel,
                    onConfirm = onConfirm,
                )
            }
            VoicePhase.RECORDING -> RecordingVoiceRow(
                state = state,
                presentation = presentation,
                onCancel = onCancel,
                onConfirm = onConfirm,
                onStopAndSend = if (presentation.showStopAndSend) onStopAndSend else null,
            )
            VoicePhase.TRANSCRIBING -> {
                val statusText = presentation.resolveStatus()
                ActiveStatusVoiceRow(
                    label = statusText ?: stringResource(R.string.w11f_voice_transcribing),
                    confirmLabel = statusText ?: stringResource(R.string.w11f_voice_preparing_voice_input),
                    onCancel = onCancel,
                    onConfirm = onConfirm,
                )
            }
            VoicePhase.ERROR -> ErrorVoiceRow(
                state = state,
                presentation = presentation,
                showSend = showIdleSend && presentation.showSend && onSend != null,
                onSend = onSend,
                onRetry = onStart,
                onOpenSettings = {
                    onCancel()
                    openApplicationDetailsSettings(context)
                },
                onDismiss = onCancel,
            )
        }
    }

    if (embedded) {
        Box(
            modifier = modifier.fillMaxWidth().heightIn(min = GoatTokens.MinTouchTarget),
            contentAlignment = Alignment.CenterStart,
        ) { rows() }
        return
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
        ) { rows() }
    }
}

@Composable
private fun IdleVoiceRow(
    showMic: Boolean,
    showSend: Boolean,
    disabled: Boolean,
    onSend: (() -> Unit)?,
    onStart: () -> Unit,
) {
    Row(
        modifier = Modifier.fillMaxWidth(),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Box(modifier = Modifier.weight(1f))
        if (showSend && onSend != null) {
            FlatTonalActionButton(
                title = stringResource(R.string.w11f_voice_send),
                onClick = onSend,
            )
        }
        if (showMic) {
            VoiceIconButton(
                onClick = onStart,
                icon = Icons.Rounded.Mic,
                contentDescription = stringResource(R.string.w11f_voice_start_dictation),
                variant = VoiceButtonVariant.PRIMARY,
                enabled = !disabled,
            )
        }
    }
}

@Composable
private fun RecordingVoiceRow(
    state: VoiceInputState,
    presentation: VoicePresentation,
    onCancel: () -> Unit,
    onConfirm: () -> Unit,
    onStopAndSend: (() -> Unit)?,
) {
    val colors = GoatTheme.colors
    val destination = presentation.destination?.resolve()
    val statusDescription = presentation.resolveStatus()
    val hasStopAndSend = presentation.showStopAndSend && onStopAndSend != null
    Row(
        modifier = Modifier.fillMaxWidth(),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        VoiceIconButton(
            onClick = onCancel,
            icon = Icons.Rounded.Close,
            contentDescription = stringResource(R.string.w11f_voice_cancel_dictation),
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
                stringResource(R.string.w11f_voice_finish_dictation)
            } else {
                statusDescription ?: stringResource(R.string.w11f_voice_preparing_voice_input)
            },
            variant = if (hasStopAndSend) VoiceButtonVariant.SUBTLE else VoiceButtonVariant.PRIMARY,
            enabled = presentation.confirmEnabled,
        )
        if (hasStopAndSend && onStopAndSend != null) {
            VoiceIconButton(
                onClick = onStopAndSend,
                icon = Icons.Rounded.ArrowUpward,
                contentDescription = stringResource(R.string.w11f_voice_stop_and_send),
                variant = VoiceButtonVariant.PRIMARY,
                enabled = presentation.confirmEnabled,
            )
        }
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
            contentDescription = stringResource(R.string.w11f_voice_cancel_dictation),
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
                    text = stringResource(R.string.w11f_voice_microphone_access),
                    style = VoicePillStyle,
                    color = colors.foreground,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                Text(
                    text = (presentation.status ?: VoiceInputMessages.MIC_REQUIRED).resolve(),
                    style = VoiceCaptionStyle,
                    color = colors.foregroundMuted,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
                )
            }
            FlatTonalActionButton(
                title = stringResource(R.string.w11f_voice_settings),
                contentDescription = stringResource(R.string.w11f_voice_open_mic_settings),
                onClick = onOpenSettings,
            )
        } else {
            val errorText = presentation.status?.resolve()
            if (errorText != null) {
                Text(
                    text = errorText,
                    style = VoiceCaptionStyle,
                    color = colors.danger,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier
                        .weight(1f)
                        .semantics { liveRegion = LiveRegionMode.Polite },
                )
            } else {
                Box(modifier = Modifier.weight(1f))
            }
            if (state.errorAction == VoiceErrorAction.RETRY && presentation.showMic) {
                FlatTonalActionButton(
                    title = stringResource(R.string.w11f_voice_retry),
                    contentDescription = stringResource(R.string.w11f_voice_start_dictation),
                    onClick = onRetry,
                )
            } else if (presentation.showMic) {
                VoiceIconButton(
                    onClick = onRetry,
                    icon = Icons.Rounded.Mic,
                    contentDescription = stringResource(R.string.w11f_voice_start_dictation),
                    variant = VoiceButtonVariant.SUBTLE,
                )
            }
        }
        if (showSend && onSend != null) {
            FlatTonalActionButton(
                title = stringResource(R.string.w11f_voice_send),
                onClick = onSend,
            )
        }
        VoiceIconButton(
            onClick = onDismiss,
            icon = Icons.Rounded.Close,
            contentDescription = stringResource(R.string.w11f_voice_dismiss_error),
            variant = VoiceButtonVariant.PLAIN,
        )
    }
}
