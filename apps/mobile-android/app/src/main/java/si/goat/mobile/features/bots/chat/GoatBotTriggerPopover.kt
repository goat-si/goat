package si.goat.mobile.features.bots.chat

import si.goat.mobile.R
import si.goat.mobile.designsystem.l10n.threadCopy
import si.goat.mobile.features.threads.detail.ComposerContextWire
import si.goat.mobile.features.threads.detail.CrossThreadBot
import si.goat.mobile.features.threads.detail.CrossThreadBotFace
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
import androidx.compose.ui.platform.LocalContext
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
import si.goat.mobile.features.threads.detail.ComposerContextWireRecord
import si.goat.mobile.core.ffi.DirectCrossThreadUniFfi
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.designsystem.components.goatDropShadow
import si.goat.mobile.designsystem.theme.GoatComposerStyle
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.threads.agents.composerMenuHeading
import si.goat.mobile.features.threads.detail.threadLine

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
    val copy = threadCopy()
    val dismiss = copy("Dismiss suggestions")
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
                        text = composerMenuHeading(section.title).uppercase(Locale.ROOT),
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
                                .semantics { contentDescription = dismiss },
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
                        if (row.face != null) {
                            CrossThreadBotFace(row.face, 18.dp)
                        } else {
                            Icon(
                                imageVector = botSuggestionIcon(row.kind),
                                contentDescription = null,
                                tint = colors.foregroundMuted,
                                modifier = Modifier.size(16.dp),
                            )
                        }
                        Text(
                            text = row.title,
                            color = colors.foreground,
                            fontSize = 15.sp,
                            fontWeight = FontWeight.Medium,
                            maxLines = 1,
                        )
                        if (row.description.isNotBlank()) {
                            Text(
                                text = when (row.kind) {
                                    GoatBotSuggestionKind.COMMAND, GoatBotSuggestionKind.SKILL -> copy.message(row.description)
                                    GoatBotSuggestionKind.MACHINE -> copy.phrase(row.description)
                                    else -> copy.threadLine(row.description)
                                },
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
    val targetFace: CrossThreadBot?,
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
    // Kept beside the text by the view model: a target of its own would be lost while the text stays.
    val targetBot = slice.target
    val resources = LocalContext.current.resources
    var stagedThreads by remember(slice.conversationKey) { mutableStateOf<List<ComposerContextWireRecord.Thread>>(emptyList()) }
    var triggerSources by remember(slice.environmentId, slice.botId) { mutableStateOf(GoatBotTriggerSources(currentBotId = slice.botId)) }
    var lastSendGen by remember(slice.conversationKey) { mutableIntStateOf(slice.sendGeneration) }

    // Clear target chip & staged context only once a send actually succeeds (sendGeneration advances).
    LaunchedEffect(slice.sendGeneration) {
        if (slice.sendGeneration != lastSendGen) {
            lastSendGen = slice.sendGeneration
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
    // Clearing would reset this chat's bot while the text is written to another one.
    val canClear = slice.canResetSession && targetBot == null && !slice.editsQueued
    val sections = remember(activeTrigger, triggerSources, slice.availableModels.isNotEmpty(), canClear, slice.addressesBots) {
        GoatBotTriggerEngine.buildSections(
            trigger = activeTrigger,
            sources = if (slice.addressesBots) triggerSources else triggerSources.copy(bots = emptyList()),
            canOpenModel = slice.availableModels.isNotEmpty(),
            canClear = canClear,
        )
    }

    return GoatBotComposerTriggerController(
        sections = if (activeTrigger != null) sections else emptyList(),
        targetBot = targetBot,
        targetFace = remember(targetBot, triggerSources, coreClient) {
            targetBot?.let { target -> resolveSyncBotAddressRoster(coreClient, triggerSources, slice.environmentId).first.firstOrNull { it.botId == target.botId }?.face }
        },
        triggerRevision = triggerRevision,
        isSendingWithContext = false,
        onTextEdited = { updated ->
            cursor = GoatBotTriggerEngine.caretAfterEdit(slice.composerText, updated)
            lastObservedText = updated
            dismissedTriggerKey = null
            viewModel.updateComposerOf(slice.draftKey, updated)
        },
        onSelectRow = select@{ row ->
            val trigger = activeTrigger ?: return@select
            when (row.action) {
                GoatBotSuggestionAction.CLEAR -> {
                    if (!canClear) return@select
                    val (nextText, nextCursor) = GoatBotTriggerEngine.applySuggestion(slice.composerText, trigger, row)
                    cursor = nextCursor
                    lastObservedText = nextText
                    triggerRevision += 1L
                    viewModel.updateComposerOf(slice.draftKey, nextText)
                    viewModel.resetSession()
                }
                GoatBotSuggestionAction.MODEL -> {
                    val (nextText, nextCursor) = GoatBotTriggerEngine.applySuggestion(slice.composerText, trigger, row)
                    cursor = nextCursor
                    lastObservedText = nextText
                    triggerRevision += 1L
                    viewModel.updateComposerOf(slice.draftKey, nextText)
                    viewModel.openModelPicker()
                }
                null -> {
                    if (row.botTarget != null) {
                        viewModel.setComposerTarget(row.botTarget.takeIf { it.botId != slice.botId })
                    }
                    row.threadRecord?.let { rec ->
                        stagedThreads = (stagedThreads.filterNot { it.threadId == rec.threadId } + rec).takeLast(16)
                    }
                    val (nextText, nextCursor) = GoatBotTriggerEngine.applySuggestion(slice.composerText, trigger, row)
                    cursor = nextCursor
                    lastObservedText = nextText
                    triggerRevision += 1L
                    dismissedTriggerKey = null
                    viewModel.updateComposerOf(slice.draftKey, nextText)
                }
            }
        },
        onDismissPopover = { dismissedTriggerKey = triggerKey },
        onClearTargetBot = { viewModel.setComposerTarget(null) },
        onDispatchSend = send@{
            if (slice.isSending || !slice.canSubmit) return@send
            val (syncBots, syncMachines) = resolveSyncBotAddressRoster(coreClient, triggerSources, slice.environmentId)
            val typed = if (targetBot == null && slice.addressesBots) {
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
            if (typed is GoatBotTypedAddress.Ambiguous) {
                val name = DirectCrossThreadUniFfi.koreanAddress(typed.handle)?.name ?: typed.handle
                viewModel.reportAttachmentError(resources.getString(R.string.b28_bot_address_ambiguous, name))
                return@send
            }
            val effectiveTarget = targetBot ?: (typed as? GoatBotTypedAddress.Bot)?.target
            val outgoingText = if (typed is GoatBotTypedAddress.Bot) typed.text else slice.composerText
            if (effectiveTarget != null && GoatBotTriggerEngine.isSessionCommand(outgoingText)) {
                viewModel.reportAttachmentError(resources.getString(R.string.b27_bot_target_command_refused, effectiveTarget.name))
                return@send
            }
            if (effectiveTarget != null && outgoingText.trim().isEmpty() && slice.attachments.isEmpty()) {
                viewModel.reportAttachmentError("Write a message to send to ${effectiveTarget.name}.")
                return@send
            }
            if (effectiveTarget != null && slice.activeThreadId.isNullOrBlank()) {
                viewModel.reportAttachmentError("Cannot address ${effectiveTarget.name} until this bot session is ready.")
                return@send
            }
            val message = prepareBotSend(effectiveTarget, outgoingText, stagedThreads, slice.environmentId)
            if (message == null) {
                viewModel.reportAttachmentError(ComposerContextWire.REFUSED)
                return@send
            }
            if (message.contextRecords.length() > 0 || typed is GoatBotTypedAddress.Bot) {
                if (effectiveTarget != null && coreClient == null) {
                    viewModel.reportAttachmentError("Addressing ${effectiveTarget.name} requires a connected host.")
                    return@send
                }
                viewModel.send(
                    GoatBotSendContext(
                        threadId = slice.activeThreadId,
                        contextRecords = message.contextRecords,
                        text = message.text,
                    ),
                )
            } else {
                viewModel.send()
            }
        },
    )
}
