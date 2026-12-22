package si.goat.mobile.features.bots.chat

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.produceState
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import org.json.JSONObject
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.bots.BotCard
import si.goat.mobile.features.bots.BotPill
import si.goat.mobile.features.bots.BotText
import si.goat.mobile.features.bots.botCall
import si.goat.mobile.features.bots.rememberBotText
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.richcontent.LocalRichContentScope
import si.goat.mobile.features.settings.LiveSettingsSuiteParsers
import si.goat.mobile.features.settings.SettingsChannel

/** What keeps the bot from working, or what waits on the person (packages/client-runtime/src/goatBot/diagnostics.ts). */
internal sealed interface GoatBotHomeStatusLine {
    data class HomeOffline(val machineName: String) : GoatBotHomeStatusLine
    data class ModelUnavailable(val model: String) : GoatBotHomeStatusLine
    data class WorkWaiting(val count: Int, val oldest: GoatBotWorkTask) : GoatBotHomeStatusLine
    data class ChatWaiting(val answers: Int, val approvals: Int) : GoatBotHomeStatusLine
}

/** Empty while everything is ready, so Home stays quiet. */
internal fun goatBotHomeStatusLines(snapshot: GoatBotFullSnapshot?): List<GoatBotHomeStatusLine> = buildList {
    if (snapshot == null || snapshot.refusedBy != null) return@buildList
    if (!snapshot.isOnline) {
        add(GoatBotHomeStatusLine.HomeOffline(snapshot.machineName))
        // The model and the work would be read from the computer that is away.
        return@buildList
    }
    unavailableModel(snapshot)?.let { add(GoatBotHomeStatusLine.ModelUnavailable(it)) }
    val waiting = snapshot.workTasks.filter { it.section == GoatBotWorkSection.WAITING && !it.snoozed }
    // The host lists the newest work first.
    waiting.lastOrNull()?.let { add(GoatBotHomeStatusLine.WorkWaiting(waiting.size, it)) }
    val approvals = snapshot.entries.count { it is GoatBotEntry.Approval }
    val answers = snapshot.entries.count { it is GoatBotEntry.Bot && it.isQuestionOpen } + snapshot.turnsWaitingInChatCount
    if (approvals + answers > 0) add(GoatBotHomeStatusLine.ChatWaiting(answers, approvals))
}

/** Null while the catalog has not arrived or the model is offered by a ready provider. */
private fun unavailableModel(snapshot: GoatBotFullSnapshot): String? {
    val selected = snapshot.selectedModel?.takeIf { it.modelId.isNotBlank() } ?: return null
    if (snapshot.availableModels.isEmpty()) return null
    val unready = snapshot.hostLink?.unreadyProviderIds.orEmpty()
    val offered = snapshot.availableModels.any { option ->
        option.id == selected.modelId && !option.isUnavailable && option.providerInstanceId !in unready &&
            (selected.providerInstanceId == null || option.providerInstanceId == null || option.providerInstanceId == selected.providerInstanceId)
    }
    return if (offered) null else selected.modelLabel.takeIf { it.isNotBlank() && it != "Choose model" } ?: selected.modelId
}

@Composable
internal fun GoatBotHomeStatusCard(
    snapshot: GoatBotFullSnapshot?,
    onManageComputers: (() -> Unit)?,
    onChooseModel: () -> Unit,
    onOpenTask: (GoatBotWorkTask) -> Unit,
    onOpenChat: () -> Unit,
) {
    val lines = goatBotHomeStatusLines(snapshot)
    if (lines.isEmpty()) return
    val text = rememberBotText()
    val colors = GoatTheme.colors
    val down = lines.any { it is GoatBotHomeStatusLine.HomeOffline || it is GoatBotHomeStatusLine.ModelUnavailable }
    BotCard {
        Text(
            if (down) text.of("Not working", "작동하지 않음") else text.of("Needs attention", "확인 필요"),
            style = MaterialTheme.typography.titleSmall,
            color = colors.foreground,
            modifier = Modifier.semantics { heading() },
        )
        lines.forEach { line ->
            when (line) {
                is GoatBotHomeStatusLine.HomeOffline -> StatusRow(
                    text.of("Home machine is offline (${line.machineName})", "홈 기기가 오프라인이에요 (${line.machineName})"),
                    danger = true,
                    action = onManageComputers?.let { text.of("Manage computers", "컴퓨터 관리") to it },
                )
                is GoatBotHomeStatusLine.ModelUnavailable -> StatusRow(
                    text.of("Model unavailable: ${line.model}", "모델을 사용할 수 없어요: ${line.model}"),
                    danger = true,
                    action = text.of("Choose another model", "다른 모델 선택") to onChooseModel,
                )
                is GoatBotHomeStatusLine.WorkWaiting -> StatusRow(
                    waitingAnswers(line.count, text),
                    danger = false,
                    action = text.of("Answer", "응답하기") to { onOpenTask(line.oldest) },
                )
                is GoatBotHomeStatusLine.ChatWaiting -> StatusRow(
                    listOfNotNull(
                        line.approvals.takeIf { it > 0 }?.let { text.of("$it waiting for your approval", "승인 대기 ${it}건") },
                        line.answers.takeIf { it > 0 }?.let { waitingAnswers(it, text) },
                    ).joinToString(" · "),
                    danger = false,
                    action = text.of("Open the chat", "채팅 열기") to onOpenChat,
                )
            }
        }
    }
}

private fun waitingAnswers(count: Int, text: BotText) = text.of("$count waiting for your answer", "답변 대기 ${count}건")

@Composable
private fun StatusRow(message: String, danger: Boolean, action: Pair<String, () -> Unit>?) {
    val colors = GoatTheme.colors
    Row(
        Modifier.fillMaxWidth().heightIn(min = GoatTokens.MinTouchTarget),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Box(Modifier.size(7.dp).clip(CircleShape).background(if (danger) colors.danger else colors.warning))
        Text(message, style = MaterialTheme.typography.bodyMedium, color = colors.foreground, modifier = Modifier.weight(1f))
        if (action != null) BotPill(action.first, action.second)
    }
}

/** The connected channel count of the bot's own computer for Home's Channels row (botChannelsRowStatusText). */
@Composable
internal fun rememberGoatBotChannelsStatus(snapshot: GoatBotFullSnapshot?): String {
    val text = rememberBotText()
    val rpc = LocalRichContentScope.current?.host as? LiveViewHostRpc
    val link = snapshot?.hostLink?.takeIf { it.isDirect }
    val checking = text.of("Checking...", "확인 중...")
    val status by produceState(checking, rpc, link?.transportEnvironmentId, snapshot?.isOnline, text) {
        value = when {
            snapshot?.isOnline != true -> text.of("Computer offline", "컴퓨터 오프라인")
            rpc == null || link == null -> text.of("Set up on the bot's computer", "봇의 컴퓨터에서 설정")
            else -> {
                val request = JSONObject().put("request", JSONObject().put("op", "list_connections"))
                val answer = rpc.botCall(link, "bot_channel", request) as? CoreValueResult.Success
                val channels = answer?.let { LiveSettingsSuiteParsers.parseChannelsResponse(it.value) }
                if (channels == null) text.of("Couldn't read channel settings", "채널 설정을 읽지 못했어요") else channelsStatus(channels, text)
            }
        }
    }
    return status
}

private fun channelsStatus(channels: List<SettingsChannel>, text: BotText): String {
    val connected = channels.count { it.connected }
    return when {
        channels.isEmpty() -> text.of("Connect Slack, Discord, or Telegram", "Slack, Discord 또는 Telegram 연결")
        connected > 0 -> text.of("$connected connected", "${connected}개 연결됨")
        else -> text.of(
            if (channels.size == 1) "1 channel configured" else "${channels.size} channels configured",
            "설정한 채널 ${channels.size}개",
        )
    }
}
