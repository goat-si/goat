package si.goat.mobile.ui.components.fleet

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
import si.goat.mobile.core.*
import si.goat.mobile.R
import si.goat.mobile.ui.theme.GoatTheme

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
    ModalBottomSheet(onDismissRequest = ::close, sheetState = sheetState, containerColor = colors.screen) {
    if (confirmHub && standby != null && currentHub != null) {
        val note = if (laptopPattern.containsMatchIn(standby.label)) "\n\n" + stringResource(R.string.fleet_hub_laptop) else ""
        AlertDialog(onDismissRequest = { confirmHub = false }, title = { Text(stringResource(R.string.fleet_hub_question, standby.label)) },
            text = { Text(stringResource(R.string.fleet_hub_explanation, standby.label, currentHub.label) + note) },
            confirmButton = { TextButton(onClick = { confirmHub = false; onSetHub?.invoke(standby.id) }) { Text(stringResource(R.string.fleet_hub_confirm)) } },
            dismissButton = { TextButton(onClick = { confirmHub = false }) { Text(stringResource(R.string.fleet_cancel)) } })
    }
        Column(Modifier.fillMaxWidth().fillMaxHeight(0.88f).navigationBarsPadding()) {
            Row(Modifier.fillMaxWidth().padding(horizontal = 16.dp), verticalAlignment = Alignment.CenterVertically) {
                Text(stringResource(R.string.fleet_machines), Modifier.weight(1f), style = MaterialTheme.typography.titleLarge)
                Text("${counts.online}/${counts.total}", style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
                IconButton(onClick = ::close) { Icon(Icons.Outlined.Close, stringResource(R.string.fleet_close)) }
            }
            if (standby != null && currentHub != null) {
                Column(Modifier.fillMaxWidth().padding(horizontal = 16.dp).clip(MaterialTheme.shapes.medium).background(colors.groupedCard).padding(12.dp)) {
                    Text(stringResource(R.string.fleet_hub_offline, currentHub.label), style = MaterialTheme.typography.labelLarge)
                    Text(stringResource(R.string.fleet_hub_switch, standby.label), style = MaterialTheme.typography.bodySmall)
                    TextButton(onClick = { confirmHub = true }) { Text(stringResource(R.string.fleet_hub_set, standby.label)) }
                }
            }
            OutlinedTextField(value = query, onValueChange = { query = it }, singleLine = true,
                keyboardOptions = KeyboardOptions(capitalization = KeyboardCapitalization.None, autoCorrectEnabled = false),
                placeholder = { Text(stringResource(R.string.fleet_search)) }, modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp).semantics { contentDescription = searchLabel },
                trailingIcon = if (query.isNotEmpty()) { { IconButton(onClick = { query = "" }) { Icon(Icons.Outlined.Close, stringResource(R.string.fleet_clear)) } } } else null)
            Row(Modifier.horizontalScroll(rememberScrollState()).padding(horizontal = 16.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                listOf(Triple(FleetFilter.ALL, stringResource(R.string.fleet_all), counts.total), Triple(FleetFilter.NEEDS_YOU, stringResource(R.string.fleet_needs), counts.needsYou),
                    Triple(FleetFilter.ONLINE, stringResource(R.string.fleet_online), counts.online), Triple(FleetFilter.OFFLINE, stringResource(R.string.fleet_offline), counts.offline)).forEach { (value, label, count) ->
                    FilterChip(selected = filter == value, onClick = { filter = value }, label = { Text("$label $count") })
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
                        is FleetListItem.AllMachines -> ListItem(headlineContent = { Text(stringResource(R.string.fleet_all_machines)) }, supportingContent = { Text(stringResource(R.string.fleet_online_count, item.counts.online, item.counts.total)) },
                            leadingContent = { Box(Modifier.size(10.dp).clip(CircleShape).background(colors.statusOnline)) },
                            colors = ListItemDefaults.colors(containerColor = if (selectedId == null) colors.secondarySurface else colors.screen),
                            modifier = Modifier.clickable(role = Role.Button) { onSelect(null); close() }.semantics { selected = selectedId == null })
                        is FleetListItem.Machine -> {
                            val machine = item.machine
                            val status = when (machine.status) { FleetStatus.ONLINE -> stringResource(R.string.fleet_online); FleetStatus.CONNECTING -> stringResource(R.string.fleet_connecting); FleetStatus.SLEEPING -> stringResource(R.string.fleet_sleeping); FleetStatus.OFFLINE -> stringResource(R.string.fleet_offline); FleetStatus.SWITCHED_OFF -> stringResource(R.string.fleet_switched_off); FleetStatus.ERROR -> stringResource(R.string.fleet_error) }
                            val meta = when { machine.waitingCount > 0 -> stringResource(R.string.fleet_needs_count, machine.waitingCount); machine.runningCount > 0 -> stringResource(R.string.fleet_working_count, status, machine.runningCount); else -> status }
                            val dot = when { machine.waitingCount > 0 || machine.status == FleetStatus.CONNECTING -> colors.attention; machine.status == FleetStatus.ONLINE -> colors.statusOnline; machine.status == FleetStatus.ERROR -> colors.danger; else -> colors.foregroundMuted }
                            Row(verticalAlignment = Alignment.CenterVertically) {
                                ListItem(modifier = Modifier.weight(1f).clickable(role = Role.Button) { onSelect(machine.id); close() }.semantics(mergeDescendants = true) { contentDescription = "${machine.label}, $meta"; selected = selectedId == machine.id },
                                    colors = ListItemDefaults.colors(containerColor = if (selectedId == machine.id) colors.secondarySurface else colors.screen),
                                    leadingContent = { Box(Modifier.size(10.dp).clip(CircleShape).background(dot)) },
                                    headlineContent = { Text(if (machines.size >= 2 && machine.id == hubId) "${machine.label}  ${stringResource(R.string.fleet_hub)}" else machine.label) }, supportingContent = { Text(meta) })
                                if (onTogglePin != null) IconButton(onClick = { onTogglePin(machine.id) }, modifier = Modifier.semantics { selected = item.pinned }) {
                                    Icon(Icons.Outlined.PushPin, if (item.pinned) stringResource(R.string.fleet_unpin, machine.label) else stringResource(R.string.fleet_pin, machine.label), tint = if (item.pinned) colors.foreground else colors.foregroundMuted)
                                }
                            }
                        }
                    }
                }
            }
            HorizontalDivider()
            // Hidden while pairing has no registered screen (lane rule; hook by lane A1).
            if (onPair != null) Button(onClick = { close(); onPair() }, modifier = Modifier.fillMaxWidth().padding(8.dp)) { Text(stringResource(R.string.fleet_pair)) }
        }
    }
}
