package si.goat.mobile.features.bots.tab

import si.goat.mobile.designsystem.components.clearFocusOnOutsideTouch
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.ui.Alignment
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import si.goat.mobile.R
import androidx.compose.ui.res.stringResource
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.semantics.expand
import androidx.compose.ui.semantics.collapse
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.graphics.Color
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.components.GoatFaceChoice
import si.goat.mobile.designsystem.components.GoatRosterTextInput
import si.goat.mobile.core.transport.FleetMachine
import si.goat.mobile.core.transport.FleetStatus
import si.goat.mobile.designsystem.components.GoatFormSheetBack
import si.goat.mobile.designsystem.components.rememberGoatFormSheet
import si.goat.mobile.features.bots.BOT_NEUTRAL_COLOR
import si.goat.mobile.features.bots.readableBotAccent
import si.goat.mobile.features.bots.BotRosterEntry
import si.goat.mobile.features.bots.BotCreationProfile
import si.goat.mobile.features.bots.GoatBotRosterClient
import si.goat.mobile.features.bots.face.BotFacePlace
import si.goat.mobile.features.bots.face.BotFaceState

/** RN features/goat-bot/MobileBotProfileSheet.tsx:210-292, 323-436, 576-607. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun BotsNewBotSheet(initialName: String, machineName: String, busy: Boolean, error: String?,
    onClose: () -> Unit, onCreate: (String, String, String) -> Unit,
    machines: List<FleetMachine> = emptyList(), onSelectMachine: (String) -> Unit = {},
    canSubmit: Boolean = true, unavailableReason: String? = null,
    service: GoatBotRosterClient? = null, environmentId: String? = null, mainName: String = "GOAT Bot",
    onCreateProfile: ((BotCreationProfile) -> Unit)? = null) {
    var name by remember { mutableStateOf(initialName) }
    var purpose by remember { mutableStateOf("") }
    var avatar by remember { mutableStateOf("squircle") }
    var color by remember(environmentId) { mutableStateOf<String?>(null) }
    var imageUrl by remember(environmentId) { mutableStateOf<String?>(null) }
    var crop by remember(environmentId) { mutableStateOf("circle") }
    var modelId by remember(environmentId) { mutableStateOf<String?>(null) }
    var avatarTab by remember(environmentId) { mutableStateOf("face") }
    var profileBusy by remember(environmentId) { mutableStateOf(false) }
    val effectiveBusy = busy || profileBusy
    // A computer stores this color when it gets none, so it is what the faces show and what is sent.
    val shownColor = color ?: BOT_NEUTRAL_COLOR
    val sentColor = shownColor.takeIf { color != null || (service != null && environmentId != null && service.botCreationCapabilities(environmentId).accent) }
    var more by remember { mutableStateOf(false) }
    var choosingMachine by remember { mutableStateOf(false) }
    var nameChecked by remember { mutableStateOf(false) }
    var nameTyped by remember { mutableStateOf(false) }
    val hasText = (nameTyped && name.isNotBlank() && name != initialName) || purpose.isNotBlank()
    val sheet = rememberGoatFormSheet(isDirty = hasText, isBusy = effectiveBusy, onClose = onClose)
    val nameLabel = stringResource(R.string.bot_roster_name)
    ModalBottomSheet(onDismissRequest = { if (!effectiveBusy) onClose() }, modifier = Modifier.clearFocusOnOutsideTouch(), sheetState = sheet.state, properties = sheet.properties, containerColor = GoatTheme.colors.screen) {
        GoatFormSheetBack(sheet)
        Column(Modifier.fillMaxWidth().verticalScroll(rememberScrollState()).padding(horizontal = 16.dp)) {
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
                TextButton(onClick = sheet.close, enabled = !effectiveBusy) { Text(stringResource(R.string.bot_roster_cancel)) }
                Text(stringResource(R.string.bot_roster_new), Modifier.padding(top = 12.dp).semantics { heading() }, fontSize = 16.sp, fontWeight = FontWeight.SemiBold)
                TextButton(onClick = { if (!effectiveBusy && canSubmit) { if (name.isBlank()) nameChecked = true else if (onCreateProfile != null) onCreateProfile(BotCreationProfile(name.trim(), purpose, avatar, sentColor, imageUrl, modelId, if (imageUrl == null) null else crop)) else onCreate(name.trim(), purpose, avatar) } }, enabled = !effectiveBusy && canSubmit,
                    modifier = Modifier.semantics { if (!canSubmit && unavailableReason != null) stateDescription = unavailableReason }) { Text(if (busy) stringResource(R.string.bot_roster_creating) else stringResource(R.string.bot_roster_create)) }
            }
            if (!effectiveBusy && !canSubmit && unavailableReason != null) Text(unavailableReason, modifier = Modifier.clearAndSetSemantics { }, color = GoatTheme.colors.foregroundMuted)
            if (error != null) Text(error, modifier = Modifier.semantics { liveRegion = LiveRegionMode.Assertive }, color = GoatTheme.colors.danger)
            Text(stringResource(R.string.bot_roster_intro), color = GoatTheme.colors.foregroundMuted)
            val available = machines.filter { it.status == FleetStatus.ONLINE }
            Row(Modifier.fillMaxWidth().heightIn(min = 48.dp), horizontalArrangement = Arrangement.SpaceBetween) {
                Text(stringResource(R.string.bot_roster_runs_on), color = GoatTheme.colors.foregroundMuted)
                TextButton(
                    onClick = { choosingMachine = !choosingMachine },
                    enabled = (available.size > 1 || (!canSubmit && available.isNotEmpty())) && !effectiveBusy,
                ) { Text(machineName) }
            }
            if (choosingMachine) available.forEach { machine ->
                TextButton(onClick = { onSelectMachine(machine.id); choosingMachine = false }) { Text(machine.label) }
            }
            Text(stringResource(R.string.bot_roster_name))
            GoatRosterTextInput(value = name, onValueChange = { if (it.length <= 64) { name = it; nameTyped = true } }, enabled = !effectiveBusy,
                label = nameLabel, modifier = Modifier.onFocusChanged { if (!it.isFocused && nameTyped) nameChecked = true })
            if (nameChecked && name.isBlank()) Text(stringResource(R.string.bot_roster_name_required), color = GoatTheme.colors.foregroundMuted)
            Text(stringResource(R.string.bot_roster_avatar), Modifier.padding(top = 12.dp))
            val colors = GoatTheme.colors
            Box(Modifier.fillMaxWidth(), contentAlignment = Alignment.Center) {
                BotRosterAvatar(BotRosterEntry("preview", name, avatar = avatar, avatarColor = shownColor, avatarImageUrl = imageUrl, avatarCrop = crop), 80.dp, false, false, service, environmentId, BotFacePlace.PREVIEW)
            }
            if (service != null && environmentId != null) {
                BotsAvatarTabs(service.botCreationCapabilities(environmentId), avatarTab, !effectiveBusy) { avatarTab = it }
            }
            if (avatarTab == "face") {
            Box(Modifier.fillMaxWidth(), contentAlignment = Alignment.Center) {
                TextButton(onClick = { avatar = botFaceShapes.keys.random(); imageUrl = null }, enabled = !effectiveBusy) { Text(stringResource(R.string.bot_roster_shuffle)) }
            }
            botFaceShapes.keys.toList().chunked(4).forEach { shapes ->
                Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceEvenly) {
                    shapes.forEach { shape ->
                        val label = stringResource(botShapeLabel(shape))
                        GoatFaceChoice(label, imageUrl == null && avatar == shape, !effectiveBusy, onClick = { avatar = shape; imageUrl = null }) {
                            BotDrawnFace(shape, readableBotAccent(Color(android.graphics.Color.parseColor(shownColor)), colors), 40.dp, shape, BotFaceState.IDLE, BotFacePlace.STILL)
                        }
                    }
                }
            }
            }
            if (service != null && environmentId != null) {
                key(environmentId) {
                    BotsNewBotOptions(service, environmentId, busy, avatarTab, name, shownColor, imageUrl, crop,
                        onColor = { color = it }, onImage = { imageUrl = it }, onCrop = { crop = it },
                        onPending = { profileBusy = it })
                }
            }
            TextButton(onClick = { more = !more }, modifier = Modifier.semantics { if (more) collapse { more = false; true } else expand { more = true; true } }) { Text(stringResource(R.string.bot_roster_more)) }
            if (more) {
                Text(stringResource(R.string.bot_roster_purpose))
                GoatRosterTextInput(value = purpose, onValueChange = { if (it.length <= 4000) purpose = it }, enabled = !effectiveBusy,
                    modifier = Modifier.heightIn(min = 120.dp), label = stringResource(R.string.bot_roster_purpose),
                    placeholder = stringResource(R.string.bot_roster_purpose_hint), singleLine = false)
                if (service != null && environmentId != null) {
                    BotsNewBotModels(service, environmentId, mainName, modelId, effectiveBusy) { modelId = it }
                }
            }
        }
    }
}

/** RN features/goat-bot/MobileBotProfileSheet.tsx:104-110. */
internal fun botShapeLabel(shape: String): Int = when (shape) {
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
    else -> error("Unknown bot shape: $shape")
}
