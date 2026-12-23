package si.goat.mobile.features.bots.editor

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Check
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.launch
import org.json.JSONObject
import si.goat.mobile.R
import si.goat.mobile.designsystem.components.GoatFaceChoice
import si.goat.mobile.designsystem.components.GoatRosterTextInput
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.bots.BotFaceContractBridge
import si.goat.mobile.features.bots.BotRosterEntry
import si.goat.mobile.features.bots.BotText
import si.goat.mobile.features.bots.GoatBotHostLink
import si.goat.mobile.features.bots.GoatBotRosterClient
import si.goat.mobile.features.bots.botCall
import si.goat.mobile.features.bots.chat.GoatBotFullSnapshot
import si.goat.mobile.features.bots.pool.BotHostStatusStore
import si.goat.mobile.features.bots.pool.BotPoolRules
import si.goat.mobile.features.bots.rememberBotText
import si.goat.mobile.features.bots.face.BotFacePlace
import si.goat.mobile.features.bots.face.BotFaceState
import si.goat.mobile.features.bots.tab.BotDrawnFace
import si.goat.mobile.features.bots.tab.BotRosterAvatar
import si.goat.mobile.features.bots.tab.BotsAvatarTabs
import si.goat.mobile.features.bots.tab.BotsNewBotOptions
import si.goat.mobile.features.bots.tab.botFaceShapes
import si.goat.mobile.features.bots.tab.botShapeLabel
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.richcontent.LocalRichContentScope
import si.goat.mobile.features.threads.ComposerRuntimeMode

/** Edit bot for one member (MobileBotEditSheet.tsx). It keeps the values it opened with, so only edits are written. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun MemberBotEditorSheet(snapshot: GoatBotFullSnapshot, onClose: () -> Unit, onSaved: () -> Unit) {
    val link = snapshot.hostLink ?: return
    val rpc = LocalRichContentScope.current?.host as? LiveViewHostRpc ?: return
    val botId = snapshot.botId ?: return
    val roster = rpc as? GoatBotRosterClient
    val initial = remember(botId) { MemberBotForm.of(snapshot) }
    var form by remember(botId) { mutableStateOf(initial) }
    var saving by remember { mutableStateOf(false) }
    var picturePending by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    val scope = rememberCoroutineScope()
    val text = rememberBotText()
    val colors = GoatTheme.colors
    val busy = saving || picturePending
    val dismissable by rememberUpdatedState(!busy)
    val canSave = !busy && snapshot.isOnline && form.name.isNotBlank() && !form.instructionsTooLong && form.tools.isValid

    fun save() {
        val changes = form.changesFrom(initial)
        if (changes.length() == 0) return onClose()
        saving = true
        error = null
        scope.launch {
            val answer = rpc.botCall(link, "update_bot", JSONObject(changes.toString()).put("botId", botId))
            saving = false
            when (answer) {
                is CoreValueResult.Failure -> error = answer.message
                is CoreValueResult.Success -> {
                    onSaved()
                    if (changes.has("defaultWorkMachineId") && MemberBotForm.savedWorkMachine(answer.value) != form.workMachineId) {
                        error = text.of(
                            "Update ${snapshot.machineName} to choose a default work machine.",
                            "기본 작업 기기를 고르려면 ${snapshot.machineName}을(를) 업데이트하세요.",
                        )
                    } else {
                        onClose()
                    }
                }
            }
        }
    }

    ModalBottomSheet(
        onDismissRequest = { if (!busy) onClose() },
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true, confirmValueChange = { dismissable }),
        containerColor = colors.screen,
        contentColor = colors.foreground,
    ) {
        Column(Modifier.fillMaxWidth().navigationBarsPadding().imePadding().padding(horizontal = 16.dp)) {
            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                TextButton(onClick = onClose, enabled = !busy) { Text(text.of("Cancel", "취소"), color = colors.foreground) }
                Text(
                    stringResource(R.string.bot_home_edit_bot),
                    style = MaterialTheme.typography.titleMedium,
                    color = colors.foreground,
                    modifier = Modifier.weight(1f).padding(horizontal = 8.dp).semantics { heading() },
                )
                TextButton(onClick = ::save, enabled = canSave) {
                    Text(if (saving) text.of("Saving…", "저장 중…") else text.of("Save", "저장"))
                }
            }
            error?.let {
                Text(it, color = colors.danger, style = MaterialTheme.typography.bodySmall, modifier = Modifier.semantics { liveRegion = LiveRegionMode.Assertive })
            }
            Column(Modifier.verticalScroll(rememberScrollState()).padding(bottom = 24.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                Text(
                    text.of(
                        "Changes reach the bot when it starts its next conversation session.",
                        "변경 사항은 봇이 다음 대화 세션을 시작할 때 적용돼요.",
                    ),
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.foregroundMuted,
                )
                FieldTitle(stringResource(R.string.bot_roster_name))
                GoatRosterTextInput(
                    value = form.name,
                    onValueChange = { if (it.length <= MemberBotForm.MAX_NAME_LENGTH) form = form.copy(name = it) },
                    label = stringResource(R.string.bot_roster_name),
                    enabled = !busy,
                )
                if (form.name.isBlank()) Hint(stringResource(R.string.bot_roster_name_required))
                FaceEditor(form, snapshot, roster, link, busy, { form = it(form) }, { picturePending = it })
                FieldTitle(stringResource(R.string.bot_roster_purpose))
                GoatRosterTextInput(
                    value = form.purpose,
                    onValueChange = { if (it.length <= MemberBotForm.MAX_PURPOSE_LENGTH) form = form.copy(purpose = it) },
                    label = stringResource(R.string.bot_roster_purpose),
                    enabled = !busy,
                    modifier = Modifier.heightIn(min = 96.dp),
                    singleLine = false,
                )
                val instructionsLabel = text.of("Instructions", "지침")
                FieldTitle(instructionsLabel)
                GoatRosterTextInput(
                    value = form.instructions,
                    onValueChange = { form = form.copy(instructions = it) },
                    label = instructionsLabel,
                    enabled = !busy,
                    modifier = Modifier.heightIn(min = 140.dp),
                    singleLine = false,
                )
                if (form.instructionsTooLong) {
                    Hint(text.of("Instructions are too long. Keep them under 16 KB.", "지침이 너무 길어요. 16KB보다 짧게 줄여 주세요."))
                }
                BehaviorEditor(form, busy, text) { form = it }
                BotToolsSection(link.transportEnvironmentId, snapshot.botName, initial.tools, form.tools, busy) { form = form.copy(tools = it) }
                WorkMachineEditor(form, snapshot, link, busy, text) { form = form.copy(workMachineId = it) }
            }
        }
    }
}

@Composable
private fun FieldTitle(text: String) = Text(text, style = MaterialTheme.typography.titleSmall, color = GoatTheme.colors.foreground)

@Composable
private fun Hint(text: String) = Text(text, style = MaterialTheme.typography.bodySmall, color = GoatTheme.colors.foregroundMuted)

@Composable
private fun ColumnScope.FaceEditor(
    form: MemberBotForm,
    snapshot: GoatBotFullSnapshot,
    roster: GoatBotRosterClient?,
    link: GoatBotHostLink,
    busy: Boolean,
    edit: ((MemberBotForm) -> MemberBotForm) -> Unit,
    onPending: (Boolean) -> Unit,
) {
    val colors = GoatTheme.colors
    val environmentId = snapshot.environmentId ?: link.transportEnvironmentId
    var tab by remember { mutableStateOf("face") }
    FieldTitle(stringResource(R.string.bot_roster_avatar))
    Box(Modifier.fillMaxWidth(), contentAlignment = Alignment.Center) {
        val preview = BotRosterEntry(
            id = snapshot.botId.orEmpty(), name = form.name, avatar = form.avatar, avatarColor = form.color,
            avatarImageUrl = form.imageUrl, avatarCrop = form.imageCrop,
        )
        BotRosterAvatar(preview, 80.dp, false, false, roster, environmentId, BotFacePlace.PREVIEW)
    }
    if (roster != null) BotsAvatarTabs(roster.botCreationCapabilities(environmentId), tab, !busy) { tab = it }
    if (tab == "face") {
        val accent = BotFaceContractBridge.isExplicitHexColor(form.color)?.let { Color(android.graphics.Color.parseColor(it)) }
        botFaceShapes.keys.chunked(4).forEach { shapes ->
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceEvenly) {
                shapes.forEach { shape ->
                    GoatFaceChoice(
                        label = stringResource(botShapeLabel(shape)),
                        isSelected = form.imageUrl == null && form.avatar == shape,
                        enabled = !busy,
                        onClick = { edit { it.copy(avatar = shape, imageUrl = null) } },
                    ) { BotDrawnFace(shape, accent, 40.dp, shape, BotFaceState.IDLE, BotFacePlace.STILL) }
                }
            }
        }
    }
    if (roster != null) {
        BotsNewBotOptions(
            service = roster, environment = environmentId, busy = busy, tab = tab, name = form.name, color = form.color,
            image = form.imageUrl, crop = form.imageCrop,
            onColor = { color -> edit { it.copy(color = color) } },
            onImage = { image -> edit { it.copy(imageUrl = image) } },
            onCrop = { crop -> edit { it.copy(imageCrop = crop) } },
            onPending = onPending,
        )
    }
}

@Composable
private fun ColumnScope.BehaviorEditor(form: MemberBotForm, busy: Boolean, text: BotText, onChange: (MemberBotForm) -> Unit) {
    val colors = GoatTheme.colors
    FieldTitle(text.of("Runtime mode", "실행 모드"))
    Column(Modifier.selectableGroup()) {
        ComposerRuntimeMode.entries.forEach { mode ->
            ChoiceRow(text.of(mode.englishLabel, mode.koreanLabel), form.runtimeMode == mode.wireValue, !busy) {
                onChange(form.copy(runtimeMode = mode.wireValue))
            }
        }
    }
    Row(
        Modifier.fillMaxWidth().heightIn(min = GoatTokens.MinTouchTarget)
            .toggleable(value = form.finalConfirm, enabled = !busy, role = Role.Switch) { onChange(form.copy(finalConfirm = it)) },
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(
                text.of("Final confirmation before external actions", "외부 작업 전 최종 확인"),
                style = MaterialTheme.typography.bodyMedium,
                color = colors.foreground,
            )
            Hint(
                text.of(
                    "Off by default: follows through end-to-end. On: pauses once to ask before sending, posting, purchasing, deleting, or submitting.",
                    "기본 꺼짐: 멈추지 않고 끝까지 완료합니다. 켜면 전송, 게시, 결제, 삭제, 최종 제출 전에 한 번 확인을 요청합니다.",
                ),
            )
        }
        Switch(checked = form.finalConfirm, onCheckedChange = null, enabled = !busy)
    }
}

/** Shown only on a host that stores the machine. A bot behind another computer cannot name one from here. */
@Composable
private fun ColumnScope.WorkMachineEditor(
    form: MemberBotForm,
    snapshot: GoatBotFullSnapshot,
    link: GoatBotHostLink,
    busy: Boolean,
    text: BotText,
    onPick: (String?) -> Unit,
) {
    val supported = remember(link.transportEnvironmentId, snapshot) {
        link.isDirect && BotHostStatusStore.current(link.transportEnvironmentId)?.executionMachineDefaults == true
    }
    if (!supported) return
    FieldTitle(text.of("Default work machine", "기본 작업 기기"))
    Hint(
        text.of(
            "The bot starts its work on this machine unless you name another one.",
            "다른 기기를 말하지 않으면 봇이 이 기기에서 작업을 시작해요.",
        ),
    )
    Column(Modifier.selectableGroup()) {
        ChoiceRow(text.of("Not set", "정하지 않음"), form.workMachineId == null, !busy) { onPick(null) }
        link.machines.forEach { machine ->
            val label = if (machine.online) machine.name else text.of("${machine.name} · Offline", "${machine.name} · 오프라인")
            ChoiceRow(label, form.workMachineId == machine.nodeId, !busy && machine.online) { onPick(machine.nodeId) }
        }
        val missing = form.workMachineId?.takeIf { id -> link.machines.none { it.nodeId == id } }
        if (missing != null) {
            val name = BotPoolRules.machineName(link.machines, missing)
            ChoiceRow(text.of("$name · Removed", "$name · 제거됨"), selected = true, enabled = false) {}
        }
    }
}

@Composable
private fun ChoiceRow(label: String, selected: Boolean, enabled: Boolean, onClick: () -> Unit) {
    val colors = GoatTheme.colors
    Row(
        Modifier.fillMaxWidth().heightIn(min = GoatTokens.MinTouchTarget)
            .selectable(selected = selected, enabled = enabled, role = Role.RadioButton, onClick = onClick),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(
            label,
            style = MaterialTheme.typography.bodyMedium,
            color = if (selected || enabled) colors.foreground else colors.foregroundMuted,
            modifier = Modifier.weight(1f),
        )
        if (selected) Icon(Icons.Outlined.Check, contentDescription = null, tint = colors.foreground, modifier = Modifier.size(18.dp))
    }
}
