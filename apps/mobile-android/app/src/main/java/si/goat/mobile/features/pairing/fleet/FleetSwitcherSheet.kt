package si.goat.mobile.features.pairing.fleet

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.PushPin
import androidx.compose.material.icons.rounded.Add
import androidx.compose.material.icons.rounded.Cancel
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.PushPin
import androidx.compose.material.icons.rounded.Search
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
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
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import si.goat.mobile.designsystem.components.GoatSheetGrabber
import si.goat.mobile.designsystem.theme.GoatColorTokens
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

private val SheetCornerShape = RoundedCornerShape(topStart = 28.dp, topEnd = 28.dp)
private val RowShape = RoundedCornerShape(16.dp)
private val SearchBarShape = RoundedCornerShape(16.dp)

private val TabularCountStyle = TextStyle(
    fontSize = 13.sp,
    lineHeight = 17.sp,
    fontFeatureSettings = GoatTokens.TabularFontFeature,
)

/**
 * 30-machine Fleet Switcher bottom sheet matching RN `FleetSwitcherSheet.tsx`:
 * header (`Machines online/total` + close button + hairline divider), search bar,
 * neutral health filter chips (`All` / `Needs you` / `Online` / `Offline`),
 * `All machines` summary card + `Pinned` / `Recent` / `All machines` sections when unfiltered
 * vs flat filtered rows when filtered, Hub badge, pin toggle, offline Hub standby banner,
 * empty states, and sticky `+ Pair machine` CTA.
 */
@Composable
fun FleetSwitcherSheet(
    open: Boolean,
    machines: List<FleetMachineSummary>,
    selectedEnvironmentId: String?,
    onClose: () -> Unit,
    onSelectMachine: (String?) -> Unit,
    onPairMachine: () -> Unit,
    modifier: Modifier = Modifier,
    hubEnvironmentId: String? = null,
    pinnedIds: List<String> = emptyList(),
    recentIds: List<String> = emptyList(),
    allowAllOption: Boolean = true,
    preserveOrder: Boolean = false,
    onSetHub: ((String) -> Unit)? = null,
    onTogglePin: ((String) -> Unit)? = null,
) {
    if (!open) return

    Dialog(
        onDismissRequest = onClose,
        properties = DialogProperties(
            usePlatformDefaultWidth = false,
            decorFitsSystemWindows = false,
        ),
    ) {
        Box(
            modifier = Modifier
                .fillMaxSize()
                .background(Color.Black.copy(alpha = 0.28f))
                .imePadding(),
            contentAlignment = Alignment.BottomCenter,
        ) {
            Box(
                modifier = Modifier
                    .fillMaxSize()
                    .semantics { contentDescription = "Close" }
                    .clickable(
                        interactionSource = remember { MutableInteractionSource() },
                        indication = null,
                        onClick = onClose,
                    ),
            )
            FleetSwitcherSheetContent(
                machines = machines,
                selectedEnvironmentId = selectedEnvironmentId,
                onClose = onClose,
                onSelectMachine = onSelectMachine,
                onPairMachine = onPairMachine,
                hubEnvironmentId = hubEnvironmentId,
                pinnedIds = pinnedIds,
                recentIds = recentIds,
                allowAllOption = allowAllOption,
                preserveOrder = preserveOrder,
                onSetHub = onSetHub,
                onTogglePin = onTogglePin,
                modifier = modifier
                    .widthIn(max = 640.dp)
                    .fillMaxWidth()
                    .fillMaxHeight(0.88f),
            )
        }
    }
}

@Composable
fun FleetSwitcherSheetContent(
    machines: List<FleetMachineSummary>,
    selectedEnvironmentId: String?,
    onClose: () -> Unit,
    onSelectMachine: (String?) -> Unit,
    onPairMachine: () -> Unit,
    modifier: Modifier = Modifier,
    hubEnvironmentId: String? = null,
    pinnedIds: List<String> = emptyList(),
    recentIds: List<String> = emptyList(),
    allowAllOption: Boolean = true,
    preserveOrder: Boolean = false,
    onSetHub: ((String) -> Unit)? = null,
    onTogglePin: ((String) -> Unit)? = null,
) {
    val colors = GoatTheme.colors
    var query by remember { mutableStateOf("") }
    var filter by remember { mutableStateOf(FleetHealthFilter.ALL) }
    var promoteDialogPair by remember { mutableStateOf<Pair<FleetMachineSummary, FleetMachineSummary>?>(null) }

    val counts = remember(machines) { FleetSwitcherModel.computeCounts(machines) }
    // Recompute directly from the current filter so a chip tap immediately changes the visible rows.
    val listItems = FleetSwitcherModel.buildListItems(
        machines = machines,
        query = query,
        filter = filter,
        pinnedIds = pinnedIds,
        recentIds = recentIds,
        includeAllOption = allowAllOption,
        preserveOrder = preserveOrder,
    )
    val standbyPair = remember(machines, hubEnvironmentId, onSetHub) {
        if (onSetHub != null) FleetSwitcherModel.resolveOfflineHubStandby(machines, hubEnvironmentId) else null
    }

    val handleClose = {
        query = ""
        filter = FleetHealthFilter.ALL
        onClose()
    }
    val handleSelect: (String?) -> Unit = { envId ->
        onSelectMachine(envId)
        handleClose()
    }
    val handlePair = {
        handleClose()
        onPairMachine()
    }

    promoteDialogPair?.let { (currentHub, standby) ->
        val sleepNote = if (FleetSwitcherModel.isSleepProneMachine(standby.label)) {
            "\n\nLaptops sleep when closed. Hub works best on an always-on machine like a Mac Studio, Mac mini, or Linux server."
        } else {
            ""
        }
        AlertDialog(
            onDismissRequest = { promoteDialogPair = null },
            containerColor = colors.card,
            titleContentColor = colors.foreground,
            textContentColor = colors.foregroundMuted,
            title = {
                Text(
                    text = "Set ${standby.label} as Hub?",
                    style = MaterialTheme.typography.titleMedium.copy(fontWeight = FontWeight.SemiBold),
                )
            },
            text = {
                Text(
                    text = "Make ${standby.label} your primary Hub? ${currentHub.label} stays saved on this phone and will reconnect automatically when it returns.$sleepNote",
                    style = MaterialTheme.typography.bodyMedium,
                )
            },
            confirmButton = {
                TextButton(
                    onClick = {
                        promoteDialogPair = null
                        onSetHub?.invoke(standby.environmentId)
                    },
                ) {
                    Text("Set as Hub", color = colors.foreground, fontWeight = FontWeight.SemiBold)
                }
            },
            dismissButton = {
                TextButton(onClick = { promoteDialogPair = null }) {
                    Text("Cancel", color = colors.foregroundMuted)
                }
            },
        )
    }

    Surface(
        modifier = modifier
            .testTag("fleet-switcher-sheet")
            .border(
                width = GoatTokens.BorderWidth,
                color = colors.border,
                shape = SheetCornerShape,
            ),
        shape = SheetCornerShape,
        color = colors.screen,
        contentColor = colors.foreground,
    ) {
        Column(
            modifier = Modifier
                .fillMaxSize()
                .windowInsetsPadding(WindowInsets.navigationBars),
        ) {
            GoatSheetGrabber()

            // Header: "Machines 1/1" + circular X close button
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 16.dp, vertical = 10.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Text(
                        text = "Machines",
                        style = MaterialTheme.typography.titleLarge.copy(
                            fontSize = 20.sp,
                            fontWeight = FontWeight.SemiBold,
                        ),
                        color = colors.foreground,
                        modifier = Modifier.semantics { heading() },
                    )
                    Text(
                        text = "${counts.online}/${counts.total}",
                        style = TabularCountStyle.copy(fontSize = 14.sp),
                        color = colors.foregroundMuted,
                    )
                }
                Box(
                    modifier = Modifier
                        .size(GoatTokens.MinTouchTarget)
                        .testTag("fleet-switcher-close")
                        .clip(CircleShape)
                        .semantics { contentDescription = "Close" }
                        .clickable(role = Role.Button, onClick = handleClose),
                    contentAlignment = Alignment.Center,
                ) {
                    Box(
                        modifier = Modifier
                            .size(40.dp)
                            .clip(CircleShape)
                            .background(colors.card)
                            .border(GoatTokens.BorderWidth, colors.border, CircleShape),
                        contentAlignment = Alignment.Center,
                    ) {
                        Icon(
                            imageVector = Icons.Rounded.Close,
                            contentDescription = null,
                            tint = colors.foreground,
                            modifier = Modifier.size(18.dp),
                        )
                    }
                }
            }

            HorizontalDivider(thickness = 0.5.dp, color = colors.divider)

            // Offline Hub standby banner
            if (standbyPair != null) {
                val (currentHub, standby) = standbyPair
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(horizontal = 16.dp)
                        .padding(top = 12.dp)
                        .testTag("fleet-switcher-offline-hub-banner")
                        .clip(RowShape)
                        .background(colors.card)
                        .border(GoatTokens.BorderWidth, colors.border, RowShape)
                        .padding(12.dp),
                    verticalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Text(
                        text = "Hub (${currentHub.label}) is offline",
                        style = MaterialTheme.typography.bodySmall.copy(fontWeight = FontWeight.SemiBold),
                        color = colors.foreground,
                    )
                    Text(
                        text = "Switch to ${standby.label} now or promote it as your primary Hub.",
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                    )
                    Box(
                        modifier = Modifier
                            .heightIn(min = GoatTokens.MinTouchTarget)
                            .testTag("fleet-switcher-promote-hub")
                            .clip(CircleShape)
                            .background(colors.primary)
                            .clickable(role = Role.Button) { promoteDialogPair = standbyPair }
                            .padding(horizontal = 16.dp, vertical = 10.dp),
                        contentAlignment = Alignment.Center,
                    ) {
                        Text(
                            text = "Set ${standby.label} as Hub",
                            style = MaterialTheme.typography.labelMedium.copy(fontWeight = FontWeight.SemiBold),
                            color = colors.onPrimary,
                        )
                    }
                }
            }

            // Search bar
            Box(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 16.dp)
                    .padding(top = 12.dp, bottom = 10.dp),
            ) {
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(min = 46.dp)
                        .clip(SearchBarShape)
                        .background(if (colors.isDark) colors.card else colors.groupedCard.copy(alpha = 0.65f))
                        .border(GoatTokens.BorderWidth, colors.border, SearchBarShape)
                        .padding(horizontal = 12.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Icon(
                        imageVector = Icons.Rounded.Search,
                        contentDescription = null,
                        tint = colors.foregroundTertiary,
                        modifier = Modifier.size(18.dp),
                    )
                    BasicTextField(
                        value = query,
                        onValueChange = { query = it },
                        singleLine = true,
                        textStyle = MaterialTheme.typography.bodyMedium.copy(
                            fontSize = 15.sp,
                            color = colors.foreground,
                        ),
                        cursorBrush = SolidColor(colors.focus),
                        modifier = Modifier
                            .weight(1f)
                            .heightIn(min = 44.dp)
                            .testTag("fleet-search-input")
                            .semantics { contentDescription = "Search machines" },
                        decorationBox = { inner ->
                            Box(contentAlignment = Alignment.CenterStart) {
                                if (query.isEmpty()) {
                                    Text(
                                        text = "Search machines",
                                        style = MaterialTheme.typography.bodyMedium.copy(fontSize = 15.sp),
                                        color = colors.foregroundTertiary,
                                    )
                                }
                                inner()
                            }
                        },
                    )
                    if (query.isNotEmpty()) {
                        Box(
                            modifier = Modifier
                                .size(GoatTokens.MinTouchTarget)
                                .semantics { contentDescription = "Clear search" }
                                .clickable(role = Role.Button) { query = "" },
                            contentAlignment = Alignment.Center,
                        ) {
                            Icon(
                                imageVector = Icons.Rounded.Cancel,
                                contentDescription = null,
                                tint = colors.foregroundTertiary,
                                modifier = Modifier.size(18.dp),
                            )
                        }
                    }
                }
            }

            // Filter chips: All / Needs you / Online / Offline
            val filterChips = listOf(
                Triple(FleetHealthFilter.ALL, "All", counts.total),
                Triple(FleetHealthFilter.NEEDS_YOU, "Needs you", counts.needsYou),
                Triple(FleetHealthFilter.ONLINE, "Online", counts.online),
                Triple(FleetHealthFilter.OFFLINE, "Offline", counts.offline),
            )
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .horizontalScroll(rememberScrollState())
                    .padding(horizontal = 16.dp)
                    .padding(bottom = 10.dp),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                filterChips.forEach { (chipFilter, label, count) ->
                    val active = filter == chipFilter
                    Surface(
                        shape = CircleShape,
                        color = if (active) colors.primary else colors.card,
                        border = if (active) null else BorderStroke(GoatTokens.BorderWidth, colors.border),
                        modifier = Modifier
                            .heightIn(min = GoatTokens.MinTouchTarget)
                            .testTag("fleet-filter-${chipFilter.name.lowercase()}")
                            .clip(CircleShape)
                            .clickable(role = Role.Button) { filter = chipFilter }
                            .semantics {
                                contentDescription = "$label $count"
                                selected = active
                            },
                    ) {
                        Row(
                            modifier = Modifier.padding(horizontal = 14.dp, vertical = 10.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(6.dp),
                        ) {
                            Text(
                                text = label,
                                style = MaterialTheme.typography.bodyMedium.copy(
                                    fontSize = 14.sp,
                                    fontWeight = FontWeight.Medium,
                                ),
                                color = if (active) colors.onPrimary else colors.foreground,
                                maxLines = 1,
                            )
                            Text(
                                text = count.toString(),
                                style = TabularCountStyle.copy(fontSize = 13.sp),
                                color = if (active) {
                                    colors.onPrimary.copy(alpha = 0.85f)
                                } else {
                                    colors.foregroundMuted
                                },
                                maxLines = 1,
                            )
                        }
                    }
                }
            }

            // Machine list or empty state
            if (listItems.isEmpty()) {
                Column(
                    modifier = Modifier
                        .weight(1f)
                        .fillMaxWidth()
                        .padding(horizontal = 32.dp),
                    verticalArrangement = Arrangement.Center,
                    horizontalAlignment = Alignment.CenterHorizontally,
                ) {
                    Text(
                        text = if (machines.isEmpty()) "No machines paired yet" else "No matching machines",
                        style = MaterialTheme.typography.titleMedium.copy(fontWeight = FontWeight.SemiBold),
                        color = colors.foreground,
                        textAlign = TextAlign.Center,
                    )
                    Spacer(Modifier.height(6.dp))
                    Text(
                        text = if (machines.isEmpty()) {
                            "Pair your desktop with a QR code to control bots and threads from here."
                        } else {
                            "Try a different search term or health filter."
                        },
                        style = MaterialTheme.typography.bodyMedium,
                        color = colors.foregroundMuted,
                        textAlign = TextAlign.Center,
                    )
                }
            } else {
                LazyColumn(
                    modifier = Modifier
                        .weight(1f)
                        .fillMaxWidth(),
                    contentPadding = PaddingValues(bottom = 16.dp),
                ) {
                    items(
                        items = listItems,
                        key = { it.id },
                    ) { item ->
                        when (item) {
                            is FleetSwitcherListItem.Section -> {
                                Row(
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .testTag("fleet-section-${item.section.name.lowercase()}")
                                        .padding(start = 16.dp, end = 16.dp, top = 16.dp, bottom = 6.dp),
                                    horizontalArrangement = Arrangement.SpaceBetween,
                                    verticalAlignment = Alignment.CenterVertically,
                                ) {
                                    Text(
                                        text = item.section.title,
                                        style = MaterialTheme.typography.bodySmall.copy(
                                            fontSize = 13.sp,
                                            fontWeight = FontWeight.Medium,
                                        ),
                                        color = colors.foregroundMuted,
                                        modifier = Modifier.semantics { heading() },
                                    )
                                    Text(
                                        text = item.count.toString(),
                                        style = TabularCountStyle,
                                        color = colors.foregroundMuted,
                                    )
                                }
                            }

                            is FleetSwitcherListItem.AllMachines -> {
                                val isSelected = selectedEnvironmentId == null
                                Row(
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .padding(horizontal = 12.dp, vertical = 4.dp)
                                        .heightIn(min = 56.dp)
                                        .testTag("fleet-option-all")
                                        .clip(RowShape)
                                        .background(if (isSelected) colors.card else Color.Transparent)
                                        .clickable(role = Role.Button) { handleSelect(null) }
                                        .semantics {
                                            contentDescription = "All machines"
                                            selected = isSelected
                                        }
                                        .padding(horizontal = 14.dp, vertical = 10.dp),
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.spacedBy(12.dp),
                                ) {
                                    Box(
                                        modifier = Modifier
                                            .size(10.dp)
                                            .clip(CircleShape)
                                            .background(colors.statusOnline),
                                    )
                                    Column(modifier = Modifier.weight(1f)) {
                                        Text(
                                            text = "All machines",
                                            style = MaterialTheme.typography.bodyLarge.copy(
                                                fontSize = 15.sp,
                                                fontWeight = FontWeight.Medium,
                                            ),
                                            color = colors.foreground,
                                        )
                                        Text(
                                            text = "${item.online} of ${item.total} online",
                                            style = TabularCountStyle,
                                            color = colors.foregroundMuted,
                                        )
                                    }
                                }
                            }

                            is FleetSwitcherListItem.Machine -> {
                                FleetMachineRow(
                                    item = item,
                                    isSelected = selectedEnvironmentId == item.machine.environmentId,
                                    isHub = machines.size >= 2 &&
                                        hubEnvironmentId != null &&
                                        hubEnvironmentId == item.machine.environmentId,
                                    onSelect = { handleSelect(item.machine.environmentId) },
                                    onTogglePin = onTogglePin?.let { toggle -> { toggle(item.machine.environmentId) } },
                                )
                            }
                        }
                    }
                }
            }

            // Sticky footer: "+ Pair machine"
            HorizontalDivider(thickness = 0.5.dp, color = colors.divider)
            Box(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 16.dp, vertical = 12.dp),
            ) {
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(min = 50.dp)
                        .testTag("fleet-pair-machine-cta")
                        .clip(CircleShape)
                        .background(colors.primary)
                        .clickable(role = Role.Button, onClick = handlePair)
                        .semantics { contentDescription = "Pair machine" }
                        .padding(horizontal = 16.dp, vertical = 12.dp),
                    horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.CenterHorizontally),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Icon(
                        imageVector = Icons.Rounded.Add,
                        contentDescription = null,
                        tint = colors.onPrimary,
                        modifier = Modifier.size(18.dp),
                    )
                    Text(
                        text = "Pair machine",
                        style = MaterialTheme.typography.bodyMedium.copy(
                            fontSize = 15.sp,
                            fontWeight = FontWeight.SemiBold,
                        ),
                        color = colors.onPrimary,
                    )
                }
            }
        }
    }
}

@Composable
private fun FleetMachineRow(
    item: FleetSwitcherListItem.Machine,
    isSelected: Boolean,
    isHub: Boolean,
    onSelect: () -> Unit,
    onTogglePin: (() -> Unit)?,
) {
    val colors = GoatTheme.colors
    val machine = item.machine
    val dotColor = fleetStatusDotColor(machine, colors)
    val metaLabel = FleetSwitcherModel.formatMetaLabel(machine)
    val metaColor = when {
        machine.waitingCount > 0 -> colors.attention
        machine.status == FleetMachineStatus.ERROR -> colors.danger
        else -> colors.foregroundMuted
    }

    Row(
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = 12.dp, vertical = 2.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        Row(
            modifier = Modifier
                .weight(1f)
                .heightIn(min = 56.dp)
                .testTag("fleet-machine-${machine.environmentId}")
                .clip(RowShape)
                .background(if (isSelected) colors.card else Color.Transparent)
                .clickable(role = Role.Button, onClick = onSelect)
                .semantics {
                    contentDescription = "${machine.label}, $metaLabel"
                    selected = isSelected
                }
                .padding(horizontal = 14.dp, vertical = 10.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Box(
                modifier = Modifier
                    .size(10.dp)
                    .clip(CircleShape)
                    .background(dotColor),
            )
            Column(modifier = Modifier.weight(1f)) {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    Text(
                        text = machine.label,
                        style = MaterialTheme.typography.bodyLarge.copy(
                            fontSize = 15.sp,
                            fontWeight = FontWeight.Medium,
                        ),
                        color = colors.foreground,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.weight(1f, fill = false),
                    )
                    if (isHub) {
                        Box(
                            modifier = Modifier
                                .testTag("fleet-hub-badge-${machine.environmentId}")
                                .clip(CircleShape)
                                .background(colors.foreground)
                                .padding(horizontal = 7.dp, vertical = 2.dp),
                        ) {
                            Text(
                                text = "Hub",
                                style = MaterialTheme.typography.labelSmall.copy(
                                    fontSize = 12.sp,
                                    fontWeight = FontWeight.SemiBold,
                                ),
                                color = colors.screen,
                            )
                        }
                    }
                }
                Text(
                    text = metaLabel,
                    style = TabularCountStyle,
                    color = metaColor,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }
        if (onTogglePin != null) {
            val pinLabel = if (item.pinned) "Unpin ${machine.label}" else "Pin ${machine.label}"
            Box(
                modifier = Modifier
                    .size(GoatTokens.MinTouchTarget)
                    .testTag("fleet-pin-${machine.environmentId}")
                    .clip(CircleShape)
                    .clickable(role = Role.Button, onClick = onTogglePin)
                    .semantics {
                        contentDescription = pinLabel
                        selected = item.pinned
                    },
                contentAlignment = Alignment.Center,
            ) {
                Icon(
                    imageVector = if (item.pinned) Icons.Rounded.PushPin else Icons.Outlined.PushPin,
                    contentDescription = null,
                    tint = if (item.pinned) colors.foreground else colors.foregroundTertiary,
                    modifier = Modifier.size(18.dp),
                )
            }
        }
    }
}

private fun fleetStatusDotColor(machine: FleetMachineSummary, colors: GoatColorTokens): Color {
    if (machine.waitingCount > 0) return colors.attention
    return when (machine.status) {
        FleetMachineStatus.ONLINE -> colors.statusOnline
        FleetMachineStatus.CONNECTING -> colors.attention
        FleetMachineStatus.ERROR -> colors.danger
        FleetMachineStatus.SLEEPING,
        FleetMachineStatus.OFFLINE,
        FleetMachineStatus.SWITCHED_OFF,
        -> colors.foregroundTertiary
    }
}
