package si.goat.mobile.features.bots.work

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import java.time.Instant
import java.time.ZoneId
import java.time.format.DateTimeFormatter
import java.time.format.FormatStyle
import java.util.Locale
import si.goat.mobile.R
import si.goat.mobile.core.rpc.LiveGoatCoreClientProjections
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.settings.bot.AutomationPillButton

@Composable
private fun rememberBotWorkKorean(): Boolean {
    val config = LocalConfiguration.current
    val locale = if (!config.locales.isEmpty) config.locales[0] ?: Locale.getDefault() else Locale.getDefault()
    return GoatTokens.isKoreanLocale(locale) || GoatTokens.isKoreanLocale(Locale.getDefault())
}

/**
 * Bot Work stall recovery (`work_stall_wait`, `work_stall_stop`) and phone-allowed read-only
 * External Bot API status & audit section (`bot_api` `status` + `list_attempts`).
 */
@Composable
internal fun BotWorkStallAndApiUi(
    state: BotWorkStallAndApiUiState,
    onRefresh: () -> Unit,
    onWaitStall: (StalledBotWorkItem) -> Unit,
    onStopStall: (StalledBotWorkItem) -> Unit,
    modifier: Modifier = Modifier,
    canStop: Boolean = true,
    onOpenTask: ((StalledBotWorkItem) -> Unit)? = null,
) {
    val colors = GoatTheme.colors
    val ko = rememberBotWorkKorean()
    var confirmStopItem by remember { mutableStateOf<StalledBotWorkItem?>(null) }
    val pillMinTouch = Modifier.heightIn(min = GoatTokens.MinTouchTarget)

    Column(modifier = modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(12.dp)) {
        listOfNotNull(state.errorMessage, state.actionError).forEach { Text(text = it, style = MaterialTheme.typography.bodySmall, color = colors.danger) }
        state.statusMessage?.let { Text(text = it, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted) }

        // 1. Stalled Worker Recovery
        Surface(
            modifier = Modifier.fillMaxWidth(),
            shape = RoundedCornerShape(GoatTokens.CardRadius),
            color = colors.groupedCard,
            border = BorderStroke(GoatTokens.BorderWidth, colors.border),
            tonalElevation = 0.dp,
            shadowElevation = 0.dp,
        ) {
            Column(Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.SpaceBetween,
                ) {
                    Text(
                        text = if (ko) "응답 없는 작업" else "Stalled work",
                        style = MaterialTheme.typography.titleSmall,
                        fontWeight = GoatTokens.emphasisWeight(FontWeight.SemiBold),
                        color = colors.foreground,
                        modifier = Modifier.semantics { heading() },
                    )
                    AutomationPillButton(
                        label = if (ko) "새로고침" else "Refresh",
                        modifier = pillMinTouch,
                        enabled = !state.isLoading,
                        onClick = onRefresh,
                    )
                }

                if (state.stalledItems.isEmpty()) {
                    Text(
                        text = if (ko) "현재 응답이 멈춘 봇 작업이 없습니다." else "No stalled bot runs right now.",
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                    )
                } else {
                    state.stalledItems.forEachIndexed { index, item ->
                        if (index > 0) HorizontalDivider(color = colors.divider)
                        StalledWorkRow(
                            item = item,
                            busy = item.workerThreadId in state.busyThreadIds,
                            ko = ko,
                            onWait = { onWaitStall(item) },
                            onStop = { confirmStopItem = item }.takeIf { canStop },
                            onOpen = onOpenTask?.let { open -> { open(item) } },
                        )
                    }
                }
            }
        }

        // 2. External Bot API (Read-only on phone per phone_policy.rs:848)
        Surface(
            modifier = Modifier.fillMaxWidth(),
            shape = RoundedCornerShape(GoatTokens.CardRadius),
            color = colors.groupedCard,
            border = BorderStroke(GoatTokens.BorderWidth, colors.border),
            tonalElevation = 0.dp,
            shadowElevation = 0.dp,
        ) {
            Column(Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Text(
                    text = if (ko) "외부 봇 API (읽기 전용)" else "External Bot API (read-only)",
                    style = MaterialTheme.typography.titleSmall,
                    fontWeight = GoatTokens.emphasisWeight(FontWeight.SemiBold),
                    color = colors.foreground,
                    modifier = Modifier.semantics { heading() },
                )
                val apiStatus = state.apiStatus
                if (apiStatus == null) {
                    Text(
                        text = if (ko) "봇 API 상태를 아직 불러오지 않았습니다." else "Bot API status not loaded.",
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                    )
                } else {
                    Text(
                        text = buildString {
                            append(if (apiStatus.enabled) (if (ko) "활성화됨" else "Enabled") else (if (ko) "비활성화됨" else "Disabled"))
                            apiStatus.keyHint?.let { append(" \u00b7 $it") }
                            append(" \u00b7 v${apiStatus.keyGeneration}")
                        },
                        style = MaterialTheme.typography.bodyMedium,
                        color = colors.foreground,
                    )
                    Text(
                        text = apiStatus.path,
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                    Text(
                        text = if (ko) {
                            "API 키 발급·교체 및 권한 변경은 호스트 데스크톱에서만 가능합니다."
                        } else {
                            "Enabling, rotating keys, and owner-grant changes stay on the host desktop."
                        },
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                    )
                }

                if (state.apiAttempts.isNotEmpty()) {
                    HorizontalDivider(color = colors.divider)
                    Text(
                        text = if (ko) "최근 호출 기록" else "Recent API attempts",
                        style = MaterialTheme.typography.labelMedium,
                        color = colors.foregroundMuted,
                    )
                    state.apiAttempts.take(5).forEach { attempt ->
                        Text(
                            text = "${attempt.status} ${attempt.code} \u00b7 ${attempt.preview ?: attempt.reason ?: attempt.at}",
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

    confirmStopItem?.let { target ->
        StopStalledWorkDialog(
            target = target,
            ko = ko,
            onDismiss = { confirmStopItem = null },
            onConfirm = {
                confirmStopItem = null
                onStopStall(target)
            },
        )
    }
}

/**
 * Stalled work above the bot composer (apps/web/src/bot-home/BotStallDock.tsx). It shows only stalls whose run the
 * watchdog named, because Wait and Stop act on that exact run.
 */
@Composable
internal fun BotStallDock(
    state: BotWorkStallAndApiUiState,
    onWaitStall: (StalledBotWorkItem) -> Unit,
    onStopStall: (StalledBotWorkItem) -> Unit,
    modifier: Modifier = Modifier,
    canStop: Boolean = true,
    onOpenTask: ((StalledBotWorkItem) -> Unit)? = null,
) {
    val stalls = state.stalledItems.filter { !it.runId.isNullOrBlank() }
    if (stalls.isEmpty()) return
    val colors = GoatTheme.colors
    val ko = rememberBotWorkKorean()
    var confirmStopItem by remember { mutableStateOf<StalledBotWorkItem?>(null) }
    Surface(
        modifier = modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 4.dp).testTag("bot-stall-dock"),
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        tonalElevation = 0.dp,
        shadowElevation = 0.dp,
    ) {
        Column(
            modifier = Modifier.heightIn(max = 240.dp).verticalScroll(rememberScrollState()).padding(horizontal = 14.dp, vertical = 8.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            stalls.forEachIndexed { index, item ->
                if (index > 0) HorizontalDivider(color = colors.divider)
                StalledWorkRow(
                    item = item,
                    busy = item.workerThreadId in state.busyThreadIds,
                    ko = ko,
                    onWait = { onWaitStall(item) },
                    onStop = { confirmStopItem = item }.takeIf { canStop },
                    onOpen = onOpenTask?.let { open -> { open(item) } },
                )
            }
            state.actionError?.let { Text(text = it, style = MaterialTheme.typography.bodySmall, color = colors.danger) }
        }
    }
    confirmStopItem?.let { target ->
        StopStalledWorkDialog(
            target = target,
            ko = ko,
            onDismiss = { confirmStopItem = null },
            onConfirm = {
                confirmStopItem = null
                onStopStall(target)
            },
        )
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun StalledWorkRow(
    item: StalledBotWorkItem,
    busy: Boolean,
    ko: Boolean,
    onWait: () -> Unit,
    onStop: (() -> Unit)?,
    onOpen: (() -> Unit)?,
) {
    val colors = GoatTheme.colors
    val hasRunId = !item.runId.isNullOrBlank()
    val pillMinTouch = Modifier.heightIn(min = GoatTokens.MinTouchTarget)
    val lastActivity = remember(item.lastActivityAt, ko) { stallTimeLabel(item.lastActivityAt, if (ko) Locale.KOREA else Locale.getDefault()) }
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = GoatTokens.MinTouchTarget)
            .padding(vertical = 4.dp),
        verticalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        Text(
            text = item.title,
            style = MaterialTheme.typography.bodyMedium,
            fontWeight = GoatTokens.emphasisWeight(FontWeight.Medium),
            color = colors.foreground,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
        Text(
            text = if (ko) "마지막 활동: $lastActivity" else "Last activity: $lastActivity",
            style = MaterialTheme.typography.bodySmall,
            color = colors.foregroundMuted,
        )
        if (!hasRunId) {
            Text(
                text = if (ko) "활성 실행 ID를 확인하는 중입니다." else "Waiting for active run ID.",
                style = MaterialTheme.typography.bodySmall,
                color = colors.foregroundMuted,
            )
        }
        FlowRow(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.End),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            AutomationPillButton(
                label = if (ko) "계속 기다리기" else "Keep waiting",
                accessibilityLabel = "${if (ko) "계속 기다리기" else "Keep waiting"}, ${item.title}",
                modifier = pillMinTouch,
                enabled = !busy && hasRunId,
                onClick = onWait,
            )
            // A host without work_stall_stop could end a newer run, so its stall opens the task instead (BotStallDock.tsx).
            if (onStop != null) {
                AutomationPillButton(
                    label = if (ko) "작업 중지" else "Stop run",
                    accessibilityLabel = "${if (ko) "작업 중지" else "Stop run"}, ${item.title}",
                    modifier = pillMinTouch,
                    destructive = true,
                    enabled = !busy && hasRunId,
                    onClick = onStop,
                )
            } else if (onOpen != null) {
                val openTask = stringResource(R.string.b22_bot_open_task)
                AutomationPillButton(
                    label = openTask,
                    accessibilityLabel = "$openTask, ${item.title}",
                    modifier = pillMinTouch,
                    onClick = onOpen,
                )
            }
        }
    }
}

/** The host's RFC 3339 time as a short local date and time; the raw text when it cannot be read. */
internal fun stallTimeLabel(raw: String, locale: Locale): String {
    val atMs = LiveGoatCoreClientProjections.parseRfc3339Ms(raw) ?: return raw
    return DateTimeFormatter.ofLocalizedDateTime(FormatStyle.SHORT)
        .withLocale(locale)
        .format(Instant.ofEpochMilli(atMs).atZone(ZoneId.systemDefault()))
}

@Composable
private fun StopStalledWorkDialog(
    target: StalledBotWorkItem,
    ko: Boolean,
    onDismiss: () -> Unit,
    onConfirm: () -> Unit,
) {
    val colors = GoatTheme.colors
    AlertDialog(
        onDismissRequest = onDismiss,
        containerColor = colors.card,
        tonalElevation = 0.dp,
        titleContentColor = colors.foreground,
        textContentColor = colors.foregroundMuted,
        title = { Text(if (ko) "멈춘 작업을 중지할까요?" else "Stop stalled run?") },
        text = {
            Text(
                if (ko) "\"${target.title}\" 실행을 지금 중지합니다."
                else "Stop \"${target.title}\" now?",
            )
        },
        confirmButton = {
            TextButton(
                modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                onClick = onConfirm,
            ) { Text(if (ko) "중지" else "Stop", color = colors.danger) }
        },
        dismissButton = {
            TextButton(
                modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                onClick = onDismiss,
            ) { Text(if (ko) "취소" else "Cancel", color = colors.foreground) }
        },
    )
}
