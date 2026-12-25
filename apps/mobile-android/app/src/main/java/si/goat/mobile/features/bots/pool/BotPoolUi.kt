package si.goat.mobile.features.bots.pool

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.clickable
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Bedtime
import androidx.compose.material.icons.outlined.Check
import androidx.compose.material.icons.outlined.Computer
import androidx.compose.material.icons.outlined.Memory
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.launch
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.bots.BotCard
import si.goat.mobile.features.bots.BotPill
import si.goat.mobile.features.bots.BotSectionTitle
import si.goat.mobile.features.bots.BotText
import si.goat.mobile.features.bots.botCall
import si.goat.mobile.features.bots.chat.GoatBotFullSnapshot
import si.goat.mobile.features.bots.rememberBotText
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.richcontent.LocalRichContentScope

/** [BotPoolChoice.local] is the computer that answered. On a phone it is not "this computer", so it has its name alone. */
internal fun poolChoiceLabel(choice: BotPoolChoice, text: BotText): String =
    if (choice.local || choice.online) choice.name else text.of("${choice.name} (asleep or offline)", "${choice.name} (잠들었거나 오프라인)")

/** Port of the phases in apps/mobile/src/features/goat-bot/pool/PoolPrimaryCard.tsx. A null target is Auto. */
private sealed interface Phase {
    data object Idle : Phase
    data object Choosing : Phase
    data class Confirm(val target: String?) : Phase
    data class Pending(val target: String?) : Phase

    /** [seen] is the primary the status named when the answer came. A later change by someone else ends this phase. */
    data class Done(val target: String?, val previous: String?, val seen: String?) : Phase
    data class Failed(val target: String?, val previous: String?, val message: String) : Phase
}

@Composable
private fun rememberPoolStatus(snapshot: GoatBotFullSnapshot?): BotHostStatus? {
    // The Pool answers for the main bot only.
    val environmentId = snapshot?.takeIf { !it.isMember && !it.isTaskView }?.hostLink?.transportEnvironmentId
    val flow = remember(environmentId) { BotHostStatusStore.observe(environmentId) }
    val initial = remember(environmentId) { BotHostStatusStore.current(environmentId) }
    val status by flow.collectAsStateWithLifecycle(initialValue = initial)
    return status
}

/** Bot Home: who answers for the main bot, and which computer is the primary one. Nothing while the Pool is off. */
@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun BotPoolPrimaryCard(snapshot: GoatBotFullSnapshot?) {
    val status = rememberPoolStatus(snapshot)
    val brain = status?.poolBrain ?: return
    val link = snapshot?.hostLink ?: return
    val rpc = LocalRichContentScope.current?.host as? LiveViewHostRpc ?: return
    val text = rememberBotText()
    val scope = rememberCoroutineScope()
    var kept by remember(link.transportEnvironmentId) { mutableStateOf<Phase>(Phase.Idle) }
    val current = brain.primarySet
    val done = kept as? Phase.Done
    val phase = if (done != null && current != done.seen && current != done.target) Phase.Idle else kept
    LaunchedEffect(current, kept) {
        val result = kept as? Phase.Done ?: return@LaunchedEffect
        if (current == result.target) kept = result.copy(seen = current) else if (current != result.seen) kept = Phase.Idle
    }
    val name = { id: String -> BotPoolRules.machineName(link.machines, id) }
    val run = { target: String?, previous: String? ->
        kept = Phase.Pending(target)
        scope.launch {
            // The primary belongs to the Pool record, which the paired computer writes.
            val answer = rpc.botCall(link.copy(relayRouteJson = null), "pool_primary_set", BotPoolRules.primarySetParams(target))
            kept = when (answer) {
                is CoreValueResult.Success -> Phase.Done(BotPoolRules.primaryFromAnswer(answer.value), previous, brain.primarySet)
                is CoreValueResult.Failure -> Phase.Failed(target, previous, answer.message)
            }
        }
        Unit
    }

    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        BotSectionTitle(text.of("Primary computer", "주 컴퓨터"))
        BotCard {
            PoolRows(BotPoolRules.availability(brain), name, text)
            if (!status.automaticHub) PrimaryPicker(brain, link.machines, phase, name, text, choose = { kept = it }, run = run)
        }
        if (status.automaticHub) return@Column
        Text(
            text = text.of(
                "The primary computer answers for the main bot whenever it is awake. Another desktop stands in while it sleeps.",
                "주 컴퓨터는 깨어 있는 동안 메인 봇의 답을 맡습니다. 잠든 동안에는 다른 데스크톱이 대신 답합니다.",
            ),
            style = MaterialTheme.typography.bodySmall,
            color = GoatTheme.colors.foregroundMuted,
        )
    }
}

/** Names the primary computer. The host takes this only outside Automatic Hub mode. */
@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun PrimaryPicker(
    brain: BotPoolBrain,
    machines: List<BotPoolMachine>,
    phase: Phase,
    name: (String) -> String,
    text: BotText,
    choose: (Phase) -> Unit,
    run: (target: String?, previous: String?) -> Unit,
) {
    val current = brain.primarySet
    HorizontalDivider(thickness = GoatTokens.BorderWidth, color = GoatTheme.colors.divider)
    val picked = when (phase) {
        is Phase.Confirm -> phase.target
        is Phase.Pending -> phase.target
        is Phase.Done -> phase.target
        is Phase.Failed -> phase.target
        Phase.Idle, Phase.Choosing -> current
    }
    val auto = text.of("Auto", "자동")
    PoolRow(
        icon = null,
        title = text.of("Choose the primary computer", "주 컴퓨터 선택"),
        detail = picked?.let(name) ?: brain.primary?.let { "$auto · ${name(it)}" } ?: auto,
        onClick = { choose(if (phase == Phase.Choosing) Phase.Idle else Phase.Choosing) }.takeIf { phase !is Phase.Pending },
    )
    when (phase) {
        Phase.Idle -> Unit
        Phase.Choosing -> Column(Modifier.selectableGroup()) {
            val pick = { target: String? -> choose(if (target == current) Phase.Idle else Phase.Confirm(target)) }
            PoolChoiceRow(text.of("Auto (the main bot's computer)", "자동 (메인 봇의 컴퓨터)"), current == null) { pick(null) }
            BotPoolRules.choices(brain, machines).forEach { choice ->
                PoolChoiceRow(poolChoiceLabel(choice, text), current == choice.nodeId) { pick(choice.nodeId) }
            }
        }
        is Phase.Confirm -> PoolStatus(
            phase.target?.let {
                text.of(
                    "Make ${name(it)} the primary computer? It answers for the main bot whenever it is awake.",
                    "${name(it)}을(를) 주 컴퓨터로 바꿀까요? 깨어 있는 동안 메인 봇의 답을 맡습니다.",
                )
            } ?: text.of(
                "Go back to Auto? The main bot's computer becomes the primary computer again.",
                "자동으로 되돌릴까요? 메인 봇의 컴퓨터가 다시 주 컴퓨터가 됩니다.",
            ),
        ) {
            BotPill(text.of("Switch", "바꾸기"), { run(phase.target, current) }, primary = true)
            BotPill(text.of("Cancel", "취소"), { choose(Phase.Idle) })
        }
        is Phase.Pending -> PoolStatus(text.of("Switching…", "바꾸는 중…"))
        is Phase.Done -> PoolStatus(
            phase.target?.let { text.of("${name(it)} is now the primary computer.", "이제 ${name(it)}이(가) 주 컴퓨터입니다.") }
                ?: text.of("The primary computer is back on Auto.", "주 컴퓨터가 다시 자동입니다."),
        ) {
            if (phase.previous != phase.target) {
                BotPill(
                    phase.previous?.let { text.of("Switch back to ${name(it)}", "${name(it)}(으)로 되돌리기") }
                        ?: text.of("Switch back to Auto", "자동으로 되돌리기"),
                    { run(phase.previous, phase.target) },
                )
            }
        }
        is Phase.Failed -> PoolStatus(
            text.of("Could not switch the primary computer: ${phase.message}", "주 컴퓨터를 바꾸지 못했습니다: ${phase.message}"),
        ) {
            BotPill(text.of("Try again", "다시 시도"), { run(phase.target, phase.previous) })
            BotPill(text.of("Cancel", "취소"), { choose(Phase.Idle) })
        }
    }
}

/** One row while the awake primary answers. Two when who answers and the primary computer can differ. */
@Composable
private fun PoolRows(availability: BotPoolAvailability, name: (String) -> String, text: BotText) {
    val answering = availability.answering
    if (availability.kind == BotPoolAvailabilityKind.PRIMARY && answering != null) {
        PoolRow(Icons.Outlined.Computer, name(answering), text.of("Primary computer · Answering now", "주 컴퓨터 · 지금 답하는 중"))
        return
    }
    PoolRow(
        icon = Icons.Outlined.Memory,
        title = answering?.let(name) ?: text.of("No computer is answering", "답하는 컴퓨터가 없습니다"),
        detail = when {
            answering != null -> text.of("Answering for the main bot now", "지금 메인 봇의 답을 맡고 있습니다")
            availability.kind == BotPoolAvailabilityKind.WAITING ->
                text.of("Messages wait until a computer that can answer is back", "답할 수 있는 컴퓨터가 돌아올 때까지 메시지가 기다립니다")
            else -> null
        },
    )
    PoolRow(
        icon = if (availability.primaryAsleep) Icons.Outlined.Bedtime else Icons.Outlined.Computer,
        title = availability.primary?.let(name) ?: text.of("Not known yet", "아직 모름"),
        detail = if (availability.primaryAsleep) {
            text.of("Primary computer · Asleep or offline", "주 컴퓨터 · 잠들었거나 오프라인")
        } else {
            text.of("Primary computer", "주 컴퓨터")
        },
    )
}

@Composable
private fun PoolRow(icon: ImageVector?, title: String, detail: String?, onClick: (() -> Unit)? = null) {
    val colors = GoatTheme.colors
    Row(
        modifier = Modifier.fillMaxWidth()
            .heightIn(min = GoatTokens.MinTouchTarget)
            .then(if (onClick != null) Modifier.clickable(role = Role.Button, onClick = onClick) else Modifier),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        if (icon != null) Icon(icon, contentDescription = null, tint = colors.foregroundMuted, modifier = Modifier.size(18.dp))
        Column(Modifier.weight(1f)) {
            Text(title, style = MaterialTheme.typography.bodyMedium, color = colors.foreground, maxLines = 1, overflow = TextOverflow.Ellipsis)
            if (detail != null) Text(detail, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
        }
    }
}

@Composable
private fun PoolChoiceRow(label: String, selected: Boolean, onClick: () -> Unit) {
    val colors = GoatTheme.colors
    Row(
        modifier = Modifier.fillMaxWidth().heightIn(min = GoatTokens.MinTouchTarget)
            .selectable(selected = selected, role = Role.RadioButton, onClick = onClick),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Text(label, style = MaterialTheme.typography.bodyMedium, color = colors.foreground, modifier = Modifier.weight(1f))
        if (selected) Icon(Icons.Outlined.Check, contentDescription = null, tint = colors.foreground, modifier = Modifier.size(18.dp))
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun PoolStatus(message: String, actions: (@Composable () -> Unit)? = null) {
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Text(
            message,
            style = MaterialTheme.typography.bodyMedium,
            color = GoatTheme.colors.foreground,
            modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
        )
        if (actions != null) FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) { actions() }
    }
}

/** Main bot chat: another computer answers while the primary one sleeps (PoolFailoverBanner.tsx). */
@Composable
internal fun BotPoolFailoverBanner(snapshot: GoatBotFullSnapshot?) {
    val brain = rememberPoolStatus(snapshot)?.poolBrain ?: return
    val context = LocalContext.current
    LaunchedEffect(context) { BotPoolDismissals.load(context) }
    val dismissed by BotPoolDismissals.ids.collectAsStateWithLifecycle()
    val notice = dismissed?.let { BotPoolRules.visibleFailover(brain, it) } ?: return
    val machines = snapshot?.hostLink?.machines.orEmpty()
    val text = rememberBotText()
    val colors = GoatTheme.colors
    val sleeping = BotPoolRules.machineName(machines, notice.sleepingMachine)
    val message = notice.answeredBy?.let { BotPoolRules.machineName(machines, it) }?.let { answering ->
        text.of(
            "$sleeping is asleep or offline. $answering answers for the main bot meanwhile.",
            "${sleeping}이(가) 잠들었거나 오프라인입니다. 그동안 ${answering}이(가) 메인 봇의 답을 맡습니다.",
        )
    } ?: text.of(
        "$sleeping is asleep or offline, and no computer that can answer for the main bot is online. Messages wait until it is back.",
        "${sleeping}이(가) 잠들었거나 오프라인이고, 메인 봇의 답을 맡을 수 있는 컴퓨터가 온라인에 없습니다. 메시지는 돌아올 때까지 기다립니다.",
    )
    Row(
        modifier = Modifier.fillMaxWidth().padding(start = 16.dp, end = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Icon(Icons.Outlined.Bedtime, contentDescription = null, tint = colors.foregroundMuted, modifier = Modifier.size(16.dp))
        Text(
            message,
            style = MaterialTheme.typography.bodySmall,
            color = colors.foregroundMuted,
            modifier = Modifier.weight(1f).semantics { liveRegion = LiveRegionMode.Polite },
        )
        val dismissLabel = text.of("Dismiss this notice", "이 알림 닫기")
        TextButton(
            onClick = { BotPoolDismissals.dismiss(context, notice.id) },
            modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget).semantics { contentDescription = dismissLabel },
        ) {
            Text(text.of("Dismiss", "닫기"), style = MaterialTheme.typography.labelMedium, color = colors.foreground)
        }
    }
}
