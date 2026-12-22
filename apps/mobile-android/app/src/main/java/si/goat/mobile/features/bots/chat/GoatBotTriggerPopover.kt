package si.goat.mobile.features.bots.chat

import si.goat.mobile.features.threads.detail.ComposerContextWireCodec
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.ChatBubbleOutline
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material.icons.outlined.Dns
import androidx.compose.material.icons.outlined.SmartToy
import androidx.compose.material.icons.outlined.Terminal
import androidx.compose.material.icons.outlined.Widgets
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.em
import androidx.compose.ui.unit.sp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.CoroutineScope
import java.util.Locale
import si.goat.mobile.core.auth.NewTaskContextWireRecord
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.designsystem.components.goatDropShadow
import si.goat.mobile.designsystem.theme.GoatComposerStyle
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

/** Dismissible `"To <bot>"` chip rendered above `GoatBotComposerBar` (RN `GoatBotAnsweringChip.tsx`). */
@Composable
internal fun GoatBotTargetChip(
    target: GoatBotComposerTarget,
    onClear: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    Surface(
        modifier = modifier,
        shape = CircleShape,
        color = colors.groupedCard,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        tonalElevation = 0.dp,
        shadowElevation = 0.dp,
    ) {
        Row(
            modifier = Modifier
                .heightIn(min = 34.dp)
                .padding(start = 10.dp, end = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Icon(
                imageVector = Icons.Outlined.SmartToy,
                contentDescription = null,
                tint = colors.foregroundMuted,
                modifier = Modifier.size(15.dp),
            )
            Text(
                text = "To ${target.name}",
                style = MaterialTheme.typography.labelLarge,
                color = colors.foreground,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.semantics { contentDescription = "Sending to ${target.name}" },
            )
            Box(
                modifier = Modifier
                    .size(32.dp)
                    .clip(CircleShape)
                    .clickable(role = Role.Button, onClick = onClear)
                    .semantics { contentDescription = "Stop sending to ${target.name}" },
                contentAlignment = Alignment.Center,
            ) {
                Icon(
                    imageVector = Icons.Outlined.Close,
                    contentDescription = null,
                    tint = colors.foregroundMuted,
                    modifier = Modifier.size(14.dp),
                )
            }
        }
    }
}

/** Sectioned floating `$` / `@` / `/` popover above `GoatBotComposerBar` (`W5-P1-1`). */
@Composable
internal fun GoatBotTriggerPopover(
    sections: List<GoatBotSuggestionSection>,
    onSelect: (GoatBotSuggestionRow) -> Unit,
    onDismiss: () -> Unit,
    modifier: Modifier = Modifier,
) {
    if (sections.isEmpty()) return
    val colors = GoatTheme.colors
    val shape = RoundedCornerShape(16.dp)
    val shadowAlpha = if (colors.isDark) GoatComposerStyle.ShadowAlphaDark else GoatComposerStyle.ShadowAlphaLight
    val shadowRadius = if (colors.isDark) GoatComposerStyle.ShadowRadiusDark else GoatComposerStyle.ShadowRadiusLight

    Box(
        modifier = modifier
            .fillMaxWidth()
            .goatDropShadow(
                shape = shape,
                color = Color.Black.copy(alpha = shadowAlpha),
                radius = shadowRadius,
                offsetY = 2.dp,
            )
            .clip(shape)
            .background(colors.card, shape)
            .border(GoatTokens.BorderWidth, colors.border, shape),
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(max = 220.dp)
                .verticalScroll(rememberScrollState()),
        ) {
            sections.forEachIndexed { sectionIndex, section ->
                if (sectionIndex > 0) {
                    HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)
                }
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(start = 14.dp, end = if (sectionIndex == 0) 4.dp else 14.dp, top = 8.dp, bottom = 4.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Text(
                        text = section.title.uppercase(Locale.ROOT),
                        color = colors.foregroundMuted,
                        fontSize = 12.sp,
                        fontWeight = FontWeight.Bold,
                        letterSpacing = 0.06.em,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.weight(1f).semantics { heading() },
                    )
                    if (sectionIndex == 0) {
                        Box(
                            modifier = Modifier
                                .size(GoatTokens.MinTouchTarget)
                                .clip(CircleShape)
                                .clickable(role = Role.Button, onClick = onDismiss)
                                .semantics { contentDescription = "Dismiss suggestions" },
                            contentAlignment = Alignment.Center,
                        ) {
                            Icon(
                                imageVector = Icons.Outlined.Close,
                                contentDescription = null,
                                tint = colors.foregroundMuted,
                                modifier = Modifier.size(16.dp),
                            )
                        }
                    }
                }
                section.rows.forEachIndexed { rowIndex, row ->
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .heightIn(min = GoatTokens.MinTouchTarget)
                            .clickable(role = Role.Button) { onSelect(row) }
                            .padding(horizontal = 14.dp, vertical = 10.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(10.dp),
                    ) {
                        Icon(
                            imageVector = botSuggestionIcon(row.kind),
                            contentDescription = null,
                            tint = colors.foregroundMuted,
                            modifier = Modifier.size(16.dp),
                        )
                        Text(
                            text = row.title,
                            color = colors.foreground,
                            fontSize = 15.sp,
                            fontWeight = FontWeight.Medium,
                            maxLines = 1,
                        )
                        if (row.description.isNotBlank()) {
                            Text(
                                text = row.description,
                                color = colors.foregroundMuted,
                                fontSize = 12.sp,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                                modifier = Modifier.weight(1f),
                            )
                        } else {
                            Spacer(modifier = Modifier.weight(1f))
                        }
                    }
                    if (rowIndex < section.rows.lastIndex) {
                        HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)
                    }
                }
            }
        }
    }
}

private fun botSuggestionIcon(kind: GoatBotSuggestionKind): ImageVector = when (kind) {
    GoatBotSuggestionKind.BOT -> Icons.Outlined.SmartToy
    GoatBotSuggestionKind.MACHINE -> Icons.Outlined.Dns
    GoatBotSuggestionKind.THREAD -> Icons.Outlined.ChatBubbleOutline
    GoatBotSuggestionKind.SKILL -> Icons.Outlined.Widgets
    GoatBotSuggestionKind.COMMAND -> Icons.Outlined.Terminal
}

internal class GoatBotComposerTriggerController(
    val sections: List<GoatBotSuggestionSection>,
    val targetBot: GoatBotComposerTarget?,
    val triggerRevision: Long,
    val isSendingWithContext: Boolean,
    val onTextEdited: (String) -> Unit,
    val onSelectRow: (GoatBotSuggestionRow) -> Unit,
    val onDismissPopover: () -> Unit,
    val onClearTargetBot: () -> Unit,
    val onDispatchSend: () -> Unit,
)

@Composable
internal fun rememberGoatBotComposerTriggerController(
    slice: GoatBotComposerRenderSlice,
    viewModel: GoatBotFullViewModel,
    coreClient: GoatCoreClient?,
    @Suppress("UNUSED_PARAMETER") scope: CoroutineScope,
): GoatBotComposerTriggerController {
    var cursor by remember(slice.conversationKey) { mutableIntStateOf(slice.composerText.length) }
    var lastObservedText by remember(slice.conversationKey) { mutableStateOf(slice.composerText) }
    var triggerRevision by remember(slice.conversationKey) { mutableLongStateOf(0L) }
    var dismissedTriggerKey by remember(slice.conversationKey) { mutableStateOf<String?>(null) }
    var targetBot by remember(slice.conversationKey) { mutableStateOf<GoatBotComposerTarget?>(null) }
    var stagedThreads by remember(slice.conversationKey) { mutableStateOf<List<NewTaskContextWireRecord.Thread>>(emptyList()) }
    var triggerSources by remember(slice.environmentId, slice.botId) { mutableStateOf(GoatBotTriggerSources(currentBotId = slice.botId)) }
    var lastSendGen by remember(slice.conversationKey) { mutableIntStateOf(slice.sendGeneration) }

    // Clear target chip & staged context only once a send actually succeeds (sendGeneration advances).
    LaunchedEffect(slice.sendGeneration) {
        if (slice.sendGeneration != lastSendGen) {
            lastSendGen = slice.sendGeneration
            targetBot = null
            stagedThreads = emptyList()
        }
    }

    // Observe version counter so already-mounted composers pick up MemoryDetails drafts without losing occupied drafts.
    val pendingDraftVersion by GoatBotPendingDraftBridge.version.collectAsStateWithLifecycle()
    LaunchedEffect(slice.environmentId, pendingDraftVersion) {
        val stagedDraft = GoatBotPendingDraftBridge.peek(slice.environmentId) ?: return@LaunchedEffect
        if (viewModel.tryApplyDraft(stagedDraft, showOccupiedAlert = true)) {
            GoatBotPendingDraftBridge.consumeIfMatches(slice.environmentId, stagedDraft)
            cursor = stagedDraft.length
            lastObservedText = stagedDraft
            triggerRevision += 1L
        }
    }

    if (slice.composerText != lastObservedText) {
        cursor = GoatBotTriggerEngine.caretAfterEdit(lastObservedText, slice.composerText)
        lastObservedText = slice.composerText
    }
    val detectedTrigger = remember(slice.composerText, cursor, slice.canSend) {
        if (!slice.canSend) null else GoatBotTriggerEngine.detect(slice.composerText, cursor)
    }
    val triggerKey = detectedTrigger?.let { "${it.kind}:${it.rangeStart}:${it.query}" }
    if (triggerKey == null && dismissedTriggerKey != null) dismissedTriggerKey = null
    val activeTrigger = if (triggerKey != null && triggerKey == dismissedTriggerKey) null else detectedTrigger

    LaunchedEffect(coreClient, slice.environmentId, slice.botId, activeTrigger != null) {
        if (coreClient != null) {
            triggerSources = loadBotTriggerSourcesFromClient(coreClient, slice.environmentId, slice.botId)
        }
    }
    val sections = remember(activeTrigger, triggerSources, slice.availableModels.isNotEmpty(), slice.canResetSession) {
        GoatBotTriggerEngine.buildSections(
            trigger = activeTrigger,
            sources = triggerSources,
            canOpenModel = slice.availableModels.isNotEmpty(),
            canClear = slice.canResetSession,
        )
    }

    return GoatBotComposerTriggerController(
        sections = if (activeTrigger != null) sections else emptyList(),
        targetBot = targetBot,
        triggerRevision = triggerRevision,
        isSendingWithContext = false,
        onTextEdited = { updated ->
            cursor = GoatBotTriggerEngine.caretAfterEdit(slice.composerText, updated)
            lastObservedText = updated
            dismissedTriggerKey = null
            viewModel.updateComposer(updated)
        },
        onSelectRow = select@{ row ->
            val trigger = activeTrigger ?: return@select
            when (row.action) {
                GoatBotSuggestionAction.CLEAR -> {
                    val (nextText, nextCursor) = GoatBotTriggerEngine.applySuggestion(slice.composerText, trigger, row)
                    cursor = nextCursor
                    lastObservedText = nextText
                    triggerRevision += 1L
                    viewModel.updateComposer(nextText)
                    viewModel.resetSession()
                }
                GoatBotSuggestionAction.MODEL -> {
                    val (nextText, nextCursor) = GoatBotTriggerEngine.applySuggestion(slice.composerText, trigger, row)
                    cursor = nextCursor
                    lastObservedText = nextText
                    triggerRevision += 1L
                    viewModel.updateComposer(nextText)
                    viewModel.openModelPicker()
                }
                null -> {
                    if (row.botTarget != null) {
                        targetBot = if (row.botTarget.botId == slice.botId) null else row.botTarget
                    }
                    row.threadRecord?.let { rec ->
                        stagedThreads = (stagedThreads.filterNot { it.threadId == rec.threadId } + rec).takeLast(16)
                    }
                    val (nextText, nextCursor) = GoatBotTriggerEngine.applySuggestion(slice.composerText, trigger, row)
                    cursor = nextCursor
                    lastObservedText = nextText
                    triggerRevision += 1L
                    dismissedTriggerKey = null
                    viewModel.updateComposer(nextText)
                }
            }
        },
        onDismissPopover = { dismissedTriggerKey = triggerKey },
        onClearTargetBot = { targetBot = null },
        onDispatchSend = send@{
            if (slice.isSending || !slice.canSubmit) return@send
            val (syncBots, syncMachines) = resolveSyncBotAddressRoster(coreClient, triggerSources)
            val typed = if (targetBot == null) {
                GoatBotTriggerEngine.readTypedBotAddress(
                    text = slice.composerText,
                    bots = syncBots,
                    currentBotId = slice.botId,
                    machines = syncMachines,
                )
            } else {
                GoatBotTypedAddress.None
            }
            if (typed is GoatBotTypedAddress.Unknown) {
                viewModel.reportAttachmentError("No active bot or machine matches ${typed.handle}.")
                return@send
            }
            val effectiveTarget = targetBot ?: (typed as? GoatBotTypedAddress.Bot)?.target
            val outgoingText = if (typed is GoatBotTypedAddress.Bot) typed.text else slice.composerText
            if (effectiveTarget != null && outgoingText.trim().isEmpty() && slice.attachments.isEmpty()) {
                viewModel.reportAttachmentError("Write a message to send to ${effectiveTarget.name}.")
                return@send
            }
            if (effectiveTarget != null && slice.activeThreadId.isNullOrBlank()) {
                viewModel.reportAttachmentError("Cannot address ${effectiveTarget.name} until this bot session is ready.")
                return@send
            }
            val contextRecords = buildBotSendContextRecords(effectiveTarget, outgoingText, stagedThreads)
            if (contextRecords.length() > 0 || typed is GoatBotTypedAddress.Bot) {
                if (effectiveTarget != null && coreClient == null) {
                    viewModel.reportAttachmentError("Addressing ${effectiveTarget.name} requires a connected host.")
                    return@send
                }
                GoatBotSendContextBridge.stage(
                    environmentId = slice.environmentId,
                    threadId = slice.activeThreadId,
                    contextRecords = contextRecords,
                    overrideText = if (typed is GoatBotTypedAddress.Bot) ComposerContextWireCodec.expandCapabilityMentionsForSend(outgoingText) else null,
                )
            } else {
                GoatBotSendContextBridge.clear(
                    environmentId = slice.environmentId,
                    threadId = slice.activeThreadId,
                )
            }
            viewModel.send()
        },
    )
}
