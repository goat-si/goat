package si.goat.mobile.features.threads.detail

import si.goat.mobile.core.ffi.QuotedMessage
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
import androidx.compose.ui.layout.FirstBaseline
import androidx.compose.ui.layout.Layout
import androidx.compose.ui.layout.Placeable
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.constrainHeight
import androidx.compose.ui.unit.constrainWidth
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlin.math.roundToInt
import si.goat.mobile.R
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.rpc.ComposerPromptSuggestion
import si.goat.mobile.core.rpc.PromptSuggestionFrameStore
import si.goat.mobile.features.quotes.ComposerQuote
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.ComposerModelOption
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.threads.accountIn
import si.goat.mobile.features.threads.attach.ComposerAttachmentStrip
import si.goat.mobile.features.threads.attach.rememberComposerAttachmentViewer
import si.goat.mobile.features.threads.composer.ThreadComposerInlineField
import si.goat.mobile.features.threads.composer.rememberThreadComposerTokens
import si.goat.mobile.features.adaptive.adaptiveComposerInput
import si.goat.mobile.features.adaptive.goatChatColumn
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
import si.goat.mobile.designsystem.components.rememberComposerLineFit
import si.goat.mobile.designsystem.theme.GoatComposerStyle
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatRadius
import si.goat.mobile.designsystem.theme.GoatTheme

internal fun composerPlaceholder(
    state: ThreadUiState,
    hasPendingApproval: Boolean = false,
): ComposerPlaceholder = when {
    !state.hasSnapshot -> ComposerPlaceholder.CONNECT_HOST
    hasPendingApproval ||
        state.hasPendingApproval ||
        state.items.any { it.approval?.isOpen == true } ->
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
    val quote: QuotedMessage? = null,
    val sendPresentation: ComposerSendPresentation? = null,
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
    quote = state.quote,
    sendPresentation = state.sendPresentation,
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
    onRemoveQuote: () -> Unit = {},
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
        onRemoveQuote = onRemoveQuote,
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
    onRemoveQuote: () -> Unit = {},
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
    val lineFit = rememberComposerLineFit()
    val shownBy = rememberThreadComposerTokens()
    val typedSeveralLines by remember(sync, lineFit, shownBy) { derivedStateOf { lineFit.needsSeveralLines(sync.value.text, shownBy) } }
    val hasSeveralLines = remember(sync, lineFit, shownBy, typedSeveralLines, mentions.body, fieldRevision) {
        Snapshot.withoutReadObservation { lineFit.needsSeveralLines(sync.previewExternal(mentions.body, fieldRevision).text, shownBy) }
    }
    // Also while dictation stands in for the field.
    SideEffect { sync.commitExternal(mentions.body, fieldRevision) }
    val expanded = slice.attachments.isNotEmpty() || mentions.hasChips || slice.quote != null || hasSeveralLines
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
            .goatChatColumn()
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
                accessory = if (slice.attachments.isEmpty() && !mentions.hasChips && slice.quote == null) {
                    null
                } else {
                    {
                        Column {
                            slice.quote?.let { ComposerQuote(it, onRemove = onRemoveQuote.takeUnless { slice.isSending }) }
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
                                            onOpen = rememberComposerAttachmentViewer(slice.attachments),
                                            canRemove = !slice.isSending,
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
                            onTextLayout = { lineFit.onTextLayout(it, expanded) },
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
                            ComposerCompactModelTrigger(
                                selection = slice.composerSelection,
                                model = selectedModel,
                                enabled = slice.hasSnapshot && !slice.isSending,
                                onClick = onOpenModelPicker,
                                modifier = Modifier.weight(1f, fill = false),
                                expanded = expanded,
                            )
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
                        val (resolvedSendIcon, resolvedSendLabel) = si.goat.mobile.features.threads.composer.resolveComposerSendVisual(
                            presentation = slice.sendPresentation,
                            isOffline = slice.isOffline,
                            sendBlockedReason = slice.sendBlockedReason,
                        )
                        GoatComposerSendButton(
                            canSend = slice.canSend,
                            isRunning = slice.isStreaming,
                            onSend = onSend,
                            onStop = onStop,
                            sendContentDescription = resolvedSendLabel,
                            stopContentDescription = ComposerCopy.stopRunA11y(),
                            sendIcon = resolvedSendIcon,
                        )
                    }
                },
            )
        }
    }
}

/**
 * Monochrome model trigger of the three [GoatComposerCapsule] composers (ThreadDetail, BotChat, NewTaskDraft):
 * `[bolt?] [provider glyph] [infinity?] ⌄` in the small capsule, and `[bolt?] [provider glyph] [model] [effort or infinity] ⌄` in the
 * tall one ([expanded]). The provider and the account are never written: the glyph says the one and its dot the other. TalkBack reads
 * the model, the account and the effort in both.
 *
 * In a rail [modifier] is a weight without fill: a long name then shortens before the microphone beside it gives way.
 */
@Composable
internal fun ComposerCompactModelTrigger(
    selection: ComposerSelection,
    model: ComposerModelOption?,
    enabled: Boolean,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    expanded: Boolean = false,
) {
    val colors = GoatTheme.colors
    val indicators = composerChipIndicators(selection, model).let { shown -> shown.copy(effortLabel = shown.effortLabel?.let { effortLevelText(it) }) }
    val name = if (selection.modelId.isBlank() && selection.modelLabel == ComposerSelection().modelLabel) null
    else selection.modelLabel.ifBlank { model?.label ?: selection.modelId }
    val description = composerModelButtonDescription(name, indicators, model?.accountIn(selection)?.accountNameIfShared())
    val tint = if (enabled) colors.foreground else colors.foregroundTertiary
    val button = modifier
        .height(GoatLayout.MinTouchTarget)
        .widthIn(min = GoatLayout.MinTouchTarget)
        .clip(RoundedCornerShape(12.dp))
        .semantics(mergeDescendants = true) { contentDescription = description }
        .clickable(enabled = enabled, role = Role.Button, onClick = onClick)
    val mark: @Composable () -> Unit = {
        repeat(indicators.speedBolts) { Icon(Icons.Rounded.Bolt, contentDescription = null, tint = tint, modifier = Modifier.size(13.dp)) }
        ProviderAccountGlyph(model, selection, size = 18.dp, tint = tint)
    }
    val persistent: @Composable () -> Unit = {
        if (indicators.persistent) Icon(Icons.Rounded.AllInclusive, contentDescription = null, tint = colors.foregroundMuted, modifier = Modifier.size(14.dp))
    }
    val chevron: @Composable () -> Unit = {
        Icon(Icons.Rounded.KeyboardArrowDown, contentDescription = null, tint = colors.foregroundMuted, modifier = Modifier.size(16.dp))
    }
    if (expanded) {
        ComposerModelPhrase(name ?: stringResource(R.string.b23_task_choose_model), indicators.effortLabel, tint, mark, persistent, chevron, button)
        return
    }
    Row(
        modifier = button.padding(horizontal = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(3.dp, Alignment.CenterHorizontally),
    ) {
        mark()
        persistent()
        chevron()
    }
}

/**
 * The tall button on one line: [mark], the model, its effort, [persistent] and [chevron]. The model shortens when they do not all fit, but
 * not below [READABLE_NAME_EMS]. Before that the effort is left out, and in a very narrow window (split screen, a cover display) then the
 * chevron, the infinity glyph and the provider's mark. TalkBack reads all of it either way.
 */
@Composable
private fun ComposerModelPhrase(
    name: String,
    effort: String?,
    color: Color,
    mark: @Composable () -> Unit,
    persistent: @Composable () -> Unit,
    chevron: @Composable () -> Unit,
    modifier: Modifier,
) {
    val nameStyle = MaterialTheme.typography.labelLarge
    val parts = Arrangement.spacedBy(3.dp)
    Layout(
        content = {
            Text(name, style = nameStyle, color = color, maxLines = 1, overflow = TextOverflow.Ellipsis)
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = parts) { mark() }
            Row { persistent() }
            Row { chevron() }
            if (effort != null) {
                Text(effort, style = MaterialTheme.typography.labelMedium, color = GoatTheme.colors.foregroundMuted, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
        },
        modifier = modifier,
    ) { measurables, constraints ->
        val gap = 3.dp.roundToPx()
        val nameWidth = measurables[0].maxIntrinsicWidth(Constraints.Infinity)
        val readable = minOf(nameWidth, (nameStyle.fontSize.toPx() * READABLE_NAME_EMS).roundToInt())
        val (markP, persistentP, chevronP) = measurables.subList(1, 4).map { it.measure(Constraints()) }
        // Only what has a width takes a gap. The name stands a little further from the mark than the rest from each other.
        fun taken(part: Placeable, space: Int = gap) = if (part.width > 0) part.width + space else 0
        val full = if (constraints.hasBoundedWidth) constraints.maxWidth else Constraints.Infinity
        var side = 8.dp.roundToPx()
        val shown = mutableListOf(markP, persistentP, chevronP)
        fun room(): Int {
            val left = if (full == Constraints.Infinity) full else full - 2 * side - shown.sumOf { taken(it, if (it === markP) 2 * gap else gap) }
            return minOf(left, ModelPhraseMaxWidth.roundToPx())
        }
        for (part in listOf(chevronP, persistentP, markP)) if (room() < readable) shown -= part
        if (room() < readable) side = 2.dp.roundToPx()
        val space = room().coerceAtLeast(0)

        val between = 4.dp.roundToPx()
        val effortP = measurables.getOrNull(4)?.let {
            val width = it.maxIntrinsicWidth(Constraints.Infinity)
            val fits = width <= maxOf(space - nameWidth - between, space * 3 / 5) && space - between - width >= readable
            if (fits) it.measure(Constraints(maxWidth = space)) else null
        }
        val nameP = measurables[0].measure(Constraints(maxWidth = (space - (effortP?.let { it.width + between } ?: 0)).coerceAtLeast(0)))
        val content = nameP.width + (effortP?.let { it.width + between } ?: 0) + shown.sumOf { taken(it, if (it === markP) 2 * gap else gap) }
        val width = constraints.constrainWidth(content + 2 * side)
        val height = constraints.constrainHeight(maxOf(nameP.height, markP.height, chevronP.height))
        layout(width, height) {
            var x = (width - content) / 2
            fun place(part: Placeable, before: Int = 0, after: Int = 0) {
                if (part !in shown || part.width == 0) return
                part.placeRelative(x + before, (height - part.height) / 2)
                x += before + part.width + after
            }
            place(markP, after = 2 * gap)
            val nameY = (height - nameP.height) / 2
            nameP.placeRelative(x, nameY)
            x += nameP.width
            effortP?.let {
                it.placeRelative(x + between, nameY + nameP[FirstBaseline] - it[FirstBaseline])
                x += between + it.width
            }
            place(persistentP, before = gap)
            place(chevronP, before = gap)
        }
    }
}

/**
 * As much of a model name as tells it from the others, about "Gemi…", in heights of its letters. Android enlarges small text more than
 * large sizes, so a width in sp would not grow with the letters.
 */
private const val READABLE_NAME_EMS = 3.4f

/** Keeps the button short on a tablet. */
private val ModelPhraseMaxWidth = 232.dp

/**
 * Composer chip indicators (DESIGN.md §5.1, PHIL-02 "Default Is Silent").
 *
 * The chip shows the model, its effort, a bolt only for Fast (two for Ultrafast) and an infinity
 * glyph only while Persistent is on (it replaces the effort label). Standard and the model's
 * default mode show nothing extra. A non-default mode such as Plan is said by TalkBack and not written.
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

/** What TalkBack reads for the model button: the model, the account when its provider has several, the speed, the effort and the mode. */
@Composable
private fun composerModelButtonDescription(name: String?, indicators: ComposerChipIndicators, accountName: String?): String {
    if (name == null) return stringResource(R.string.b23_task_choose_model)
    val parts = listOfNotNull(
        stringResource(R.string.b33_model_name, name),
        accountName,
        when (indicators.speedBolts) {
            1 -> stringResource(R.string.b33_model_fast)
            2 -> stringResource(R.string.b33_model_ultrafast)
            else -> null
        },
        if (indicators.persistent) stringResource(R.string.b30_picker_persistent) else null,
        indicators.effortLabel?.let { stringResource(R.string.b33_model_effort, it) },
        indicators.modeLabel?.let { stringResource(R.string.b33_model_mode, it) },
    )
    return stringResource(R.string.b33_model_button, parts.joinToString(", "), stringResource(R.string.b33_model_change))
}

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
