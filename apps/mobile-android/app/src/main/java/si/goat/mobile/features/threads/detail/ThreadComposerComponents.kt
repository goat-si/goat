package si.goat.mobile.features.threads.detail

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material.icons.outlined.Refresh
import androidx.compose.material.icons.rounded.AllInclusive
import androidx.compose.material.icons.rounded.ArrowUpward
import androidx.compose.material.icons.rounded.Bolt
import androidx.compose.material.icons.rounded.KeyboardArrowDown
import androidx.compose.material.icons.rounded.MoveToInbox
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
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
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.ComposerModelOption
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.threads.ComposerSuggestion
import si.goat.mobile.features.threads.InlineDecisionState
import si.goat.mobile.features.threads.OutboxMessageItem
import si.goat.mobile.features.threads.OutboxStatus
import si.goat.mobile.features.threads.attach.ComposerAttachmentStrip
import si.goat.mobile.features.adaptive.adaptiveComposerInput
import si.goat.mobile.features.voice.live.ThreadLiveVoiceTriggerButton
import si.goat.mobile.features.voice.live.shouldShowThreadLiveVoiceTrigger
import si.goat.mobile.designsystem.components.GoatComposerAttachButton
import si.goat.mobile.designsystem.components.GoatComposerCapsule
import si.goat.mobile.designsystem.components.GoatComposerFieldText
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

@Composable
internal fun OutboxQueueSection(
    items: List<OutboxMessageItem>,
    onRetry: (String) -> Unit,
    onCancel: (String) -> Unit,
) {
    val colors = GoatTheme.colors
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(max = 140.dp)
            .verticalScroll(rememberScrollState())
            .padding(horizontal = 12.dp, vertical = 6.dp),
        verticalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        items.forEach { item ->
            val isFailed = item.status == OutboxStatus.FAILED
            Surface(
                shape = RoundedCornerShape(12.dp),
                color = if (isFailed) colors.dangerSurface else colors.warningSurface,
                border = BorderStroke(
                    GoatTokens.BorderWidth,
                    if (isFailed) colors.dangerBorder else colors.warningBorder,
                ),
                modifier = Modifier.fillMaxWidth(),
            ) {
                Row(
                    modifier = Modifier.padding(horizontal = 12.dp, vertical = 8.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Column(modifier = Modifier.weight(1f)) {
                        Text(
                            text = if (isFailed) "Delivery failed" else "Queued in offline outbox",
                            style = MaterialTheme.typography.labelMedium,
                            color = if (isFailed) colors.danger else colors.warning,
                        )
                        Text(
                            text = item.errorReason ?: item.text,
                            style = MaterialTheme.typography.bodySmall,
                            color = colors.foreground,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                    }
                    IconButton(
                        onClick = { onRetry(item.id) },
                        modifier = Modifier.size(GoatTokens.MinTouchTarget),
                    ) {
                        Icon(
                            imageVector = Icons.Outlined.Refresh,
                            contentDescription = "Retry queued message",
                            tint = colors.foreground,
                            modifier = Modifier.size(18.dp),
                        )
                    }
                    IconButton(
                        onClick = { onCancel(item.id) },
                        modifier = Modifier.size(GoatTokens.MinTouchTarget),
                    ) {
                        Icon(
                            imageVector = Icons.Outlined.Close,
                            contentDescription = "Cancel queued message",
                            tint = colors.foregroundMuted,
                            modifier = Modifier.size(18.dp),
                        )
                    }
                }
            }
        }
    }
}

@Composable
internal fun ComposerAutocompletePanel(
    suggestions: List<ComposerSuggestion>,
    onSelect: (ComposerSuggestion) -> Unit,
) {
    val colors = GoatTheme.colors
    Surface(
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(max = 168.dp)
            .padding(horizontal = 12.dp, vertical = 4.dp),
    ) {
        Column(
            modifier = Modifier
                .verticalScroll(rememberScrollState())
                .padding(6.dp),
        ) {
            suggestions.take(4).forEach { item ->
                Surface(
                    onClick = { onSelect(item) },
                    shape = RoundedCornerShape(10.dp),
                    color = colors.card,
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(min = GoatTokens.MinTouchTarget),
                ) {
                    Column(
                        modifier = Modifier.padding(horizontal = 10.dp, vertical = 8.dp),
                        verticalArrangement = Arrangement.spacedBy(2.dp),
                    ) {
                        Text(
                            text = item.title,
                            style = MaterialTheme.typography.labelLarge,
                            color = colors.foreground,
                        )
                        Text(
                            text = item.subtitle,
                            style = MaterialTheme.typography.bodySmall,
                            color = colors.foregroundMuted,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                    }
                }
            }
        }
    }
}

internal fun composerPlaceholderText(
    state: ThreadUiState,
    hasPendingApproval: Boolean = false,
): String = when {
    !state.hasSnapshot -> "Connect a host to message"
    hasPendingApproval ||
        state.hasPendingApproval ||
        state.items.any { it.approval?.decisionState == InlineDecisionState.PENDING } -> "Decline with feedback"
    else -> "Ask anything"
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
    val isSending: Boolean,
    val isStreaming: Boolean,
    val isOffline: Boolean,
    val canSend: Boolean,
    val sendAllowed: Boolean = true,
    val composerSelection: ComposerSelection,
    val availableModels: List<ComposerModelOption>,
    val placeholder: String,
    val sendBlockedReason: String?,
    val dictationActive: Boolean,
    val hasVisiblePopover: Boolean = false,
)

internal fun buildThreadComposerRenderSlice(
    state: ThreadUiState,
    sendAllowed: Boolean,
    sendBlockedReason: String?,
    placeholderOverride: String?,
    hasPendingApproval: Boolean,
    dictationActive: Boolean,
): ThreadComposerRenderSlice = ThreadComposerRenderSlice(
    threadId = state.threadId,
    draftText = state.draftText,
    attachments = state.attachments,
    hasSnapshot = state.hasSnapshot,
    isSending = state.isSending,
    isStreaming = state.isStreaming,
    isOffline = state.isOffline,
    canSend = state.canSend && sendAllowed && sendBlockedReason == null,
    sendAllowed = sendAllowed,
    composerSelection = state.composerSelection,
    availableModels = state.availableModels,
    placeholder = placeholderOverride ?: composerPlaceholderText(state, hasPendingApproval = hasPendingApproval),
    sendBlockedReason = sendBlockedReason,
    dictationActive = dictationActive,
    hasVisiblePopover = state.popoverState?.isVisible == true,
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
    placeholder: String? = null,
    hasPendingApproval: Boolean = false,
    onStartLiveVoice: (() -> Unit)? = null,
    liveVoiceActive: Boolean = false,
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
    )
}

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
) {
    val colors = GoatTheme.colors
    val revisionTracker = remember(slice.threadId) {
        ThreadComposerExternalRevisionTracker(
            initialSending = slice.isSending,
            initialPopoverVisible = slice.hasVisiblePopover,
            initialDraftText = slice.draftText,
        )
    }
    val effectiveRevision = revisionTracker.previewRevision(
        isSending = slice.isSending,
        hasVisiblePopover = slice.hasVisiblePopover,
        draftText = slice.draftText,
    )
    SideEffect {
        revisionTracker.commit(
            isSending = slice.isSending,
            hasVisiblePopover = slice.hasVisiblePopover,
            draftText = slice.draftText,
        )
    }
    val expanded = slice.attachments.isNotEmpty() || slice.draftText.contains('\n')
    val selectedModel = remember(slice.availableModels, slice.composerSelection) {
        ComposerModelOption.resolve(
            models = slice.availableModels,
            modelId = slice.composerSelection.modelId,
            providerInstanceId = slice.composerSelection.providerInstanceId,
        )
    }
    val showModelTrigger = slice.hasSnapshot && slice.availableModels.isNotEmpty()

    Box(
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = GoatLayout.ComposerScreenInset)
            .padding(top = 4.dp, bottom = 10.dp),
    ) {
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
                accessory = if (slice.attachments.isEmpty()) {
                    null
                } else {
                    {
                        if (attachmentsStrip != null) {
                            Box(modifier = Modifier.padding(horizontal = 10.dp, vertical = 4.dp)) {
                                attachmentsStrip()
                            }
                        } else {
                            Box(modifier = Modifier.padding(horizontal = 10.dp, vertical = 4.dp)) {
                                ComposerAttachmentStrip(
                                    attachments = slice.attachments,
                                    onRemove = { id -> if (!slice.isSending) onRemoveAttachment(id) },
                                )
                            }
                        }
                    }
                },
                field = {
                    GoatComposerFieldText(
                        value = slice.draftText,
                        onValueChange = onDraftChange,
                        placeholder = slice.placeholder,
                        enabled = slice.hasSnapshot && !slice.isSending,
                        externalRevision = effectiveRevision,
                        resetKey = slice.threadId,
                        // Lane A10 hook: composer focus is "composer editing" for the split's soft-keyboard rule.
                        modifier = Modifier.adaptiveComposerInput(),
                    )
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
                                )
                            } else {
                                ComposerCompactModelTrigger(
                                    selection = slice.composerSelection,
                                    model = selectedModel,
                                    enabled = slice.hasSnapshot && !slice.isSending,
                                    onClick = onOpenModelPicker,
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
                        hasAttachments = slice.attachments.isNotEmpty(),
                        isStreaming = slice.isStreaming,
                        dictationActive = slice.dictationActive,
                        hasLiveVoice = onStartLiveVoice != null,
                    )
                    if (showLiveVoice && onStartLiveVoice != null) {
                        ThreadLiveVoiceTriggerButton(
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
                            sendContentDescription = slice.sendBlockedReason ?: if (slice.isOffline) "Queue message" else "Send message",
                            stopContentDescription = "Stop run",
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
    val description = composerChipAccessibilityLabel(selection, indicators)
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
        GoatProviderGlyph(
            provider = model?.provider ?: selection.providerInstanceId,
            modelId = selection.modelId,
            size = 18.dp,
            renderingMode = GoatGlyphRenderingMode.MONOCHROME,
            tint = tint,
        )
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
        ComposerModeSemantics.isPersistent(selection.effort)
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
): String = buildList {
    add("Model " + selection.modelLabel)
    when (indicators.speedBolts) {
        1 -> add("Fast")
        2 -> add("Ultrafast")
    }
    if (indicators.persistent) add("Persistent")
    indicators.effortLabel?.let { add("Effort " + it) }
    indicators.modeLabel?.let { add("Mode " + it) }
}.joinToString(", ") + ". Change model and effort"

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
) {
    val colors = GoatTheme.colors
    val indicators = composerChipIndicators(selection, model)
    val description = composerChipAccessibilityLabel(selection, indicators)
    Surface(
        onClick = onClick,
        shape = RoundedCornerShape(12.dp),
        color = Color.Transparent,
        contentColor = colors.foreground,
        modifier = Modifier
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
            GoatProviderGlyph(
                provider = model?.provider ?: selection.providerInstanceId,
                modelId = selection.modelId,
                size = 16.dp,
                renderingMode = GoatGlyphRenderingMode.MONOCHROME,
                tint = colors.foreground,
            )
            Text(
                text = selection.modelLabel,
                style = MaterialTheme.typography.labelLarge,
                color = colors.foreground,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.widthIn(max = 168.dp),
            )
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
