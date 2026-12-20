package si.goat.mobile.ui.features.thread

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
import si.goat.mobile.core.ComposerAttachment
import si.goat.mobile.core.ComposerModelOption
import si.goat.mobile.core.ComposerSelection
import si.goat.mobile.core.ComposerSuggestion
import si.goat.mobile.core.InlineDecisionState
import si.goat.mobile.core.OutboxMessageItem
import si.goat.mobile.core.OutboxStatus
import si.goat.mobile.ui.adaptive.adaptiveComposerInput
import si.goat.mobile.ui.components.GoatComposerAttachButton
import si.goat.mobile.ui.components.GoatComposerCapsule
import si.goat.mobile.ui.components.GoatComposerFieldText
import si.goat.mobile.ui.components.GoatComposerSendButton
import si.goat.mobile.ui.components.GoatGlyphRenderingMode
import si.goat.mobile.ui.components.GoatProviderGlyph
import si.goat.mobile.ui.components.GoatProviderKind
import si.goat.mobile.ui.components.goatDropShadow
import si.goat.mobile.ui.theme.GoatComposerStyle
import si.goat.mobile.ui.theme.GoatLayout
import si.goat.mobile.ui.theme.GoatRadius
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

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
) {
    val colors = GoatTheme.colors
    val canSend = state.canSend && sendAllowed && sendBlockedReason == null
    val expanded = state.attachments.isNotEmpty() || state.draftText.contains('\n')
    val fieldPlaceholder = placeholder ?: composerPlaceholderText(state, hasPendingApproval = hasPendingApproval)
    val selectedModel = state.availableModels.singleOrNull { it.matchesSelection(state.composerSelection) }
    val showModelTrigger = state.hasSnapshot && state.availableModels.isNotEmpty()

    Box(
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = GoatLayout.ComposerScreenInset)
            .padding(top = 4.dp, bottom = 10.dp),
    ) {
        if (dictation != null && dictationActive) {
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
                            enabled = state.hasSnapshot && !state.isSending,
                        )
                        else -> Spacer(Modifier.width(14.dp))
                    }
                },
                accessory = if (state.attachments.isEmpty()) {
                    null
                } else {
                    {
                        if (attachmentsStrip != null) {
                            Box(modifier = Modifier.padding(horizontal = 10.dp, vertical = 4.dp)) {
                                attachmentsStrip()
                            }
                        } else {
                            Row(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .horizontalScroll(rememberScrollState())
                                    .padding(horizontal = 12.dp, vertical = 6.dp),
                                horizontalArrangement = Arrangement.spacedBy(8.dp),
                            ) {
                                state.attachments.forEach { attachment ->
                                    AttachmentChip(
                                        attachment = attachment,
                                        enabled = !state.isSending,
                                        onRemove = { onRemoveAttachment(attachment.id) },
                                    )
                                }
                            }
                        }
                    }
                },
                field = {
                    GoatComposerFieldText(
                        value = state.draftText,
                        onValueChange = onDraftChange,
                        placeholder = fieldPlaceholder,
                        enabled = state.hasSnapshot && !state.isSending,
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
                                    selection = state.composerSelection,
                                    model = selectedModel,
                                    onClick = onOpenModelPicker,
                                )
                            } else {
                                ComposerCompactModelTrigger(
                                    selection = state.composerSelection,
                                    model = selectedModel,
                                    enabled = state.hasSnapshot && !state.isSending,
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
                    GoatComposerSendButton(
                        canSend = canSend,
                        isRunning = state.isStreaming,
                        onSend = onSend,
                        onStop = onStop,
                        sendContentDescription = sendBlockedReason ?: if (state.isOffline) "Queue message" else "Send message",
                        stopContentDescription = "Stop run",
                        sendIcon = if (state.isOffline) Icons.Rounded.MoveToInbox else Icons.Rounded.ArrowUpward,
                    )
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
            provider = model?.provider,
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

@Composable
private fun AttachmentChip(
    attachment: ComposerAttachment,
    onRemove: () -> Unit,
    enabled: Boolean = true,
) {
    val colors = GoatTheme.colors
    Surface(
        shape = RoundedCornerShape(12.dp),
        color = colors.groupedCard,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
    ) {
        Row(
            modifier = Modifier.padding(start = 10.dp, end = 2.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            Text(
                text = "${attachment.name} (${attachment.sizeLabel})",
                style = MaterialTheme.typography.labelSmall,
                color = colors.foreground,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            IconButton(
                onClick = onRemove,
                enabled = enabled,
                modifier = Modifier.size(GoatTokens.MinTouchTarget),
            ) {
                Icon(
                    imageVector = Icons.Outlined.Close,
                    contentDescription = "Remove attachment",
                    tint = if (enabled) colors.foregroundMuted else colors.foregroundTertiary,
                    modifier = Modifier.size(16.dp),
                )
            }
        }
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
                provider = model?.provider,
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
