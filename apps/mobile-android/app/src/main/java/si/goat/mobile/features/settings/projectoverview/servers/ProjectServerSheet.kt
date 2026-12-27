package si.goat.mobile.features.settings.projectoverview.servers

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.ContentCopy
import androidx.compose.material.icons.rounded.Refresh
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Text
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import si.goat.mobile.designsystem.components.GoatModalSheet
import si.goat.mobile.designsystem.components.GoatSecondaryButton
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatRadius
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatType
import si.goat.mobile.features.richcontent.RichContentSharing
import si.goat.mobile.features.settings.bot.AutomationInsetSection
import si.goat.mobile.features.settings.bot.AutomationToggleRow
import si.goat.mobile.features.settings.bot.AutomationValueRow
import si.goat.mobile.features.settings.projectoverview.RowIcon
import si.goat.mobile.features.settings.projectoverview.SectionDivider

/** One server: where it runs, its steps and the end of its output. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun ProjectServerSheet(
    server: ProjectServerItem,
    state: ProjectServersUiState,
    strings: ProjectServersStrings,
    computer: String,
    viewModel: ProjectServersViewModel,
) {
    GoatModalSheet(
        onDismissRequest = viewModel::close,
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
        title = server.name,
        onClose = viewModel::close,
    ) { ProjectServerDetails(server, state, strings, computer, viewModel) }
}

@Composable
internal fun ProjectServerDetails(
    server: ProjectServerItem,
    state: ProjectServersUiState,
    strings: ProjectServersStrings,
    computer: String,
    viewModel: ProjectServersViewModel,
) {
    Column(
        Modifier.fillMaxWidth().verticalScroll(rememberScrollState())
            .padding(horizontal = GoatLayout.ScreenHorizontalPadding).padding(bottom = 24.dp),
        verticalArrangement = Arrangement.spacedBy(20.dp),
    ) {
        ServerSummary(server, strings)
        state.problem?.let { ProjectServersProblemText(it, strings) }
        if (server.url != null && server.address != null) ServerAddress(server.url, server.address, strings, computer)
        ServerSteps(server, state, strings, viewModel)
        ServerOutput(state, strings, viewModel::readOutput)
        server.action("remove")?.let { remove ->
            GoatSecondaryButton(
                text = strings.remove, onClick = { viewModel.choose(remove, server) },
                enabled = remove.available && !state.isBusy, destructive = true, fullWidth = true,
            )
        }
    }
}

@Composable
private fun ServerSummary(server: ProjectServerItem, strings: ProjectServersStrings) {
    val colors = GoatTheme.colors
    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
        ProjectServerStatus(server, strings)
        strings.reason(server.reason, server.exitCode)?.let { Text(it, style = GoatType.Body, color = colors.foreground) }
        SelectionContainer {
            Column {
                Text(server.command, style = GoatType.Mono, color = colors.foreground)
                Text(server.cwd, style = GoatType.Mono, color = colors.foregroundMuted)
            }
        }
        server.memoryMib?.let { Text(strings.memory(it), style = GoatType.Caption, color = colors.foregroundMuted) }
    }
}

/** The address belongs to the computer, so there is no way to open it here. */
@Composable
private fun ServerAddress(url: String, address: String, strings: ProjectServersStrings, computer: String) {
    val colors = GoatTheme.colors
    val context = LocalContext.current
    var isCopied by remember(url) { mutableStateOf(false) }
    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(address, style = GoatType.Mono, color = colors.foreground)
            Text(strings.onlyThere(computer), style = GoatType.Caption, color = colors.foregroundMuted)
        }
        GoatSecondaryButton(
            text = if (isCopied) strings.copied else strings.copyUrl,
            onClick = { isCopied = RichContentSharing.copyText(context, url) },
        )
    }
}

@Composable
private fun ServerSteps(
    server: ProjectServerItem,
    state: ProjectServersUiState,
    strings: ProjectServersStrings,
    viewModel: ProjectServersViewModel,
) {
    val readOnly = state.page?.readOnly == true
    Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            for ((name, label) in listOf("restart" to strings.restart, "stop" to strings.stop)) {
                val step = server.action(name) ?: continue
                GoatSecondaryButton(
                    text = label, onClick = { viewModel.choose(step, server) }, modifier = Modifier.weight(1f),
                    enabled = step.available && !state.isBusy, fullWidth = true,
                )
            }
        }
        val footer = when {
            readOnly -> strings.readOnly
            !server.canKeep -> strings.keepNotAllowed
            else -> null
        }
        AutomationInsetSection(footer = footer) {
            AutomationToggleRow(
                label = strings.keepRunning, subtitle = strings.keepDetail, checked = server.keepRunning,
                enabled = server.canKeep && !state.isBusy, onCheckedChange = { viewModel.setKeepRunning(server, it) },
            )
            server.action("open")?.let { step ->
                SectionDivider()
                AutomationValueRow(
                    label = strings.resetIdle, value = null, enabled = step.available && !state.isBusy,
                    subtitle = if (state.isIdleReset) strings.idleWasReset else strings.resetIdleDetail,
                    onClick = { viewModel.choose(step, server) },
                )
            }
        }
    }
}

@Composable
private fun ServerOutput(state: ProjectServersUiState, strings: ProjectServersStrings, onRefresh: () -> Unit) {
    val colors = GoatTheme.colors
    val context = LocalContext.current
    val text = state.output?.text.orEmpty()
    val scroll = rememberScrollState()
    // The newest line is what a person looks for.
    LaunchedEffect(text, scroll.maxValue) { scroll.scrollTo(scroll.maxValue) }
    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Text(strings.output, Modifier.weight(1f).semantics { heading() }, style = GoatType.SectionTitle, color = colors.foreground)
            RowIcon(Icons.Rounded.ContentCopy, strings.copyOutput, enabled = text.isNotEmpty()) { RichContentSharing.copyText(context, text) }
            RowIcon(Icons.Rounded.Refresh, strings.refreshOutput, enabled = !state.isReadingOutput, onClick = onRefresh)
        }
        state.outputProblem?.let { ProjectServersProblemText(it, strings) }
        if (state.output?.isCut == true) Text(strings.outputCut, style = GoatType.Caption, color = colors.foregroundMuted)
        SelectionContainer(
            Modifier.fillMaxWidth().clip(RoundedCornerShape(GoatRadius.SegmentedTrack)).background(colors.groupedCard)
                .height(240.dp).verticalScroll(scroll).padding(12.dp).testTag("project-server-output"),
        ) {
            when {
                text.isNotEmpty() -> Text(text, style = GoatType.Mono, color = colors.foreground)
                state.output != null -> Text(strings.noOutput, style = GoatType.Caption, color = colors.foregroundMuted)
                state.isReadingOutput -> Text(strings.readingOutput, style = GoatType.Caption, color = colors.foregroundMuted)
            }
        }
    }
}
