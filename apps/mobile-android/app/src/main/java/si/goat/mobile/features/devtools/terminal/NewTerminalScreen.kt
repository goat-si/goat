package si.goat.mobile.features.devtools.terminal

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowLeft
import androidx.compose.material.icons.outlined.Computer
import androidx.compose.material.icons.outlined.Dns
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.flowOf
import kotlinx.coroutines.launch
import si.goat.mobile.R
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.designsystem.components.GoatChip
import si.goat.mobile.designsystem.components.GoatHeaderCircleButton
import si.goat.mobile.designsystem.components.GoatPrimaryButton
import si.goat.mobile.designsystem.components.GoatSearchField
import si.goat.mobile.designsystem.components.GoatTextField
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.designsystem.theme.GoatType
import si.goat.mobile.designsystem.theme.icon
import si.goat.mobile.features.devtools.CoreValueResult

/**
 * New terminal (RN NewTerminalSheet.tsx): pick a machine, then a folder on it. The terminal screen shows this when it
 * is opened without a thread, for example from the Terminals list.
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun NewTerminalScreen(
    coreClient: GoatCoreClient,
    /** The machine this was opened for; blank picks the one used last. */
    environmentId: String?,
    onNavigateBack: () -> Unit,
    onOpened: (LaunchedTerminal) -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val memory = remember(context) { NewTerminalMemory(context) }
    var choice by rememberSaveable(stateSaver = NewTerminalChoice.Saver) { mutableStateOf(NewTerminalChoice()) }
    val openFailed = stringResource(R.string.b22_terminal_open_failed)
    var opening by remember { mutableStateOf(false) }
    var failure by remember { mutableStateOf<String?>(null) }

    val workspace by coreClient.workspace.collectAsStateWithLifecycle()
    val hostIds = workspace.hosts.map { it.id }
    val access by remember(coreClient, hostIds) {
        if (hostIds.isEmpty()) flowOf(emptyMap())
        else combine(hostIds.map(coreClient::terminalAccess)) { each -> hostIds.zip(each).toMap() }
    }.collectAsStateWithLifecycle(emptyMap())
    val machines = remember(coreClient, workspace.hosts, access) { coreClient.launcherMachines(access).distinctBy { it.id } }
    val threads = remember(coreClient, workspace.threads) { coreClient.launcherThreads() }
    val plan = remember(machines, threads, choice, environmentId) {
        NewTerminalLogic.plan(machines, threads, choice, listOfNotNull(environmentId, memory.lastMachineId), memory::lastFolder)
    }

    val open: () -> Unit = {
        if (!opening && plan.block == null) {
            opening = true
            failure = null
            scope.launch {
                val result = launchNewTerminal(coreClient, plan)
                opening = false
                when (result) {
                    is CoreValueResult.Failure -> failure = result.message.ifBlank { openFailed }
                    is CoreValueResult.Success -> {
                        plan.machine?.let { memory.remember(it.id, plan.folder) }
                        onOpened(result.value)
                    }
                }
            }
        }
    }

    Column(
        modifier = modifier.fillMaxSize().background(colors.screen)
            .windowInsetsPadding(WindowInsets.statusBars).navigationBarsPadding().imePadding(),
    ) {
        Row(
            modifier = Modifier.fillMaxWidth().heightIn(min = GoatLayout.HeaderHeight).padding(horizontal = 11.dp, vertical = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            GoatHeaderCircleButton(
                icon = Icons.AutoMirrored.Rounded.KeyboardArrowLeft,
                contentDescription = stringResource(R.string.library_rn_d894f6cb29f7a3ea),
                onClick = onNavigateBack,
            )
            Text(
                stringResource(R.string.b22_terminal_new),
                style = GoatType.HeaderTitle,
                color = colors.foreground,
                modifier = Modifier.semantics { heading() },
            )
        }
        LazyColumn(
            modifier = Modifier.weight(1f).fillMaxWidth(),
            contentPadding = PaddingValues(horizontal = 16.dp, vertical = 8.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            if (plan.searchVisible) {
                item(key = "search") {
                    GoatSearchField(choice.query, stringResource(R.string.b22_terminal_search_machines), { choice = choice.copy(query = it) })
                }
            }
            val pick: (LauncherMachine) -> Unit = {
                choice = choice.copy(machineId = it.id)
                failure = null
            }
            if (plan.recentMachines.isNotEmpty()) {
                item(key = "recent") { SectionLabel(stringResource(R.string.b22_terminal_recent)) }
                items(plan.recentMachines, key = { "recent:${it.id}" }) { MachineRow(it, it.id == plan.machine?.id, threads, pick) }
            }
            if (machines.isNotEmpty()) {
                item(key = "machines") {
                    SectionLabel(
                        stringResource(if (plan.recentMachines.isEmpty()) R.string.b22_terminal_machine else R.string.b22_terminal_all_machines),
                    )
                }
                items(plan.otherMachines, key = { "machine:${it.id}" }) { MachineRow(it, it.id == plan.machine?.id, threads, pick) }
                if (plan.recentMachines.isEmpty() && plan.otherMachines.isEmpty()) {
                    item(key = "no-match") {
                        Text(
                            stringResource(R.string.b22_terminal_no_match, choice.query.trim()),
                            style = GoatType.Caption,
                            color = colors.foregroundMuted,
                        )
                    }
                }
            }
            val machine = plan.machine
            if (machine != null && (plan.block == null || plan.block == NewTerminalBlock.BAD_FOLDER)) {
                item(key = "folders") {
                    fun choose(picked: String?, typed: String) {
                        choice = choice.copy(folderMachineId = machine.id, pickedFolder = picked, typedFolder = typed)
                        failure = null
                    }
                    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                        SectionLabel(stringResource(R.string.b22_terminal_folder_on, machine.label))
                        FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                            for (chip in plan.folders) {
                                GoatChip(
                                    label = chip.label,
                                    selected = plan.typedFolder.isBlank() && chip.path == plan.folder,
                                    modifier = Modifier.semantics { contentDescription = chip.path },
                                    onClick = { choose(chip.path, "") },
                                )
                            }
                        }
                        GoatTextField(
                            value = plan.typedFolder,
                            onValueChange = { choose(choice.pickedFolder, it) },
                            placeholder = stringResource(R.string.b22_terminal_folder_hint),
                            monospace = true,
                            keyboardOptions = KeyboardOptions(capitalization = KeyboardCapitalization.None, autoCorrectEnabled = false),
                            contentDescription = stringResource(R.string.b22_terminal_folder_path),
                        )
                    }
                }
            }
        }
        HorizontalDivider(thickness = GoatLayout.HairlineWidth, color = colors.border)
        Column(modifier = Modifier.padding(horizontal = 16.dp, vertical = 12.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            val problem = plan.block?.let { blockText(it, plan.machine?.label.orEmpty()) } ?: failure
            Text(
                text = problem ?: stringResource(R.string.b22_terminal_summary, plan.machine?.label.orEmpty(), plan.folder),
                style = GoatType.Caption,
                color = if (failure != null && plan.block == null) colors.danger else colors.foregroundMuted,
                maxLines = if (problem == null) 1 else 3,
                overflow = TextOverflow.Ellipsis,
            )
            GoatPrimaryButton(
                text = stringResource(if (opening) R.string.b22_terminal_opening else R.string.b22_terminal_open),
                onClick = open,
                enabled = plan.block == null && !opening,
                fullWidth = true,
            )
        }
    }
}

@Composable
private fun SectionLabel(text: String) {
    Text(text, style = GoatType.Caption, color = GoatTheme.colors.foregroundMuted, modifier = Modifier.padding(top = 8.dp).semantics { heading() })
}

@Composable
private fun MachineRow(machine: LauncherMachine, isSelected: Boolean, threads: List<LauncherThread>, onPick: (LauncherMachine) -> Unit) {
    val colors = GoatTheme.colors
    val needsThread = !machine.direct && threads.none { it.ref.environmentId == machine.id }
    val status = stringResource(
        when {
            !machine.online -> R.string.b22_terminal_offline
            !machine.canOperate -> R.string.b22_terminal_no_access
            needsThread -> R.string.b22_terminal_start_thread_first
            else -> R.string.b22_terminal_online
        },
    )
    val usable = machine.online && machine.canOperate && !needsThread
    val description = stringResource(R.string.b22_terminal_machine_a11y, machine.label, status)
    Surface(
        onClick = { onPick(machine) },
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, if (isSelected) colors.foreground else colors.border),
        modifier = Modifier.fillMaxWidth().alpha(if (usable) 1f else 0.6f).semantics {
            role = Role.RadioButton
            selected = isSelected
            contentDescription = description
        },
    ) {
        Row(
            modifier = Modifier.heightIn(min = 56.dp).padding(horizontal = 14.dp, vertical = 10.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Icon(if (machine.direct) Icons.Outlined.Computer else Icons.Outlined.Dns, null, Modifier.size(20.dp), tint = colors.icon)
            Column(Modifier.weight(1f)) {
                Text(machine.label, style = GoatType.Body, color = colors.foreground, maxLines = 1, overflow = TextOverflow.Ellipsis)
                Text(status, style = GoatType.Caption, color = colors.foregroundMuted, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
            if (isSelected) Icon(Icons.Rounded.Check, null, Modifier.size(18.dp), tint = colors.foreground)
        }
    }
}

@Composable
private fun blockText(block: NewTerminalBlock, machine: String): String = when (block) {
    NewTerminalBlock.NO_MACHINES -> stringResource(R.string.b22_terminal_block_no_machines)
    NewTerminalBlock.NONE_ONLINE -> stringResource(R.string.b22_terminal_block_none_online)
    NewTerminalBlock.OFFLINE -> stringResource(R.string.b22_terminal_block_offline, machine)
    NewTerminalBlock.NO_ACCESS -> stringResource(R.string.b22_terminal_block_no_access, machine)
    NewTerminalBlock.NEEDS_THREAD -> stringResource(R.string.b22_terminal_block_needs_thread, machine)
    NewTerminalBlock.BAD_FOLDER -> stringResource(R.string.b22_terminal_block_bad_folder)
}
