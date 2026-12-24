package si.goat.mobile.features.threads.detail

import si.goat.mobile.designsystem.components.ComposerTextFieldSynchronizer
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.setValue
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import android.net.Uri
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.AllInclusive
import androidx.compose.material.icons.rounded.ArrowUpward
import androidx.compose.material.icons.rounded.Bolt
import androidx.compose.material.icons.rounded.KeyboardArrowDown
import androidx.compose.material.icons.rounded.MoveToInbox
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.rpc.ComposerPromptSuggestion
import si.goat.mobile.core.rpc.PromptSuggestionFrameStore
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.ComposerModelOption
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.threads.InlineDecisionState
import si.goat.mobile.features.threads.accountIn
import si.goat.mobile.features.threads.attach.ComposerAttachmentStrip
import si.goat.mobile.features.threads.composer.ThreadComposerInlineField
import si.goat.mobile.features.adaptive.adaptiveComposerInput
import si.goat.mobile.features.settings.notifications.SettingsReturnKeyBehavior
import si.goat.mobile.features.voice.live.LiveVoiceTriggerButton
import si.goat.mobile.features.voice.live.shouldShowThreadLiveVoiceTrigger
import si.goat.mobile.designsystem.components.GoatComposerAttachButton
import si.goat.mobile.designsystem.components.GoatComposerCapsule
import si.goat.mobile.designsystem.components.GoatComposerSendButton
import si.goat.mobile.designsystem.components.GoatGlyphRenderingMode
import si.goat.mobile.designsystem.components.GoatProviderGlyph
import si.goat.mobile.designsystem.components.GoatProviderKind
import si.goat.mobile.designsystem.components.goatDropShadow
import si.goat.mobile.designsystem.theme.GoatComposerStyle
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatRadius
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

internal fun composerPlaceholder(
    state: ThreadUiState,
    hasPendingApproval: Boolean = false,
): ComposerPlaceholder = when {
    !state.hasSnapshot -> ComposerPlaceholder.CONNECT_HOST
    hasPendingApproval ||
        state.hasPendingApproval ||
        state.items.any { it.approval?.decisionState == InlineDecisionState.PENDING } ->
        ComposerPlaceholder.DECLINE_WITH_FEEDBACK
    else -> ComposerPlaceholder.ASK_ANYTHING
}

/**
 * Immutable composer-only projection of [ThreadUiState] that excludes feed `items`, `runBoundaries`,
 * `presentationRows`, `subagentPill`, `outbox`, and expansion sets so rapid incoming tool calls
 * during an active run do not recompose [ThreadComposerBarContent] or disturb IME focus.
 */
@Immutable
internal data class ThreadComposerRenderSlice(
    val threadId: String,
    val draftText: String,
    val attachments: List<ComposerAttachment>,
    val hasSnapshot: Boolean,
    /** Text can be typed and sent, also before the messages are here. */
    val isReady: Boolean,
    val isSending: Boolean,
    val isStreaming: Boolean,
    val isOffline: Boolean,
    val canSend: Boolean,
    val sendAllowed: Boolean = true,
    val composerSelection: ComposerSelection,
    val availableModels: List<ComposerModelOption>,
    val placeholder: ComposerPlaceholder,
    val sendBlockedReason: String?,
    val dictationActive: Boolean,
    val hasVisiblePopover: Boolean = false,
    val promptSuggestion: ComposerPromptSuggestion? = null,
    val promptSuggestionEnvironmentId: String = "",
    val promptSuggestionRawThreadId: String = "",
    val hasPendingApproval: Boolean = false,
    val isPlanMode: Boolean = false,
    val environmentName: String = "",
    val connectionPhase: ComposerConnectionPhase = ComposerConnectionPhase.CONNECTED,
    val snapshotCapturedAtMs: Long? = null,
    val liveReconnectStartedAtMs: Long? = null,
    val enterBehavior: SettingsReturnKeyBehavior = SettingsReturnKeyBehavior.SEND_MESSAGE,
)

internal fun buildThreadComposerRenderSlice(
    state: ThreadUiState,
    sendAllowed: Boolean,
    sendBlockedReason: String?,
    placeholderOverride: ComposerPlaceholder?,
    hasPendingApproval: Boolean,
    dictationActive: Boolean,
): ThreadComposerRenderSlice = ThreadComposerRenderSlice(
    threadId = state.threadId,
    draftText = state.draftText,
    attachments = state.attachments,
    hasSnapshot = state.hasSnapshot,
    isReady = state.isComposerReady,
    isSending = state.isSending,
    isStreaming = state.isStreaming,
    isOffline = state.isOffline,
    canSend = state.canSend && sendAllowed && sendBlockedReason == null,
    sendAllowed = sendAllowed,
    composerSelection = state.composerSelection,
    availableModels = state.availableModels,
    placeholder = placeholderOverride ?: composerPlaceholder(state, hasPendingApproval = hasPendingApproval),
    sendBlockedReason = sendBlockedReason,
    dictationActive = dictationActive,
    hasVisiblePopover = state.popoverState?.isVisible == true,
    promptSuggestion = state.promptSuggestion,
    promptSuggestionEnvironmentId = state.promptSuggestionEnvironmentId,
    promptSuggestionRawThreadId = state.promptSuggestionRawThreadId,
    hasPendingApproval = hasPendingApproval || state.hasPendingApproval,
    isPlanMode = state.isPlanMode,
    environmentName = state.environmentName,
    connectionPhase = state.connectionPhase,
    snapshotCapturedAtMs = state.snapshotCapturedAtMs,
    liveReconnectStartedAtMs = state.liveReconnectStartedAtMs,
    enterBehavior = state.enterBehavior,
)

/**
 * Pure non-snapshot external-revision tracker for [ThreadComposerBarContent]: detects external
 * draft clears/replacements (Send completion clearing the draft, or popover `/clear` / trigger
 * replacement) without triggering extra Compose invalidations or corrupting state on aborted frames.
 */
internal class ThreadComposerExternalRevisionTracker(
    initialSending: Boolean,
    initialPopoverVisible: Boolean,
    initialDraftText: String,
) {
    private var lastSending: Boolean = initialSending
    private var lastPopoverVisible: Boolean = initialPopoverVisible
    private var revision: Long = 0L

    fun previewRevision(
        isSending: Boolean,
        hasVisiblePopover: Boolean,
        draftText: String,
    ): Long {
        val sendCleared = lastSending && !isSending && draftText.isEmpty()
        // Restrict popover revision bumps to full clears (`/clear`); non-empty popover exits
        // include typing Space after `@foo` while typing ahead (must never roll back Hangul IME),
        // while genuine non-empty popover replacements (`@file:... `) already apply via Rule 5.
        val popoverCleared = lastPopoverVisible && !hasVisiblePopover && draftText.isEmpty()
        return if (sendCleared || popoverCleared) revision + 1L else revision
    }

    fun commit(
        isSending: Boolean,
        hasVisiblePopover: Boolean,
        draftText: String,
    ) {
        revision = previewRevision(isSending, hasVisiblePopover, draftText)
        lastSending = isSending
        lastPopoverVisible = hasVisiblePopover
    }
}

@Composable
internal fun ThreadComposerBar(
    state: ThreadUiState,
    onDraftChange: (String) -> Unit,
    onSend: () -> Unit,
    onStop: () -> Unit,
    onOpenModelPicker: () -> Unit,
    /** The legacy attach button; null hides it. A8 passes [attachButton] instead (pass-7 N8-506). */
    onOpenAttachPicker: (() -> Unit)? = null,
    onRemoveAttachment: (String) -> Unit,
    attachButton: (@Composable () -> Unit)? = null,
    attachmentsStrip: (@Composable () -> Unit)? = null,
    dictation: (@Composable (Modifier) -> Unit)? = null, // Hook for Wave 11F (N5-201): RN ThreadComposer.tsx:1150-1197
    dictationActive: Boolean = false, // Hook for Wave 11F (N5-201): active dictation takes over the toolbar row
    // Lane A9 hook: the new-thread draft's own send guards (RN ThreadComposer canSend with draftMode.sendBlockedReason
    // and canOperateThread, ThreadComposer.tsx:433-444, 1081-1091). False or a reason disables Send; the reason is
    // the button's label.
    sendAllowed: Boolean = true,
    sendBlockedReason: String? = null,
    // Lane A9 hook: explicit placeholder override when needed.
    placeholder: ComposerPlaceholder? = null,
    hasPendingApproval: Boolean = false,
    onStartLiveVoice: (() -> Unit)? = null,
    liveVoiceActive: Boolean = false,
    onSelectionChange: ((Int) -> Unit)? = null,
    onPasteImageUris: ((List<Uri>) -> Unit)? = null,
    onAlternateSend: (() -> Unit)? = null,
) {
    val slice = buildThreadComposerRenderSlice(
        state = state,
        sendAllowed = sendAllowed,
        sendBlockedReason = sendBlockedReason,
        placeholderOverride = placeholder,
        hasPendingApproval = hasPendingApproval,
        dictationActive = dictationActive,
    )
    ThreadComposerBarContent(
        slice = slice,
        onDraftChange = onDraftChange,
        onSend = onSend,
        onStop = onStop,
        onOpenModelPicker = onOpenModelPicker,
        onOpenAttachPicker = onOpenAttachPicker,
        onRemoveAttachment = onRemoveAttachment,
        attachButton = attachButton,
        attachmentsStrip = attachmentsStrip,
        dictation = dictation,
        onStartLiveVoice = onStartLiveVoice,
        liveVoiceActive = liveVoiceActive,
        onSelectionChange = onSelectionChange,
        onPasteImageUris = onPasteImageUris,
        onAlternateSend = onAlternateSend,
    )
}

/** Counts compositions of the composer itself in tests. Always null in production. */
internal var onThreadComposerBarComposeForTests: (() -> Unit)? = null

@Composable
private fun ThreadComposerBarContent(
    slice: ThreadComposerRenderSlice,
    onDraftChange: (String) -> Unit,
    onSend: () -> Unit,
    onStop: () -> Unit,
    onOpenModelPicker: () -> Unit,
    onOpenAttachPicker: (() -> Unit)?,
    onRemoveAttachment: (String) -> Unit,
    attachButton: (@Composable () -> Unit)?,
    attachmentsStrip: (@Composable () -> Unit)?,
    dictation: (@Composable (Modifier) -> Unit)?,
    onStartLiveVoice: (() -> Unit)? = null,
    liveVoiceActive: Boolean = false,
    onSelectionChange: ((Int) -> Unit)? = null,
    onPasteImageUris: ((List<Uri>) -> Unit)? = null,
    onAlternateSend: (() -> Unit)? = null,
) {
    onThreadComposerBarComposeForTests?.invoke()
    val colors = GoatTheme.colors
    val mentions = remember(slice.draftText) { ThreadMentionDraft.of(slice.draftText) }
    // Moves when a pasted reference became a chip, so that the field lets go of its text.
    var pastedChips by remember(slice.threadId) { mutableLongStateOf(0L) }
    val revisionTracker = remember(slice.threadId) {
        ThreadComposerExternalRevisionTracker(
            initialSending = slice.isSending,
            initialPopoverVisible = slice.hasVisiblePopover,
            initialDraftText = mentions.body,
        )
    }
    val effectiveRevision = revisionTracker.previewRevision(
        isSending = slice.isSending,
        hasVisiblePopover = slice.hasVisiblePopover,
        draftText = mentions.body,
    )
    SideEffect {
        revisionTracker.commit(
            isSending = slice.isSending,
            hasVisiblePopover = slice.hasVisiblePopover,
            draftText = mentions.body,
        )
    }
    // The capsule and the field read the same text. The draft comes back from the view model later, and by then the field is higher already.
    val fieldRevision = effectiveRevision + pastedChips
    val sync = remember(slice.threadId) { ComposerTextFieldSynchronizer(mentions.body, fieldRevision) }
    val typedNewLine by remember(sync) { derivedStateOf { '\n' in sync.value.text } }
    val hasNewLine = remember(sync, typedNewLine, mentions.body, fieldRevision) {
        '\n' in Snapshot.withoutReadObservation { sync.previewExternal(mentions.body, fieldRevision) }.text
    }
    // Also while dictation stands in for the field.
    SideEffect { sync.commitExternal(mentions.body, fieldRevision) }
    val expanded = slice.attachments.isNotEmpty() || mentions.hasChips || hasNewLine
    val selectedModel = remember(slice.availableModels, slice.composerSelection) {
        ComposerModelOption.resolve(
            models = slice.availableModels,
            modelId = slice.composerSelection.modelId,
            providerInstanceId = slice.composerSelection.providerInstanceId,
        )
    }
    val showModelTrigger = slice.hasSnapshot && slice.availableModels.isNotEmpty()

    val parsedThread = remember(slice.threadId) { HostScopedThreadId.parse(slice.threadId) }
    val suggestionEnvId = slice.promptSuggestionEnvironmentId.ifBlank { parsedThread.environmentId }
    val suggestionRawTid = slice.promptSuggestionRawThreadId.ifBlank { parsedThread.threadId }
    val promptSuggestion = slice.promptSuggestion
    val canShowPromptSuggestion = !slice.isStreaming &&
        !slice.isSending &&
        !slice.hasPendingApproval &&
        !slice.isPlanMode &&
        slice.draftText.isEmpty() &&
        slice.attachments.isEmpty() &&
        !slice.dictationActive &&
        !slice.hasVisiblePopover

    Column(
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = GoatLayout.ComposerScreenInset)
            .padding(top = 4.dp, bottom = 10.dp),
    ) {
        ComposerConnectionNoticeRow(
            phase = slice.connectionPhase,
            machineLabel = slice.environmentName,
            snapshotCapturedAtMs = slice.snapshotCapturedAtMs,
            liveReconnectStartedAtMs = slice.liveReconnectStartedAtMs,
        )
        if (canShowPromptSuggestion && promptSuggestion != null) {
            ComposerPromptSuggestionChip(
                suggestion = promptSuggestion,
                onFill = { suggestedText ->
                    PromptSuggestionFrameStore.dismiss(suggestionEnvId, suggestionRawTid)
                    onDraftChange(suggestedText)
                },
                onDismiss = {
                    PromptSuggestionFrameStore.dismiss(suggestionEnvId, suggestionRawTid)
                },
            )
        }
        if (dictation != null && slice.dictationActive) {
            val shape = RoundedCornerShape(GoatRadius.ComposerCompact)
            val surface = GoatComposerStyle.surface(colors)
            val borderAlpha = if (colors.isDark) GoatComposerStyle.BorderAlphaDark else GoatComposerStyle.BorderAlphaLight
            val shadowAlpha = if (colors.isDark) GoatComposerStyle.ShadowAlphaDark else GoatComposerStyle.ShadowAlphaLight
            val shadowRadius = if (colors.isDark) GoatComposerStyle.ShadowRadiusDark else GoatComposerStyle.ShadowRadiusLight
            Box(
                modifier = Modifier
                    .fillMaxWidth()
                    .goatDropShadow(
                        shape = shape,
                        color = Color.Black.copy(alpha = shadowAlpha),
                        radius = shadowRadius,
                        offsetY = GoatComposerStyle.ShadowOffsetY,
                    )
                    .clip(shape)
                    .background(surface, shape)
                    .border(
                        width = GoatLayout.BorderWidth,
                        color = colors.border.copy(alpha = borderAlpha),
                        shape = shape,
                    )
                    .padding(horizontal = 6.dp, vertical = GoatLayout.ComposerVerticalPadding),
            ) {
                dictation(Modifier.fillMaxWidth())
            }
        } else {
            GoatComposerCapsule(
                modifier = Modifier.fillMaxWidth(),
                expanded = expanded,
                leading = {
                    when {
                        attachButton != null -> attachButton()
                        onOpenAttachPicker != null -> GoatComposerAttachButton(
                            onClick = onOpenAttachPicker,
                            enabled = slice.hasSnapshot && !slice.isSending,
                        )
                        else -> Spacer(Modifier.width(14.dp))
                    }
                },
                accessory = if (slice.attachments.isEmpty() && !mentions.hasChips) {
                    null
                } else {
                    {
                        Column {
                            if (mentions.hasChips) {
                                ThreadMentionChipRow(mentions, enabled = !slice.isSending, onChange = onDraftChange)
                            }
                            if (slice.attachments.isNotEmpty()) {
                                Box(modifier = Modifier.padding(horizontal = 10.dp, vertical = 4.dp)) {
                                    if (attachmentsStrip != null) {
                                        attachmentsStrip()
                                    } else {
                                        ComposerAttachmentStrip(
                                            attachments = slice.attachments,
                                            onRemove = { id -> if (!slice.isSending) onRemoveAttachment(id) },
                                        )
                                    }
                                }
                            }
                        }
                    }
                },
                field = {
                    ThreadComposerPasteHost(onPasteImageUris) {
                        ThreadComposerInlineField(
                            value = mentions.body,
                            onValueChange = { typed ->
                                if (ThreadMentionDraft.of(typed).hasChips) pastedChips += 1L
                                onDraftChange(mentions.withBody(typed))
                            },
                            placeholder = stringResource(slice.placeholder.text),
                            enabled = slice.isReady && !slice.isSending,
                            externalRevision = fieldRevision,
                            sync = sync,
                            onSelectionChange = onSelectionChange,
                            onPasteImageUris = onPasteImageUris,
                            // Lane A10 hook: composer focus is "composer editing" for the split's soft-keyboard rule.
                            modifier = Modifier
                                .adaptiveComposerInput()
                                .composerHardwareEnterKey(
                                    enterBehavior = slice.enterBehavior,
                                    canSend = slice.canSend,
                                    onHardwareSend = { alternate ->
                                        if (alternate && onAlternateSend != null) onAlternateSend() else onSend()
                                    },
                                ),
                        )
                    }
                },
                rail = if (!showModelTrigger && dictation == null) {
                    null
                } else {
                    {
                        if (showModelTrigger) {
                            if (expanded) {
                                ComposerModelChip(
                                    selection = slice.composerSelection,
                                    model = selectedModel,
                                    onClick = onOpenModelPicker,
                                    modifier = Modifier.weight(1f, fill = false),
                                )
                            } else {
                                ComposerCompactModelTrigger(
                                    selection = slice.composerSelection,
                                    model = selectedModel,
                                    enabled = slice.hasSnapshot && !slice.isSending,
                                    onClick = onOpenModelPicker,
                                    modifier = Modifier.weight(1f, fill = false),
                                )
                            }
                        }
                        if (dictation != null) {
                            dictation(Modifier)
                        }
                    }
                },
                action = {
                    val showLiveVoice = shouldShowThreadLiveVoiceTrigger(
                        draftText = slice.draftText,
                        hasAttachments = slice.attachments.isNotEmpty() || slice.canSend,
                        isStreaming = slice.isStreaming,
                        dictationActive = slice.dictationActive,
                        hasLiveVoice = onStartLiveVoice != null,
                    )
                    if (showLiveVoice && onStartLiveVoice != null) {
                        LiveVoiceTriggerButton(
                            enabled = slice.hasSnapshot && !slice.isSending && !slice.isOffline && slice.sendAllowed && slice.sendBlockedReason == null,
                            isActive = liveVoiceActive,
                            onClick = onStartLiveVoice,
                        )
                    } else {
                        GoatComposerSendButton(
                            canSend = slice.canSend,
                            isRunning = slice.isStreaming,
                            onSend = onSend,
                            onStop = onStop,
                            sendContentDescription = slice.sendBlockedReason
                                ?: if (slice.isOffline) ComposerCopy.queueMessageA11y() else ComposerCopy.sendMessageA11y(),
                            stopContentDescription = ComposerCopy.stopRunA11y(),
                            sendIcon = if (slice.isOffline) Icons.Rounded.MoveToInbox else Icons.Rounded.ArrowUpward,
                        )
                    }
                },
            )
        }
    }
}

/**
 * Compact monochrome `[bolt?] [provider glyph] [infinity?] ⌄` model trigger shared across
 * single-row [GoatComposerCapsule] composers (ThreadDetail, BotChat, NewTaskDraft).
 */
@Composable
internal fun ComposerCompactModelTrigger(
    selection: ComposerSelection,
    model: ComposerModelOption?,
    enabled: Boolean,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val indicators = composerChipIndicators(selection, model)
    val accountName = model?.accountIn(selection)?.accountNameIfShared()
    val description = composerChipAccessibilityLabel(selection, indicators, accountName)
    val tint = if (enabled) colors.foreground else colors.foregroundTertiary
    Row(
        modifier = modifier
            .height(GoatLayout.MinTouchTarget)
            .clip(RoundedCornerShape(12.dp))
            .semantics(mergeDescendants = true) { contentDescription = description }
            .clickable(enabled = enabled, role = Role.Button, onClick = onClick)
            .padding(horizontal = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(3.dp),
    ) {
        repeat(indicators.speedBolts) {
            Icon(
                imageVector = Icons.Rounded.Bolt,
                contentDescription = null,
                tint = tint,
                modifier = Modifier.size(13.dp),
            )
        }
        ProviderAccountGlyph(model, selection, size = 18.dp, tint = tint)
        accountName?.let { name ->
            Text(
                text = name,
                style = MaterialTheme.typography.labelMedium,
                color = colors.foregroundMuted,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                // The capsule shares one row with the message field, so a long name gives way to it.
                modifier = Modifier.weight(1f, fill = false).padding(start = 2.dp).widthIn(max = 64.dp),
            )
        }
        if (indicators.persistent) {
            Icon(
                imageVector = Icons.Rounded.AllInclusive,
                contentDescription = null,
                tint = colors.foregroundMuted,
                modifier = Modifier.size(14.dp),
            )
        }
        Icon(
            imageVector = Icons.Rounded.KeyboardArrowDown,
            contentDescription = null,
            tint = colors.foregroundMuted,
            modifier = Modifier.size(16.dp),
        )
    }
}

/**
 * Composer chip indicators (DESIGN.md §5.1, PHIL-02 "Default Is Silent").
 *
 * The chip shows the model, its effort, a bolt only for Fast (two for Ultrafast) and an infinity
 * glyph only while Persistent is on (it replaces the effort label). Standard and the model's
 * default mode show nothing extra. A non-default mode such as Plan shows its name once.
 */
internal data class ComposerChipIndicators(
    val speedBolts: Int,
    val persistent: Boolean,
    val effortLabel: String?,
    val modeLabel: String?,
)

internal object ComposerModeSemantics {
    private const val STANDARD = "standard"

    fun speedBolts(mode: String): Int = when (mode.trim().lowercase()) {
        "fast" -> 1
        "ultrafast" -> 2
        else -> 0
    }

    fun isPersistent(value: String): Boolean = value.trim().equals("persistent", ignoreCase = true)

    /** True when [mode] is Standard, blank, or the model's own default (its first listed mode). */
    fun isSilentMode(mode: String, model: ComposerModelOption?): Boolean {
        val trimmed = mode.trim()
        if (trimmed.isEmpty() || trimmed.equals(STANDARD, ignoreCase = true)) return true
        val defaultMode = model?.modes?.firstOrNull() ?: return false
        return trimmed.equals(defaultMode.trim(), ignoreCase = true)
    }
}

internal fun composerChipIndicators(
    selection: ComposerSelection,
    model: ComposerModelOption?,
): ComposerChipIndicators {
    val bolts = ComposerModeSemantics.speedBolts(selection.mode)
    val persistent = ComposerModeSemantics.isPersistent(selection.mode) ||
        ComposerModeSemantics.isPersistent(selection.effort) ||
        (selection.optionSelections["persistenceMode"] as? si.goat.mobile.features.threads.ComposerOptionValue.Flag)?.value == true
    val effortLabel = if (persistent) null else selection.effort.trim().takeIf { it.isNotEmpty() }
    val modeLabel = if (bolts > 0 || persistent || ComposerModeSemantics.isSilentMode(selection.mode, model)) {
        null
    } else {
        selection.mode.trim()
    }
    return ComposerChipIndicators(
        speedBolts = bolts,
        persistent = persistent,
        effortLabel = effortLabel,
        modeLabel = modeLabel,
    )
}

internal fun composerChipAccessibilityLabel(
    selection: ComposerSelection,
    indicators: ComposerChipIndicators,
    accountName: String? = null,
): String = ComposerCopy.chipAccessibilityLabel(selection, indicators, accountName = accountName)

/** Real provider marks from packages/provider-icons (ICON-PROVIDER-01), or a neutral glyph. */
internal enum class ComposerProviderGlyph { ANTHROPIC, OPENAI, NEUTRAL }

internal fun composerProviderGlyph(provider: String, modelId: String = ""): ComposerProviderGlyph =
    when (GoatProviderKind.resolve(provider, modelId)) {
        GoatProviderKind.CLAUDE -> ComposerProviderGlyph.ANTHROPIC
        GoatProviderKind.CODEX -> ComposerProviderGlyph.OPENAI
        else -> ComposerProviderGlyph.NEUTRAL
    }

internal object ComposerProviderMarks {
    val Claude: ImageVector by lazy {
        GoatProviderKind.CLAUDE.toImageVector(renderingMode = GoatGlyphRenderingMode.BRAND)
    }

    /** Drawn in black and tinted with the current ink, like `fill-current` on web. */
    val OpenAi: ImageVector by lazy {
        GoatProviderKind.CODEX.toImageVector(renderingMode = GoatGlyphRenderingMode.MONOCHROME)
    }
}

@Composable
internal fun ComposerProviderMark(
    provider: String,
    modelId: String,
    size: Dp,
    modifier: Modifier = Modifier,
    inkTint: Color = Color.Unspecified,
) {
    val colors = GoatTheme.colors
    // Monochrome template ink by default (PHIL-03); inkTint adapts cleanly on selected ink rows.
    val ink = if (inkTint == Color.Unspecified) colors.foreground else inkTint
    GoatProviderGlyph(
        provider = provider,
        modelId = modelId,
        size = size,
        renderingMode = GoatGlyphRenderingMode.MONOCHROME,
        tint = ink,
        modifier = modifier,
    )
}

/**
 * Borderless composer model chip (INV-03, PHIL-04): one fused phrase
 * `[bolt] [provider mark] [model] [effort or infinity]` at a fixed 48dp height.
 */
@Composable
internal fun ComposerModelChip(
    selection: ComposerSelection,
    model: ComposerModelOption?,
    onClick: () -> Unit,
    /** In a composer rail, a weight without fill: a long name then shortens before the microphone beside it gives way. */
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val indicators = composerChipIndicators(selection, model)
    val accountName = model?.accountIn(selection)?.accountNameIfShared()
    val description = composerChipAccessibilityLabel(selection, indicators, accountName)
    Surface(
        onClick = onClick,
        shape = RoundedCornerShape(12.dp),
        color = Color.Transparent,
        contentColor = colors.foreground,
        modifier = modifier
            .height(GoatTokens.MinTouchTarget)
            .semantics { contentDescription = description },
    ) {
        Row(
            modifier = Modifier.padding(horizontal = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            repeat(indicators.speedBolts) {
                Icon(
                    imageVector = Icons.Rounded.Bolt,
                    contentDescription = null,
                    tint = colors.foreground,
                    modifier = Modifier.size(14.dp),
                )
            }
            ProviderAccountGlyph(model, selection, size = 16.dp, tint = colors.foreground)
            Text(
                text = selection.modelLabel,
                style = MaterialTheme.typography.labelLarge,
                color = colors.foreground,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f, fill = false).widthIn(max = 168.dp),
            )
            accountName?.let {
                // Measured before the model name, which then gets all the room a short account name leaves.
                ProviderAccountPill(it, content = colors.foregroundMuted, container = colors.groupedCard, modifier = Modifier.widthIn(max = 80.dp))
            }
            if (indicators.persistent) {
                Icon(
                    imageVector = Icons.Rounded.AllInclusive,
                    contentDescription = null,
                    tint = colors.foregroundMuted,
                    modifier = Modifier.size(16.dp),
                )
            }
            indicators.effortLabel?.let { effort ->
                Text(
                    text = effort,
                    style = MaterialTheme.typography.labelMedium,
                    color = colors.foregroundMuted,
                    maxLines = 1,
                )
            }
            indicators.modeLabel?.let { mode ->
                Text(
                    text = mode,
                    style = MaterialTheme.typography.labelMedium,
                    color = colors.foregroundMuted,
                    maxLines = 1,
                )
            }
        }
    }
}
