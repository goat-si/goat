package si.goat.mobile.features.settings.machines.cloudagents

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.ErrorOutline
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import java.util.Locale
import si.goat.mobile.designsystem.components.GoatHairline
import si.goat.mobile.designsystem.components.GoatLoadingSkeleton
import si.goat.mobile.designsystem.components.GoatPrimaryButton
import si.goat.mobile.designsystem.components.GoatSecondaryButton
import si.goat.mobile.designsystem.components.GoatStateCard
import si.goat.mobile.designsystem.components.GoatTextField
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.richcontent.RichContentWebLinks

@Composable
internal fun rememberCloudStartStrings(): CloudStartStrings {
    val configuration = LocalConfiguration.current
    return remember(configuration) { CloudStartStrings(configuration.locales[0] ?: Locale.getDefault()) }
}

/** Starts a cloud session, or hands a session's branch to another agent. */
@Composable
internal fun CloudStartScreen(model: CloudStartModel, onNavigateBack: () -> Unit, modifier: Modifier = Modifier) {
    val state by model.uiState.collectAsStateWithLifecycle()
    val strings = rememberCloudStartStrings()
    val agents = rememberCloudAgentsStrings()
    LaunchedEffect(model) { model.load() }

    if (state.asksForAnother) CloudStartAnotherDialog(strings, agents, model)
    Column(modifier.fillMaxSize().background(GoatTheme.colors.screen).statusBarsPadding().navigationBarsPadding().imePadding()) {
        CloudAgentsHeader(if (state.isHandoff) strings.handOff else strings.newSession, agents, onBack = onNavigateBack)
        val form = state.form
        val loadProblem = state.loadProblem
        when {
            form != null -> {
                CloudStartContent(state, form, strings, model, Modifier.weight(1f))
                CloudStartBar(state, form, strings, onStart = { model.start() })
            }
            loadProblem != null -> CloudAgentsCenter {
                GoatStateCard(
                    icon = Icons.Rounded.ErrorOutline, headline = agents.loadFailed, detail = agents.problem(loadProblem),
                    primaryLabel = agents.retry, onPrimaryClick = model::load,
                )
            }
            else -> GoatLoadingSkeleton(label = agents.loading, rowCount = 4)
        }
    }
}

@Composable
private fun CloudStartContent(state: CloudStartUiState, form: CloudStartForm, strings: CloudStartStrings, model: CloudStartModel, modifier: Modifier) {
    Column(
        modifier.fillMaxWidth().verticalScroll(rememberScrollState()).padding(GoatLayout.ScreenHorizontalPadding),
        verticalArrangement = Arrangement.spacedBy(14.dp),
    ) {
        GoatTextField(
            value = state.message, onValueChange = model::type, placeholder = strings.taskHint(state.isHandoff),
            modifier = Modifier.fillMaxWidth().testTag("cloud-start-message"), enabled = !state.isStarting, singleLine = false, minLines = 3, maxLines = 10,
            contentDescription = strings.task,
        )
        CloudStartChoices(state, form, strings, model)
        strings.problem(form)?.let { CloudStartNote(it, CloudStartTone.Problem, "cloud-start-problem") }
        state.notice?.let { CloudStartNote(strings.notice(it), CloudStartTone.Problem, "cloud-start-notice") }
        CloudStartRepository(state, form, strings, model)
        CloudStartNote(strings.cost(form.account?.ref?.providerId), CloudStartTone.Quiet, "cloud-start-cost")
    }
}

@Composable
private fun CloudStartRepository(state: CloudStartUiState, form: CloudStartForm, strings: CloudStartStrings, model: CloudStartModel) {
    val provider = form.account?.provider.orEmpty()
    val links = LocalUriHandler.current
    val context = LocalContext.current
    val isEnabled = !state.isStarting
    val checkAgain = @Composable {
        GoatSecondaryButton(strings.checkAgain, onClick = { model.check(refresh = true) }, enabled = isEnabled, fullWidth = true)
    }
    when (val check = state.check) {
        CloudStartCheck.None -> if (state.place == null) CloudStartNote(strings.emptyFolder, CloudStartTone.Quiet, "cloud-start-access")
        CloudStartCheck.Checking -> CloudStartNote(strings.checking(provider), CloudStartTone.Quiet, "cloud-start-access")
        is CloudStartCheck.Failed -> {
            CloudStartNote(strings.checkFailed(check.problem), CloudStartTone.Attention, "cloud-start-access")
            checkAgain()
        }
        is CloudStartCheck.Done -> {
            val isReady = check.check.state == "ready"
            val deciding = check.check.deciding
            CloudStartNote(
                strings.access(deciding?.access, provider), if (isReady) CloudStartTone.Quiet else CloudStartTone.Attention, "cloud-start-access",
            )
            if (!isReady) {
                deciding?.actionUrl?.let { address ->
                    GoatSecondaryButton(
                        rememberCloudAgentsStrings().openPage, onClick = { RichContentWebLinks.openBrowserOrSay(context, links, address) }, fullWidth = true,
                    )
                }
                checkAgain()
                if (check.check.state == "unverified" && !state.isAgreed) {
                    GoatSecondaryButton(strings.startAnyway, onClick = model::agree, enabled = isEnabled, fullWidth = true)
                }
            }
        }
    }
}

@Composable
private fun CloudStartBar(state: CloudStartUiState, form: CloudStartForm, strings: CloudStartStrings, onStart: () -> Unit) {
    GoatHairline()
    Column(
        Modifier.fillMaxWidth().padding(horizontal = GoatLayout.ScreenHorizontalPadding, vertical = 10.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        // Nothing would run with a choice that is gone.
        if (form.problem == null) {
            Text(
                strings.summary(form), Modifier.testTag("cloud-start-summary"), textAlign = TextAlign.Center,
                style = MaterialTheme.typography.bodySmall, color = GoatTheme.colors.foregroundMuted,
            )
        }
        GoatPrimaryButton(
            text = if (state.isStarting) strings.starting else strings.start, onClick = onStart, modifier = Modifier.testTag("cloud-start"),
            enabled = state.canStart, fullWidth = true,
        )
    }
}

@Composable
private fun CloudStartAnotherDialog(strings: CloudStartStrings, agents: CloudAgentsStrings, model: CloudStartModel) {
    val colors = GoatTheme.colors
    AlertDialog(
        onDismissRequest = model::dismissQuestion,
        containerColor = colors.card,
        tonalElevation = 0.dp,
        titleContentColor = colors.foreground,
        textContentColor = colors.foregroundMuted,
        title = { Text(strings.anotherTitle) },
        text = { Text(strings.anotherBody) },
        confirmButton = { TextButton(onClick = { model.start(isAnother = true) }) { Text(strings.startAnother, color = colors.foreground) } },
        dismissButton = { TextButton(onClick = model::dismissQuestion) { Text(agents.cancel, color = colors.foreground) } },
    )
}

internal enum class CloudStartTone { Quiet, Attention, Problem }

@Composable
private fun CloudStartNote(text: String, tone: CloudStartTone, tag: String) {
    val colors = GoatTheme.colors
    Text(
        text, Modifier.padding(horizontal = 2.dp).testTag(tag),
        style = if (tone == CloudStartTone.Quiet) MaterialTheme.typography.bodySmall else MaterialTheme.typography.bodyMedium,
        color = when (tone) {
            CloudStartTone.Quiet -> colors.foregroundMuted
            CloudStartTone.Attention -> colors.foreground
            CloudStartTone.Problem -> colors.danger
        },
    )
}
