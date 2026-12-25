package si.goat.mobile.features.settings.bot

import androidx.activity.compose.BackHandler
import androidx.activity.compose.LocalOnBackPressedDispatcherOwner
import androidx.activity.findViewTreeOnBackPressedDispatcherOwner
import androidx.annotation.StringRes
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.ModalBottomSheetProperties
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.SheetValue
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.saveable.listSaver
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalView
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
import si.goat.mobile.designsystem.components.GoatDiscardDialog
import si.goat.mobile.designsystem.components.GoatFaceChoice
import si.goat.mobile.designsystem.components.rememberDiscardGuard
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.bots.BOT_NEUTRAL_COLOR
import si.goat.mobile.features.bots.BotRosterEntry
import si.goat.mobile.features.bots.GoatBotRosterClient
import si.goat.mobile.features.bots.face.BotFacePlace
import si.goat.mobile.features.bots.tab.BotRosterAvatar
import si.goat.mobile.features.bots.tab.BotsAvatarTabs
import si.goat.mobile.features.bots.tab.BotsNewBotOptions
import si.goat.mobile.features.bots.tab.botFaceShapes
import si.goat.mobile.features.settings.LiveSettingsSuiteService
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.bots.editor.BotToolsSection
import si.goat.mobile.features.bots.editor.BotTools
import si.goat.mobile.features.bots.editor.WorkMachineEditor
import si.goat.mobile.features.bots.pool.BotPoolMachine

/** The host's runtime modes, narrowest first (crates/goat2-contracts RuntimeMode). */
internal val BOT_RUNTIME_MODES = listOf(
    "approval-required" to R.string.b21_bot_mode_approval,
    "auto-accept-edits" to R.string.b21_bot_mode_edits,
    "auto" to R.string.b21_bot_mode_auto,
    "full-access" to R.string.b21_bot_mode_full,
)


/**
 * A bot's editable profile. A null [instructions], [runtimeMode] or [finalConfirm], or a false [faceKnown], means this
 * phone does not know the saved value.
 */
internal data class BotProfileDraft(
    val name: String,
    val purpose: String = "",
    val instructions: String? = "",
    val avatar: String = "goat",
    val color: String? = null,
    val imageUrl: String? = null,
    val imageCrop: String? = null,
    val runtimeMode: String? = null,
    val finalConfirm: Boolean? = null,
    val faceKnown: Boolean = true,
    val tools: BotTools? = null,
    val workMachineId: String? = null,
)

/** Keeps the person's edits, and the values they started from, when the activity is recreated. */
internal val DraftSaver = listSaver<BotProfileDraft, Any?>(
    save = { with(it) { listOf(name, purpose, instructions, avatar, color, imageUrl, imageCrop, runtimeMode, finalConfirm, faceKnown, tools?.toJson()?.toString(), workMachineId) } },
    restore = {
        BotProfileDraft(
            it[0] as String, it[1] as String, it[2] as String?, it[3] as String, it[4] as String?, it[5] as String?,
            it[6] as String?, it[7] as String?, it[8] as Boolean?, it[9] as Boolean,
            (it[10] as String?)?.let { tools -> BotTools.of(JSONObject(tools)) }, it[11] as String?,
        )
    },
)

@StringRes
private fun faceLabel(shape: String): Int = when (shape) {
    "round" -> R.string.bot_roster_shape_round
    "squircle" -> R.string.bot_roster_shape_squircle
    "bean" -> R.string.bot_roster_shape_bean
    "pebble" -> R.string.bot_roster_shape_pebble
    "hex" -> R.string.bot_roster_shape_hex
    "tri" -> R.string.bot_roster_shape_triangle
    "cloud" -> R.string.bot_roster_shape_cloud
    "flower" -> R.string.bot_roster_shape_flower
    "drop" -> R.string.bot_roster_shape_drop
    "diamond" -> R.string.bot_roster_shape_diamond
    "shield" -> R.string.bot_roster_shape_shield
    "tall" -> R.string.bot_roster_shape_tall
    "cat" -> R.string.bot_roster_shape_cat
    "star" -> R.string.bot_roster_shape_star
    "clover" -> R.string.bot_roster_shape_clover
    "ghost" -> R.string.bot_roster_shape_ghost
    else -> R.string.b21_bot_face_goat
}

/** The `update_bot` fields that differ from [saved]. An unknown value is only sent once the person picked one. */
internal fun botProfilePatch(saved: BotProfileDraft, draft: BotProfileDraft): JSONObject {
    val patch = JSONObject()
    if (draft.name.trim() != saved.name.trim()) patch.put("name", draft.name.trim())
    if (draft.purpose.trim() != saved.purpose.trim()) patch.put("purpose", draft.purpose.trim())
    if (saved.instructions != null && draft.instructions != null && draft.instructions.trim() != saved.instructions.trim()) {
        patch.put("instructions", draft.instructions.trim().take(LiveSettingsSuiteService.MAX_BOT_INSTRUCTIONS_CHARS))
    }
    if (saved.faceKnown && listOf(draft.avatar, draft.color, draft.imageUrl, draft.imageCrop) != listOf(saved.avatar, saved.color, saved.imageUrl, saved.imageCrop)) {
        val face = JSONObject().put("shape", draft.avatar.ifBlank { "circle" }).put("color", draft.color ?: BOT_NEUTRAL_COLOR)
            .put("goat", draft.avatar == "goat")
        draft.imageUrl?.let { face.put("imageUrl", it).put("imageCrop", draft.imageCrop ?: "circle") }
        patch.put("face", face)
    }
    if (draft.runtimeMode != null && draft.runtimeMode != saved.runtimeMode) patch.put("runtimeMode", draft.runtimeMode)
    if (draft.finalConfirm != null && draft.finalConfirm != saved.finalConfirm) patch.put("finalConfirm", draft.finalConfirm)
    draft.tools?.takeIf { saved.tools != null && !it.isSameAs(saved.tools) }?.let { patch.put("tools", it.toJson()) }
    if (draft.workMachineId != saved.workMachineId) patch.put("defaultWorkMachineId", draft.workMachineId ?: JSONObject.NULL)
    return patch
}

/** True when the bot the computer answered with has every value of [patch]; an older computer ignores newer fields. */
internal fun botHasPatch(bot: JSONObject, patch: JSONObject): Boolean = patch.keys().asSequence().all { key ->
    when (key) {
        "tools" -> BotTools.of(bot.optJSONObject(key)).isSameAs(BotTools.of(patch.getJSONObject(key)))
        "defaultWorkMachineId" -> bot.isNull(key) == patch.isNull(key) && (patch.isNull(key) || bot.optString(key) == patch.optString(key))
        "finalConfirm" -> bot.optBoolean(key, false) == patch.getBoolean(key)
        "face" -> {
            val wanted = patch.getJSONObject(key)
            val saved = bot.optJSONObject(key)
            saved != null && listOf("shape", "color", "imageUrl", "imageCrop").all {
                saved.optString(it).equals(wanted.optString(it), ignoreCase = true)
            }
        }
        else -> bot.optString(key).trim() == patch.optString(key)
    }
}

/**
 * The values an edit started from. They outlive a recreated activity like the edit itself: compared with newer values,
 * an untouched old text would look like an edit and replace what was written on the computer meanwhile.
 */
@Composable
internal fun rememberProfileBaseline(read: () -> BotProfileDraft): BotProfileDraft = rememberSaveable(saver = DraftSaver) { read() }

/**
 * Edits the main bot (RN MobileBotEditSheet.tsx, MobileBotProfileSheet.tsx). It stays open with the person's changes
 * until [onSave] reports that the computer saved them.
 */
@OptIn(ExperimentalMaterial3Api::class, ExperimentalLayoutApi::class)
@Composable
internal fun BotProfileEditorSheet(
    saved: BotProfileDraft,
    environmentId: String?,
    roster: GoatBotRosterClient?,
    onDismiss: () -> Unit,
    /** The computers the bot can work on, or null when its computer does not keep such a choice. */
    workMachines: List<BotPoolMachine>? = null,
    onSave: suspend (JSONObject) -> M4CResult<Unit>,
) {
    val colors = GoatTheme.colors
    val scope = rememberCoroutineScope()
    var draft by rememberSaveable(stateSaver = DraftSaver) { mutableStateOf(saved) }
    var tab by remember { mutableStateOf("face") }
    var saving by remember { mutableStateOf(false) }
    var uploading by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    val busy = saving || uploading
    val patch = botProfilePatch(saved, draft)
    val canSave = !busy && draft.name.isNotBlank() && patch.length() > 0 && draft.tools?.isValid != false
    val discard = rememberDiscardGuard(isDirty = patch.length() > 0, onClose = onDismiss)
    // The sheet keeps the first of these it is given, so it reads what is true when it is asked.
    val mayHide by rememberUpdatedState({ !busy && !discard.holds() })
    val sheetState = rememberModalBottomSheetState(
        skipPartiallyExpanded = true,
        confirmValueChange = remember { { target: SheetValue -> target != SheetValue.Hidden || mayHide() } },
    )
    GoatDiscardDialog(discard)
    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = sheetState,
        containerColor = colors.screen,
        // Material hides the sheet on Back without asking, so Back is handled below.
        properties = ModalBottomSheetProperties(shouldDismissOnBackPress = false),
    ) {
        // The sheet is a window of its own and gets its own Back, while the page below passes down the page's.
        val sheetBack = LocalView.current.findViewTreeOnBackPressedDispatcherOwner() ?: LocalOnBackPressedDispatcherOwner.current
        if (sheetBack != null) CompositionLocalProvider(LocalOnBackPressedDispatcherOwner provides sheetBack) {
            BackHandler { if (mayHide()) scope.launch { sheetState.hide() }.invokeOnCompletion { onDismiss() } }
        }
        Column(
            Modifier.fillMaxWidth().verticalScroll(rememberScrollState()).padding(horizontal = 16.dp).padding(bottom = 24.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Row(Modifier.fillMaxWidth(), Arrangement.SpaceBetween, Alignment.CenterVertically) {
                TextButton(onClick = discard::close, enabled = !busy) { Text(stringResource(R.string.b21_bot_cancel)) }
                Text(stringResource(R.string.b21_bot_title), Modifier.semantics { heading() }, style = MaterialTheme.typography.titleMedium, color = colors.foreground)
                TextButton(
                    enabled = canSave,
                    onClick = {
                        saving = true
                        error = null
                        scope.launch {
                            try {
                                when (val result = onSave(patch)) {
                                    is M4CResult.Success -> onDismiss()
                                    is M4CResult.Failure -> error = result.error.message
                                }
                            } finally {
                                saving = false
                            }
                        }
                    },
                ) { Text(stringResource(if (saving) R.string.b21_bot_saving else R.string.b21_bot_save)) }
            }
            error?.let { Text(it, Modifier.semantics { liveRegion = LiveRegionMode.Assertive }, color = colors.danger) }
            Box(Modifier.fillMaxWidth(), contentAlignment = Alignment.Center) { Preview(draft, roster, environmentId) }
            if (roster != null && environmentId != null && saved.faceKnown) {
                BotsAvatarTabs(roster.botCreationCapabilities(environmentId), tab, !busy) { tab = it }
            }
            if (!saved.faceKnown) Note(R.string.b21_bot_value_locked)
            if (tab == "face" && saved.faceKnown) {
                FlowRow(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceEvenly) {
                    (listOf("goat") + botFaceShapes.keys).distinct().forEach { shape ->
                        GoatFaceChoice(
                            stringResource(R.string.b21_bot_face_a11y, stringResource(faceLabel(shape))), draft.imageUrl == null && draft.avatar == shape, !busy,
                            onClick = { draft = draft.copy(avatar = shape, imageUrl = null, imageCrop = null) },
                        ) {
                            BotRosterAvatar(BotRosterEntry("face", draft.name, avatar = shape, avatarColor = draft.color), 40.dp, false, false, place = BotFacePlace.STILL)
                        }
                    }
                }
            }
            if (roster != null && environmentId != null && saved.faceKnown) {
                BotsNewBotOptions(
                    roster, environmentId, saving, tab, draft.name, draft.color, draft.imageUrl, draft.imageCrop ?: "circle",
                    onColor = { draft = draft.copy(color = it) },
                    onImage = { draft = draft.copy(imageUrl = it, imageCrop = if (it == null) null else draft.imageCrop ?: "circle") },
                    onCrop = { draft = draft.copy(imageCrop = it) },
                    onPending = { uploading = it },
                )
            }
            ProfileField(draft.name, R.string.b21_bot_name, !busy, 1) { draft = draft.copy(name = it.take(64)) }
            ProfileField(draft.purpose, R.string.b21_bot_purpose, !busy, 2) { draft = draft.copy(purpose = it.take(4000)) }
            if (saved.instructions == null) Note(R.string.b21_bot_value_locked)
            ProfileField(draft.instructions.orEmpty(), R.string.b21_bot_instructions, !busy && saved.instructions != null, 3) {
                draft = draft.copy(instructions = it.take(LiveSettingsSuiteService.MAX_BOT_INSTRUCTIONS_CHARS))
            }
            Heading(R.string.b21_bot_mode, R.string.b21_bot_mode_detail)
            if (saved.runtimeMode == null) Note(R.string.b21_bot_value_unknown)
            Choices(BOT_RUNTIME_MODES, draft.runtimeMode, !busy) { draft = draft.copy(runtimeMode = it) }
            Heading(R.string.b21_bot_confirm, R.string.b21_bot_confirm_detail)
            if (saved.finalConfirm == null) Note(R.string.b21_bot_value_unknown)
            Choices(listOf(true to R.string.b21_bot_on, false to R.string.b21_bot_off), draft.finalConfirm, !busy) {
                draft = draft.copy(finalConfirm = it)
            }
            BotToolsSection(environmentId, saved.name, saved.tools, draft.tools, busy) { draft = draft.copy(tools = it) }
            if (workMachines != null) WorkMachineEditor(draft.workMachineId, workMachines, !busy) { draft = draft.copy(workMachineId = it) }
        }
    }
}

@Composable
private fun Preview(draft: BotProfileDraft, roster: GoatBotRosterClient?, environmentId: String?) = BotRosterAvatar(
    BotRosterEntry(
        "preview", draft.name, avatar = draft.avatar, avatarColor = draft.color,
        avatarImageUrl = draft.imageUrl, avatarCrop = draft.imageCrop,
    ),
    80.dp, false, false, roster, environmentId, BotFacePlace.PREVIEW,
)

@Composable
private fun ProfileField(value: String, label: Int, enabled: Boolean, minLines: Int, onChange: (String) -> Unit) = OutlinedTextField(
    value = value,
    onValueChange = onChange,
    label = { Text(stringResource(label)) },
    enabled = enabled,
    singleLine = minLines == 1,
    minLines = minLines,
    maxLines = if (minLines == 1) 1 else 6,
    modifier = Modifier.fillMaxWidth(),
)

@Composable
private fun Heading(title: Int, detail: Int) {
    Text(stringResource(title), style = MaterialTheme.typography.bodyLarge, color = GoatTheme.colors.foreground)
    Note(detail)
}

@Composable
private fun Note(text: Int) =
    Text(stringResource(text), style = MaterialTheme.typography.bodySmall, color = GoatTheme.colors.foregroundMuted)

@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun <T> Choices(options: List<Pair<T, Int>>, selected: T?, enabled: Boolean, onSelect: (T) -> Unit) =
    FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        options.forEach { (value, label) ->
            AutomationPillButton(
                stringResource(label), primary = value == selected, enabled = enabled, role = Role.RadioButton,
                selectedState = value == selected, onClick = { onSelect(value) },
            )
        }
    }
