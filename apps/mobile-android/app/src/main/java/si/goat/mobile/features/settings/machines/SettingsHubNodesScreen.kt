package si.goat.mobile.features.settings.machines

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import si.goat.mobile.R
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import si.goat.mobile.features.pairing.pairing.ConnectHubIntent
import si.goat.mobile.designsystem.l10n.appCopy
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatRadius
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.settings.bot.AutomationPillButton
import si.goat.mobile.features.settings.SettingsActions
import si.goat.mobile.features.settings.SettingsHubDevice
import si.goat.mobile.features.settings.SettingsRoute
import si.goat.mobile.features.settings.localizedSettingsText
import si.goat.mobile.features.settings.snapshotFor
import si.goat.mobile.features.settings.SettingsSuiteSnapshot
import si.goat.mobile.features.settings.SettingsSuiteViewModel
import si.goat.mobile.features.settings.SettingsTarget
import si.goat.mobile.features.settings.account.hubDevices
import si.goat.mobile.features.settings.account.machines
import si.goat.mobile.features.settings.routeFor
import si.goat.mobile.features.settings.pages.selected
import si.goat.mobile.features.settings.pages.SettingsSwitch

/**
 * Pure presentation model for Settings > Hub devices (RN SettingsHubNodes--default.png &
 * SettingsHubNodesRouteScreen.tsx:86-566).
 */
internal data class SettingsHubNodesUiModel(
    val hubId: String?,
    val hubLabel: String?,
    val hubConnected: Boolean,
    val supportsHubAccess: Boolean,
    val supportsDisposableAttach: Boolean,
    val supportsDeviceList: Boolean,
    val linkStateError: String?,
    val devices: List<SettingsHubDevice>,
)

internal object SettingsHubNodesLogic {
    const val JOIN_CLOUD_TITLE = "Join new cloud machines"
    const val JOIN_CLOUD_BODY =
        "A cloud machine this computer creates joins as a Child the first time it is used: GOAT installs OpenCodex and Codex, links it, and verifies one request through Home. Off: new machines stay standalone, and linked ones stay linked."
    const val ATTACH_DISPOSABLE_TITLE = "Attach disposable machines"
    const val ATTACH_DISPOSABLE_UNSUPPORTED = "Update GOAT on this computer to attach disposable machines."
    const val ADD_DEVICES_HELPER = "Add devices from the computer's Settings on desktop or web."
    const val OLDER_HUB_NOTICE =
        "This computer runs an older GOAT without a device list. Update GOAT on it to manage its devices here."
    const val NO_DEVICES_LABEL = "No devices added yet."

    fun updateHubBody(hubLabel: String): String =
        "$hubLabel runs a GOAT that cannot open its devices for this phone. Update GOAT there, then pair again with access to its devices."

    fun build(snapshot: SettingsSuiteSnapshot, selectedHubId: String? = null): SettingsHubNodesUiModel {
        val hubMachines = snapshot.machines.filter { it.isHub }
        val activeMachine = selectedHubId?.let { id -> snapshot.machines.firstOrNull { it.id == id } }
            ?: hubMachines.firstOrNull { it.online }
            ?: hubMachines.firstOrNull()
            ?: snapshot.machines.firstOrNull()
        val hubEnv = activeMachine?.let { m -> snapshot.environments.firstOrNull { it.id == m.id } }
            ?: snapshot.environments.firstOrNull { it.connected }
            ?: snapshot.environments.firstOrNull()
        val label = activeMachine?.label ?: hubEnv?.label
        val connected = activeMachine?.online ?: hubEnv?.connected ?: false
        val outdated = activeMachine?.serverUpdateRequired == true
        return SettingsHubNodesUiModel(
            hubId = activeMachine?.id ?: hubEnv?.id,
            hubLabel = label,
            hubConnected = connected,
            supportsHubAccess = !outdated,
            supportsDisposableAttach = !outdated && connected,
            supportsDeviceList = !outdated,
            linkStateError = if (outdated) {
                "Could not read OpenCodex link state. SocketReadError: Method \"server.getHostStatus\" is not supported by this host"
            } else {
                null
            },
            devices = snapshot.hubDevices,
        )
    }
}

/**
 * Dedicated Hub devices screen matching RN SettingsHubNodes--default.png and
 * SettingsHubNodesRouteScreen.tsx:86-566.
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun SettingsHubNodesScreen(
    viewModel: SettingsSuiteViewModel,
    actions: SettingsActions,
) {
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    val snapshot = state.snapshotFor(SettingsRoute.HUB_DEVICES) ?: return
    val colors = GoatTheme.colors

    val hubCandidates = remember(snapshot.machines) { snapshot.machines.filter { it.isHub } }
    var selectedHubId by remember(hubCandidates) { mutableStateOf(hubCandidates.firstOrNull()?.id) }
    val model = remember(snapshot, selectedHubId) { SettingsHubNodesLogic.build(snapshot, selectedHubId) }

    var joinNewCloudMachines by remember(model.hubId) { mutableStateOf(false) }
    var attachDisposableEnabled by remember(model.hubId) { mutableStateOf(false) }
    var connectDevicesProxy by remember(model.hubId) { mutableStateOf(false) }
    var checkingAll by remember { mutableStateOf(false) }
    var retryMessage by remember { mutableStateOf<String?>(null) }
    val childJoinByDevice = remember { mutableStateMapOf<String, Boolean>() }

    LazyColumn(
        contentPadding = PaddingValues(horizontal = 20.dp, vertical = 16.dp),
        verticalArrangement = Arrangement.spacedBy(16.dp),
    ) {
        if (model.hubLabel == null) {
            item {
                Text(
                    text = localizedSettingsText("Choose a computer to see its devices."),
                    style = MaterialTheme.typography.bodyLarge,
                    color = colors.foregroundMuted,
                )
            }
            return@LazyColumn
        }

        if (hubCandidates.size > 1) {
            item(key = "hub-selector") {
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text(
                        text = localizedSettingsText("Choose a computer"),
                        style = MaterialTheme.typography.labelLarge,
                        color = colors.foregroundMuted,
                    )
                    Surface(
                        color = colors.card,
                        shape = RoundedCornerShape(GoatRadius.Card),
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        Column(Modifier.fillMaxWidth().padding(12.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                            FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                                hubCandidates.forEach { hub ->
                                    val selected = hub.id == model.hubId
                                    AutomationPillButton(
                                        label = hub.label,
                                        primary = selected,
                                        role = Role.RadioButton,
                                        selectedState = selected,
                                        onClick = { selectedHubId = hub.id },
                                    )
                                }
                            }
                        }
                    }
                }
            }
        }

        item(key = "hub-label") {
            Text(
                text = "${appCopy()("Computer")}: ${model.hubLabel}",
                style = MaterialTheme.typography.bodyLarge.copy(fontSize = 15.sp, fontWeight = FontWeight.Medium),
                color = colors.foreground,
            )
        }

        if (!model.hubConnected) {
            item(key = "hub-disconnected") {
                Text(
                    text = localizedSettingsText("${model.hubLabel} is disconnected. Reconnect to manage its devices."),
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.foregroundMuted,
                )
            }
            return@LazyColumn
        }

        if (!model.supportsHubAccess) {
            item(key = "hub-update-notice") {
                val scanTarget = SettingsTarget.PairMachine(intent = ConnectHubIntent.HUB, routeFor = model.hubId)
                Surface(
                    color = colors.card,
                    shape = RoundedCornerShape(GoatRadius.Card),
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    Column(
                        modifier = Modifier.fillMaxWidth().padding(16.dp),
                        verticalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        Text(
                            text = localizedSettingsText("Update GOAT on the computer"),
                            style = MaterialTheme.typography.titleMedium.copy(fontSize = 16.sp, fontWeight = FontWeight.SemiBold),
                            color = colors.foreground,
                        )
                        Text(
                            text = localizedSettingsText(SettingsHubNodesLogic.updateHubBody(model.hubLabel)),
                            style = MaterialTheme.typography.bodyMedium,
                            color = colors.foregroundMuted,
                        )
                        if (actions.canOpen(scanTarget)) {
                            AutomationPillButton(
                                label = localizedSettingsText("Scan new QR"),
                                onClick = { actions.open(scanTarget) },
                            )
                        }
                    }
                }
            }
        }

        item(key = "add-devices-helper") {
            Text(
                text = localizedSettingsText(SettingsHubNodesLogic.ADD_DEVICES_HELPER),
                style = MaterialTheme.typography.bodyMedium,
                color = colors.foregroundMuted,
            )
        }

        item(key = "join-cloud-machines") {
            Surface(
                color = colors.card,
                shape = RoundedCornerShape(GoatRadius.Card),
                modifier = Modifier.fillMaxWidth(),
            ) {
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .toggleable(
                            value = joinNewCloudMachines,
                            enabled = model.supportsHubAccess,
                            role = Role.Switch,
                            onValueChange = { joinNewCloudMachines = it },
                        )
                        .padding(16.dp),
                    verticalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(12.dp),
                    ) {
                        Text(
                            text = localizedSettingsText(SettingsHubNodesLogic.JOIN_CLOUD_TITLE),
                            style = MaterialTheme.typography.titleMedium.copy(fontSize = 16.sp, fontWeight = FontWeight.SemiBold),
                            color = colors.foreground,
                            modifier = Modifier.weight(1f),
                        )
                        SettingsSwitch(
                            checked = joinNewCloudMachines,
                            onCheckedChange = null,
                            enabled = model.supportsHubAccess,
                        )
                    }
                    Text(
                        text = localizedSettingsText(SettingsHubNodesLogic.JOIN_CLOUD_BODY),
                        style = MaterialTheme.typography.bodyMedium,
                        color = colors.foregroundMuted,
                    )
                }
            }
        }

        item(key = "attach-disposable") {
            Surface(
                color = colors.card,
                shape = RoundedCornerShape(GoatRadius.Card),
                modifier = Modifier.fillMaxWidth(),
            ) {
                Column(
                    modifier = Modifier.fillMaxWidth().padding(16.dp),
                    verticalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    if (!model.supportsDisposableAttach) {
                        Text(
                            text = localizedSettingsText(SettingsHubNodesLogic.ATTACH_DISPOSABLE_TITLE),
                            style = MaterialTheme.typography.titleMedium.copy(fontSize = 16.sp, fontWeight = FontWeight.SemiBold),
                            color = colors.foreground,
                        )
                        Text(
                            text = localizedSettingsText(SettingsHubNodesLogic.ATTACH_DISPOSABLE_UNSUPPORTED),
                            style = MaterialTheme.typography.bodyMedium,
                            color = colors.foregroundMuted,
                        )
                    } else {
                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .toggleable(
                                    value = attachDisposableEnabled,
                                    role = Role.Switch,
                                    onValueChange = { attachDisposableEnabled = it },
                                ),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(12.dp),
                        ) {
                            Text(
                                text = localizedSettingsText(SettingsHubNodesLogic.ATTACH_DISPOSABLE_TITLE),
                                style = MaterialTheme.typography.titleMedium.copy(fontSize = 16.sp, fontWeight = FontWeight.SemiBold),
                                color = colors.foreground,
                                modifier = Modifier.weight(1f),
                            )
                            SettingsSwitch(checked = attachDisposableEnabled, onCheckedChange = null)
                        }
                        Text(
                            text = localizedSettingsText("Allow disposable cloud machines started from this computer to join automatically with standing 30-day consent."),
                            style = MaterialTheme.typography.bodyMedium,
                            color = colors.foregroundMuted,
                        )
                        if (attachDisposableEnabled) {
                            AutomationPillButton(
                                label = localizedSettingsText("Refresh machines"),
                                onClick = { viewModel.load(preserveStatus = true) },
                            )
                        }
                    }
                }
            }
        }

        if (snapshot.goatConnectEnabled) {
            item(key = "connect-devices-proxy") {
                Surface(
                    color = colors.card,
                    shape = RoundedCornerShape(GoatRadius.Card),
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    Column(
                        modifier = Modifier
                            .fillMaxWidth()
                            .toggleable(
                                value = connectDevicesProxy,
                                enabled = model.supportsHubAccess,
                                role = Role.Switch,
                                onValueChange = { connectDevicesProxy = it },
                            )
                            .padding(16.dp),
                        verticalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(12.dp),
                        ) {
                            Text(
                                text = localizedSettingsText("Allow GOAT Connect devices to reach linked computers"),
                                style = MaterialTheme.typography.titleMedium.copy(fontSize = 16.sp, fontWeight = FontWeight.SemiBold),
                                color = colors.foreground,
                                modifier = Modifier.weight(1f),
                            )
                            SettingsSwitch(
                                checked = connectDevicesProxy,
                                onCheckedChange = null,
                                enabled = model.supportsHubAccess,
                            )
                        }
                        Text(
                            text = localizedSettingsText("Allows paired GOAT Connect clients to reach the devices this computer manages through it."),
                            style = MaterialTheme.typography.bodyMedium,
                            color = colors.foregroundMuted,
                        )
                    }
                }
            }
        }

        if (!model.supportsDeviceList) {
            item(key = "older-hub-notice") {
                Text(
                    text = localizedSettingsText(SettingsHubNodesLogic.OLDER_HUB_NOTICE),
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.foregroundMuted,
                )
            }
        } else {
            item(key = "check-all") {
                AutomationPillButton(
                    label = localizedSettingsText(if (checkingAll) "Checking\u2026" else "Check all"),
                    enabled = !checkingAll,
                    onClick = {
                        checkingAll = true
                        viewModel.load(preserveStatus = true)
                        checkingAll = false
                    },
                )
            }
        }

        model.linkStateError?.let { linkErr ->
            item(key = "link-state-error") {
                Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                    Text(
                        text = localizedSettingsText(linkErr),
                        style = MaterialTheme.typography.bodyMedium,
                        color = colors.foregroundMuted,
                    )
                    Surface(
                        color = colors.card,
                        shape = RoundedCornerShape(999.dp),
                        modifier = Modifier
                            .heightIn(min = 44.dp)
                            .border(GoatLayout.BorderWidth, colors.border, RoundedCornerShape(999.dp))
                            .clickable(role = Role.Button) {
                                retryMessage = "Retrying link status\u2026"
                                viewModel.load(preserveStatus = true)
                            },
                    ) {
                        Box(
                            modifier = Modifier.padding(horizontal = 18.dp, vertical = 10.dp),
                            contentAlignment = Alignment.Center,
                        ) {
                            Text(
                                text = stringResource(R.string.action_try_again),
                                style = MaterialTheme.typography.labelLarge,
                                color = colors.foreground,
                            )
                        }
                    }
                    retryMessage?.let { msg ->
                        Text(localizedSettingsText(msg), style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
                    }
                }
            }
        }

        if (model.devices.isEmpty()) {
            item(key = "no-devices") {
                Text(
                    text = localizedSettingsText(SettingsHubNodesLogic.NO_DEVICES_LABEL),
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.foregroundMuted,
                )
            }
        } else {
            model.devices.forEach { device ->
                item(key = "hub-device-${device.id}") {
                    val joinAsChild = childJoinByDevice[device.id] ?: false
                    Surface(
                        color = colors.card,
                        shape = RoundedCornerShape(GoatRadius.Card),
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        Column(
                            modifier = Modifier.fillMaxWidth().padding(16.dp),
                            verticalArrangement = Arrangement.spacedBy(10.dp),
                        ) {
                            Row(
                                modifier = Modifier.fillMaxWidth(),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(8.dp),
                            ) {
                                Box(
                                    modifier = Modifier
                                        .size(8.dp)
                                        .clip(CircleShape)
                                        .background(if (device.connected) colors.statusOnline else colors.foregroundTertiary),
                                )
                                Text(
                                    text = device.label,
                                    style = MaterialTheme.typography.titleMedium.copy(fontWeight = FontWeight.SemiBold),
                                    color = colors.foreground,
                                    modifier = Modifier.weight(1f),
                                )
                                Text(
                                    text = localizedSettingsText(if (device.connected) "Connected" else "Offline"),
                                    style = MaterialTheme.typography.bodySmall,
                                    color = colors.foregroundMuted,
                                )
                            }
                            Row(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .toggleable(
                                        value = joinAsChild,
                                        role = Role.Switch,
                                        onValueChange = { childJoinByDevice[device.id] = it },
                                    ),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(12.dp),
                            ) {
                                Text(
                                    text = localizedSettingsText("Join as OpenCodex Child after each SSH setup"),
                                    style = MaterialTheme.typography.bodySmall,
                                    color = colors.foregroundMuted,
                                    modifier = Modifier.weight(1f),
                                )
                                SettingsSwitch(checked = joinAsChild, onCheckedChange = null)
                            }
                            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                                AutomationPillButton(
                                    label = localizedSettingsText("Check"),
                                    onClick = { viewModel.load(preserveStatus = true) },
                                )
                            }
                        }
                    }
                }
            }
        }
    }
}
