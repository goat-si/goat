package si.goat.mobile.designsystem.components.fleet

import si.goat.mobile.designsystem.components.clearFocusOnOutsideTouch
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material.icons.outlined.Add
import androidx.compose.material.icons.outlined.PushPin
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.unit.dp
import si.goat.mobile.core.transport.FleetFilter
import si.goat.mobile.core.transport.FleetListItem
import si.goat.mobile.core.transport.FleetMachine
import si.goat.mobile.core.transport.FleetStatus
import si.goat.mobile.core.transport.buildFleetSwitcherListItems
import si.goat.mobile.core.transport.computeFleetCounts
import si.goat.mobile.features.bots.string
import si.goat.mobile.R
import si.goat.mobile.designsystem.theme.GoatTheme

/** RN FleetSwitcherSheet.tsx:277-306 uses packages/goat2-client/src/hubPolicy.ts:10-43. */
private val laptopPattern = Regex("\\b(macbook|laptop|notebook|thinkpad|xps|ultrabook|surface\\s*laptop|chromebook|zenbook|gram)\\b", RegexOption.IGNORE_CASE)

/** RN apps/mobile/src/features/fleet/FleetSwitcherSheet.tsx:96-467. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun FleetSwitcherSheet(
    machines: List<FleetMachine>, onClose: () -> Unit, onSelect: (String?) -> Unit,
    onPair: (() -> Unit)?, selectedId: String? = null, pinnedIds: List<String> = emptyList(),
    recentIds: List<String> = emptyList(), allowAllOption: Boolean = false, preserveOrder: Boolean = false,
    hubId: String? = null, onTogglePin: ((String) -> Unit)? = null, onSetHub: ((String) -> Unit)? = null,
) {
    var query by remember { mutableStateOf("") }
    var filter by remember { mutableStateOf(FleetFilter.ALL) }
    var confirmHub by remember { mutableStateOf(false) }
    val colors = GoatTheme.colors
    val searchLabel = stringResource(R.string.fleet_search)
    val counts = computeFleetCounts(machines)
    val currentHub = machines.find { it.id == hubId }
    val standby = if (currentHub != null && currentHub.status != FleetStatus.ONLINE && onSetHub != null)
        machines.filter { it.id != hubId && it.status == FleetStatus.ONLINE }.sortedBy { laptopPattern.containsMatchIn(it.label) }.firstOrNull() else null
    fun close() { query = ""; filter = FleetFilter.ALL; onClose() }
    val list = buildFleetSwitcherListItems(machines, query, filter, pinnedIds, recentIds, allowAllOption, preserveOrder)
    val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    ModalBottomSheet(onDismissRequest = ::close, modifier = Modifier.clearFocusOnOutsideTouch(), sheetState = sheetState, containerColor = colors.screen,
        shape = androidx.compose.foundation.shape.RoundedCornerShape(topStart = 20.dp, topEnd = 20.dp)) {
    if (confirmHub && standby != null && currentHub != null) {
        val note = if (laptopPattern.containsMatchIn(standby.label)) "\n\n" + stringResource(R.string.fleet_hub_laptop) else ""
        AlertDialog(onDismissRequest = { confirmHub = false }, title = { Text(stringResource(R.string.fleet_hub_question, standby.label)) },
            text = { Text(stringResource(R.string.fleet_hub_explanation, standby.label, currentHub.label) + note) },
            confirmButton = { TextButton(onClick = { confirmHub = false; onSetHub?.invoke(standby.id) }) { Text(stringResource(R.string.fleet_hub_confirm)) } },
            dismissButton = { TextButton(onClick = { confirmHub = false }) { Text(stringResource(R.string.fleet_cancel)) } })
    }
        Column(Modifier.fillMaxWidth().fillMaxHeight(0.88f).navigationBarsPadding()) {
            Row(Modifier.fillMaxWidth().padding(horizontal = 16.dp), verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                Text(stringResource(R.string.fleet_machines), Modifier.weight(1f), style = MaterialTheme.typography.titleLarge)
                Text("${counts.online}/${counts.total}", style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
                IconButton(onClick = ::close, modifier = Modifier.size(44.dp).clip(CircleShape).background(colors.groupedCard)) { Icon(Icons.Outlined.Close, stringResource(R.string.fleet_close), Modifier.size(16.dp), tint = colors.foreground) }
            }
            if (standby != null && currentHub != null) {
                Column(Modifier.fillMaxWidth().padding(horizontal = 16.dp).clip(MaterialTheme.shapes.medium).background(colors.groupedCard).padding(12.dp)) {
                    Text(stringResource(R.string.fleet_hub_offline, currentHub.label), style = MaterialTheme.typography.labelLarge)
                    Text(stringResource(R.string.fleet_hub_switch, standby.label), style = MaterialTheme.typography.bodySmall)
                    TextButton(onClick = { confirmHub = true }) { Text(stringResource(R.string.fleet_hub_set, standby.label)) }
                }
            }
            FleetSearchField(query, { query = it }, searchLabel, stringResource(R.string.fleet_clear))
            Row(Modifier.horizontalScroll(rememberScrollState()).padding(horizontal = 16.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                listOf(Triple(FleetFilter.ALL, stringResource(R.string.fleet_all), counts.total), Triple(FleetFilter.NEEDS_YOU, stringResource(R.string.fleet_needs), counts.needsYou),
                    Triple(FleetFilter.ONLINE, stringResource(R.string.fleet_online), counts.online), Triple(FleetFilter.OFFLINE, stringResource(R.string.fleet_offline), counts.offline)).forEach { (value, label, count) ->
                    FleetFilterPill(label = label, count = count, active = filter == value, onClick = { filter = value })
                }
            }
            if (list.isEmpty()) {
                Column(Modifier.weight(1f).fillMaxWidth().padding(24.dp), horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.Center) {
                    Text(if (machines.isEmpty()) stringResource(R.string.fleet_no_paired) else stringResource(R.string.fleet_no_matching), style = MaterialTheme.typography.titleMedium)
                    Text(if (machines.isEmpty()) stringResource(R.string.fleet_pair_explanation) else stringResource(R.string.fleet_search_explanation), style = MaterialTheme.typography.bodySmall)
                }
            } else LazyColumn(Modifier.weight(1f)) {
                items(list, key = { it.key }) { item ->
                    when (item) {
                        is FleetListItem.Section -> Row(Modifier.fillMaxWidth().padding(start = 16.dp, end = 16.dp, top = 12.dp), horizontalArrangement = Arrangement.SpaceBetween) {
                            Text(when (item.name) { "pinned" -> stringResource(R.string.fleet_pinned); "recent" -> stringResource(R.string.fleet_recent); else -> stringResource(R.string.fleet_all_machines) }, style = MaterialTheme.typography.labelSmall, color = colors.foregroundMuted)
                            Text("${item.count}", style = MaterialTheme.typography.labelSmall, color = colors.foregroundMuted)
                        }
                        is FleetListItem.AllMachines -> FleetMachineRow(
                            label = stringResource(R.string.fleet_all_machines),
                            meta = stringResource(R.string.fleet_online_count, item.counts.online, item.counts.total),
                            dot = colors.statusOnline, isSelected = selectedId == null,
                            onSelect = { onSelect(null); close() })
                        is FleetListItem.Machine -> {
                            val machine = item.machine
                            val status = when (machine.status) { FleetStatus.ONLINE -> stringResource(R.string.fleet_online); FleetStatus.CONNECTING -> stringResource(R.string.fleet_connecting); FleetStatus.SLEEPING -> stringResource(R.string.fleet_sleeping); FleetStatus.OFFLINE -> stringResource(R.string.fleet_offline); FleetStatus.SWITCHED_OFF -> stringResource(R.string.fleet_switched_off); FleetStatus.ERROR -> stringResource(R.string.fleet_error) }
                            val meta = when { machine.waitingCount > 0 -> stringResource(R.string.fleet_needs_count, machine.waitingCount); machine.runningCount > 0 -> stringResource(R.string.fleet_working_count, status, machine.runningCount); else -> status }
                            val dot = when { machine.waitingCount > 0 || machine.status == FleetStatus.CONNECTING -> colors.attention; machine.status == FleetStatus.ONLINE -> colors.statusOnline; machine.status == FleetStatus.ERROR -> colors.danger; else -> colors.foregroundMuted }
                            val hubLabel = if (machines.size >= 2 && machine.id == hubId) stringResource(R.string.fleet_hub) else null
                            val metaColor = when { machine.waitingCount > 0 -> colors.attention; machine.status == FleetStatus.ERROR -> colors.danger; else -> colors.foregroundMuted }
                            FleetMachineRow(machine.label, meta, dot, selectedId == machine.id, hubLabel = hubLabel, metaColor = metaColor,
                                onSelect = { onSelect(machine.id); close() }, pinned = item.pinned,
                                pinLabel = if (onTogglePin == null) null else if (item.pinned) stringResource(R.string.fleet_unpin, machine.label) else stringResource(R.string.fleet_pin, machine.label),
                                onTogglePin = onTogglePin?.let { toggle -> { toggle(machine.id) } })
                        }
                    }
                }
            }
            if (onPair != null) {
            HorizontalDivider()
            Button(onClick = { close(); onPair() }, modifier = Modifier.fillMaxWidth().padding(8.dp), shape = CircleShape,
                colors = ButtonDefaults.buttonColors(containerColor = colors.primary, contentColor = colors.onPrimary)) { Icon(Icons.Outlined.Add, null, Modifier.size(18.dp)); Spacer(Modifier.width(6.dp)); Text(stringResource(R.string.fleet_pair)) }
            }
        }
    }
}
