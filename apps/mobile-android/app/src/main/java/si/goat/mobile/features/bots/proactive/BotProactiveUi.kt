package si.goat.mobile.features.bots.proactive

import si.goat.mobile.designsystem.components.GoatFormSheetBack
import si.goat.mobile.designsystem.components.rememberGoatFormSheet
import si.goat.mobile.designsystem.components.clearFocusOnOutsideTouch
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.res.stringResource
import si.goat.mobile.R
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import si.goat.mobile.designsystem.components.GoatRosterTextInput
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.bots.BotCard
import si.goat.mobile.features.bots.BotPill
import si.goat.mobile.features.bots.BotText
import si.goat.mobile.features.bots.chat.GoatBotFullSnapshot
import si.goat.mobile.features.bots.chat.GoatBotProactiveBriefing
import si.goat.mobile.features.bots.chat.GoatBotProactiveBriefingItem
import si.goat.mobile.features.bots.rememberBotText
import si.goat.mobile.features.bots.LocalBotLinks
import si.goat.mobile.features.richcontent.markdown.ForgeLinks
import si.goat.mobile.features.richcontent.marks.InlineMarkScanner

private const val COLLAPSED_ITEMS = 3

/** The unread briefing above the main bot's chat, with the review of a draft reply (MobileProactiveBriefingCard.tsx). */
@Composable
internal fun BotProactiveBriefing(
    snapshot: GoatBotFullSnapshot?,
    controller: BotProactiveController,
    resumed: Boolean,
    onOpenThread: ((environmentId: String, threadId: String) -> Unit)?,
) {
    // Only the bot's own computer answers briefings, and only the main bot has them.
    val link = snapshot?.hostLink?.takeIf { it.isDirect && !snapshot.isMember && !snapshot.isTaskView } ?: return
    LaunchedEffect(controller, link.transportEnvironmentId, link.proactiveStatus, resumed) { if (resumed) controller.refresh() }
    val state by controller.state.collectAsStateWithLifecycle()
    val text = rememberBotText()
    state.review?.let { DraftReviewSheet(it, controller, text) }
    val briefing = unreadBriefing(snapshot.proactive, snapshot.botId, state.hidden) ?: return
    // The card shares the screen with the chat, so a long briefing scrolls inside it.
    val maxHeight = (LocalConfiguration.current.screenHeightDp * 0.45f).dp
    BotCard(Modifier.padding(horizontal = 12.dp, vertical = 8.dp).heightIn(max = maxHeight)) {
        Column(Modifier.verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(10.dp)) {
            BriefingContent(briefing, snapshot, controller, state, text, onOpenThread)
        }
    }
}

@Composable
private fun ColumnScope.BriefingContent(
    briefing: GoatBotProactiveBriefing,
    snapshot: GoatBotFullSnapshot,
    controller: BotProactiveController,
    state: BotProactiveUiState,
    text: BotText,
    onOpenThread: ((String, String) -> Unit)?,
) {
    val colors = GoatTheme.colors
    var showAll by remember(briefing.id) { mutableStateOf(false) }
    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        Box(Modifier.size(7.dp).clip(CircleShape).background(colors.foreground))
        Text(
            text = if (briefing.kind == "contextual_nudge") text.of("Contextual nudge", "상황별 알림") else text.of("Morning briefing", "아침 브리핑"),
            style = MaterialTheme.typography.labelMedium,
            color = colors.foregroundMuted,
            modifier = Modifier.weight(1f),
        )
        BotPill(
            text.of("Dismiss", "닫기"),
            { controller.dismiss(briefing) },
            spoken = text.of("Dismiss briefing", "브리핑 닫기"),
            enabled = !state.busy,
        )
    }
    Text(briefing.title, style = MaterialTheme.typography.titleSmall, color = colors.foreground, modifier = Modifier.semantics { heading() })
    if (briefing.summary.isNotBlank()) Text(briefing.summary, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
    state.error?.let { ErrorLine(it) }
    val items = if (showAll) briefing.items else briefing.items.take(COLLAPSED_ITEMS)
    items.forEach { item ->
        HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)
        BriefingItem(item, briefing, snapshot, controller, state, text, onOpenThread)
    }
    val hidden = briefing.items.size - items.size
    if (hidden > 0) BotPill(text.of("Show $hidden more", "${hidden}개 더 보기"), { showAll = true })
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun BriefingItem(
    item: GoatBotProactiveBriefingItem,
    briefing: GoatBotProactiveBriefing,
    snapshot: GoatBotFullSnapshot,
    controller: BotProactiveController,
    state: BotProactiveUiState,
    text: BotText,
    onOpenThread: ((String, String) -> Unit)?,
) {
    val colors = GoatTheme.colors
    val links = LocalBotLinks.current
    var whyOpen by remember(briefing.id, item.causeKey) { mutableStateOf(false) }
    var snoozeOpen by remember(briefing.id, item.causeKey) { mutableStateOf(false) }
    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
        if (item.source.isNotBlank()) Text(item.source, style = MaterialTheme.typography.labelSmall, color = colors.foregroundMuted)
        Text(item.title, style = MaterialTheme.typography.bodyMedium, color = colors.foreground)
        if (item.summary.isNotBlank()) Text(item.summary, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
        if (whyOpen) {
            Text(item.whySurfaced, style = MaterialTheme.typography.bodySmall, color = colors.foreground)
            val trigger = when (briefing.triggerKind) {
                "schedule" -> text.of("Scheduled", "예약")
                "event" -> text.of("Event", "이벤트")
                else -> text.of("Manual", "수동")
            }
            Text(text.of("Trigger: $trigger", "트리거: $trigger"), style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
            if (briefing.sourcesScanned.isNotEmpty()) {
                val sources = briefing.sourcesScanned.joinToString()
                Text(text.of("Sources: $sources", "소스: $sources"), style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
            }
            if (briefing.incompleteSources.isNotEmpty()) {
                val sources = briefing.incompleteSources.joinToString()
                Text(text.of("Incomplete: $sources", "일부만 확인: $sources"), style = MaterialTheme.typography.bodySmall, color = colors.warning)
            }
        }
        FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            val threadId = item.threadId
            val environmentId = snapshot.environmentId
            if (threadId != null && environmentId != null && onOpenThread != null) {
                BotPill(text.of("Open thread", "스레드 열기"), {
                    controller.markRead(briefing)
                    onOpenThread(environmentId, threadId)
                }, primary = true)
            }
            item.externalUrl?.let { url ->
                val label = when (ForgeLinks.parse(url)?.isIssue) {
                    false -> text.of("Open PR", "PR 열기")
                    true -> stringResource(R.string.b25_open_issue)
                    null -> stringResource(R.string.b25_open_link)
                }
                BotPill(label, {
                    controller.markRead(briefing)
                    links?.open(url)
                }, about = item.title, enabled = links != null)
            }
            if (canReply(item, snapshot.proactive)) {
                BotPill(text.of("Draft reply", "답장 초안"), { controller.openReview(item, snapshot.proactive.drafts) }, about = item.title)
            }
            BotPill(text.of("Snooze", "다시 알림"), { snoozeOpen = !snoozeOpen }, about = item.title, enabled = !state.busy)
            if (item.sourceKind != null && item.muteSourceId != null) {
                BotPill(text.of("Mute", "음소거"), { controller.mute(briefing, item) }, about = item.title, enabled = !state.busy)
            }
            BotPill(text.of("Why this fired", "알림이 뜬 이유"), { whyOpen = !whyOpen }, about = item.title)
        }
        if (snoozeOpen) {
            FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                listOf(
                    BotSnoozePreset.ONE_HOUR to text.of("1 hour", "1시간"),
                    BotSnoozePreset.FOUR_HOURS to text.of("4 hours", "4시간"),
                    BotSnoozePreset.TOMORROW_MORNING to text.of("Tomorrow morning", "내일 아침"),
                ).forEach { (preset, label) ->
                    BotPill(label, {
                        snoozeOpen = false
                        controller.snooze(briefing, item, preset)
                    }, enabled = !state.busy)
                }
            }
        }
    }
}

@Composable
private fun ErrorLine(message: String) {
    Text(
        message,
        style = MaterialTheme.typography.bodySmall,
        color = GoatTheme.colors.danger,
        modifier = Modifier.semantics { liveRegion = LiveRegionMode.Assertive },
    )
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun DraftReviewSheet(review: BotDraftReview, controller: BotProactiveController, text: BotText) {
    val colors = GoatTheme.colors
    val form = rememberGoatFormSheet(isDirty = review.text != review.draft?.draftText.orEmpty(), isBusy = review.sending, onClose = controller::closeReview)
    ModalBottomSheet(
        onDismissRequest = controller::closeReview,
        modifier = Modifier.clearFocusOnOutsideTouch(),
        sheetState = form.state,
        properties = form.properties,
        containerColor = colors.screen,
        contentColor = colors.foreground,
    ) {
        GoatFormSheetBack(form)
        Column(
            Modifier.fillMaxWidth().navigationBarsPadding().imePadding().verticalScroll(rememberScrollState())
                .padding(start = 20.dp, end = 20.dp, bottom = 20.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                Text(
                    text.of("Review reply", "답장 검토"),
                    style = MaterialTheme.typography.titleMedium,
                    color = colors.foreground,
                    modifier = Modifier.weight(1f).semantics { heading() },
                )
                BotPill(text.of("Close", "닫기"), form.close, enabled = !review.sending)
            }
            val channel = review.draft?.channelName?.takeIf { it.isNotBlank() } ?: review.challenge?.channelId ?: review.item.source
            Text(
                if (review.draft?.platform == "discord") {
                    text.of("Discord channel: $channel", "Discord 채널: $channel")
                } else {
                    text.of("Slack channel: $channel", "Slack 채널: $channel")
                },
                style = MaterialTheme.typography.bodySmall,
                color = colors.foregroundMuted,
            )
            review.draft?.takeIf { it.sourceExcerpt.isNotBlank() }?.let { draft ->
                BotCard {
                    Text(draft.authorLabel, style = MaterialTheme.typography.labelMedium, color = colors.foregroundMuted)
                    Text(InlineMarkScanner.strip(draft.sourceExcerpt), style = MaterialTheme.typography.bodySmall, color = colors.foreground)
                }
            }
            Text(
                text.of(
                    "Never sent automatically. Review and edit before sending.",
                    "자동으로 보내지 않아요. 보내기 전에 확인하고 고치세요.",
                ),
                style = MaterialTheme.typography.bodySmall,
                color = colors.foregroundMuted,
            )
            GoatRosterTextInput(
                value = review.text,
                onValueChange = controller::editReviewText,
                label = text.of("Draft reply message", "답장 초안 메시지"),
                enabled = !review.sending,
                modifier = Modifier.heightIn(min = 140.dp),
                placeholder = text.of("Write your reply...", "답장을 입력하세요..."),
                singleLine = false,
            )
            if (review.preparing) {
                Text(
                    text.of("Preparing approval check...", "승인 확인을 준비하고 있어요..."),
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.foregroundMuted,
                )
            }
            review.error?.let { ErrorLine(it) }
            Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                BotPill(text.of("Discard", "버리기"), controller::discardReview, enabled = !review.sending)
                if (review.needsCheck) BotPill(stringResource(R.string.b22_bot_draft_check_again), controller::checkAgain)
                BotPill(
                    if (review.sending) text.of("Sending...", "보내는 중...") else text.of("Send reply", "답장 보내기"),
                    controller::sendReview,
                    primary = true,
                    enabled = review.canSend,
                )
            }
        }
    }
}
