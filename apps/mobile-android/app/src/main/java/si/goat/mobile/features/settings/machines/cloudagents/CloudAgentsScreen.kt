package si.goat.mobile.features.settings.machines.cloudagents

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowRight
import androidx.compose.material.icons.outlined.Cloud
import androidx.compose.material.icons.rounded.Add
import androidx.compose.material.icons.rounded.ErrorOutline
import androidx.compose.material.icons.rounded.Refresh
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalUriHandler
import si.goat.mobile.designsystem.components.GoatSelectionContainer
import si.goat.mobile.features.richcontent.RichContentWebLinks
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import java.util.Locale
import si.goat.mobile.designsystem.components.GoatHairline
import si.goat.mobile.designsystem.components.GoatLoadingSkeleton
import si.goat.mobile.designsystem.components.GoatPrimaryButton
import si.goat.mobile.designsystem.components.GoatSecondaryButton
import si.goat.mobile.designsystem.components.GoatStateCard
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatRadius
import si.goat.mobile.designsystem.theme.GoatTheme

@Composable
internal fun rememberCloudAgentsStrings(): CloudAgentsStrings {
    val configuration = LocalConfiguration.current
    return remember(configuration) { CloudAgentsStrings(configuration.locales[0] ?: Locale.getDefault()) }
}

/** The cloud sessions of one machine, and one session with its steps. */
@Composable
internal fun CloudAgentsScreen(
    viewModel: CloudAgentsViewModel,
    onNavigateBack: () -> Unit,
    modifier: Modifier = Modifier,
    initialSessionId: String? = null,
) {
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    val strings = rememberCloudAgentsStrings()
    var openId by rememberSaveable { mutableStateOf(initialSessionId) }
    val open = state.sessions.firstOrNull { it.id == openId }
    var startsNew by rememberSaveable { mutableStateOf(false) }
    var handsOff by rememberSaveable { mutableStateOf(false) }
    // Each time the page opens, and when it comes back after a reconnect.
    LaunchedEffect(viewModel) { viewModel.load() }
    LaunchedEffect(state.startedId) {
        state.startedId?.let {
            openId = it
            startsNew = false
            handsOff = false
            viewModel.startedIsOpen()
        }
    }
    val isStartOpen = startsNew || (handsOff && open != null)
    val goBack = {
        when {
            isStartOpen -> {
                startsNew = false
                handsOff = false
            }
            open != null -> openId = null
            else -> onNavigateBack()
        }
    }
    BackHandler { goBack() }
    if (isStartOpen) {
        CloudStartScreen(viewModel.startPage(handoffFrom = if (startsNew) null else openId), onNavigateBack = goBack, modifier = modifier)
        return
    }

    state.prompt?.let { CloudAgentsPromptDialog(it, state.newLimit, strings, viewModel) }
    Column(modifier.fillMaxSize().background(GoatTheme.colors.screen).statusBarsPadding().navigationBarsPadding()) {
        CloudAgentsHeader(
            title = if (open == null) strings.title else "",
            strings = strings,
            canRefresh = if (open == null) !state.isLoading else state.busySessionId == null,
            onBack = goBack,
            onRefresh = { if (open != null) viewModel.refresh(open.id) else viewModel.load() },
        )
        Box(Modifier.weight(1f)) {
            CloudAgentsContent(open, state, strings, viewModel, onOpen = { openId = it }, onHandOff = { handsOff = true })
        }
        if (open == null && state.isLoaded) {
            GoatPrimaryButton(
                text = rememberCloudStartStrings().newSession, onClick = { startsNew = true }, icon = Icons.Rounded.Add, fullWidth = true,
                modifier = Modifier.padding(horizontal = GoatLayout.ScreenHorizontalPadding, vertical = 10.dp).testTag("cloud-new-session"),
            )
        }
    }
}

@Composable
private fun CloudAgentsContent(
    open: CloudAgentSession?,
    state: CloudAgentsUiState,
    strings: CloudAgentsStrings,
    viewModel: CloudAgentsViewModel,
    onOpen: (String) -> Unit,
    onHandOff: () -> Unit,
) {
    when {
        open != null -> CloudAgentSessionPage(open, state, strings, onChoose = { viewModel.choose(it, open) }, onHandOff = onHandOff)
        state.isLoaded && state.sessions.isEmpty() -> CloudAgentsCenter {
            GoatStateCard(icon = Icons.Outlined.Cloud, headline = strings.emptyTitle, detail = strings.emptyBody)
        }
        state.isLoaded -> CloudAgentsList(state, strings, onOpen = onOpen, onMore = viewModel::loadMore)
        state.problem != null && !state.isLoading -> CloudAgentsCenter {
            GoatStateCard(
                icon = Icons.Rounded.ErrorOutline, headline = strings.loadFailed, detail = strings.problem(state.problem!!),
                primaryLabel = strings.retry, onPrimaryClick = viewModel::load,
            )
        }
        else -> GoatLoadingSkeleton(label = strings.loading, rowCount = 4)
    }
}

@Composable
internal fun CloudAgentsCenter(content: @Composable () -> Unit) {
    Box(Modifier.fillMaxSize().padding(GoatLayout.ScreenHorizontalPadding), contentAlignment = Alignment.Center) { content() }
}

@Composable
internal fun CloudAgentsHeader(
    title: String,
    strings: CloudAgentsStrings,
    onBack: () -> Unit,
    canRefresh: Boolean = false,
    onRefresh: (() -> Unit)? = null,
) {
    val colors = GoatTheme.colors
    Row(
        Modifier.fillMaxWidth().heightIn(min = 56.dp).padding(horizontal = 8.dp, vertical = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        IconButton(onClick = onBack) {
            Icon(Icons.AutoMirrored.Rounded.ArrowBack, contentDescription = strings.back, tint = colors.foreground)
        }
        Text(
            title, Modifier.weight(1f).semantics { if (title.isNotEmpty()) heading() },
            style = MaterialTheme.typography.titleMedium.copy(fontWeight = FontWeight.SemiBold), color = colors.foreground,
        )
        if (onRefresh != null) {
            IconButton(onClick = onRefresh, enabled = canRefresh) {
                Icon(Icons.Rounded.Refresh, contentDescription = strings.refresh, tint = colors.foregroundMuted)
            }
        }
    }
    GoatHairline()
}

@Composable
private fun CloudAgentsList(state: CloudAgentsUiState, strings: CloudAgentsStrings, onOpen: (String) -> Unit, onMore: () -> Unit) {
    LazyColumn(
        Modifier.fillMaxSize(),
        contentPadding = PaddingValues(GoatLayout.ScreenHorizontalPadding),
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        strings.summary(state.needsYou, state.working)?.let { summary ->
            item(key = "summary") {
                Text(
                    summary, Modifier.padding(bottom = 4.dp).semantics { heading() },
                    style = MaterialTheme.typography.titleLarge.copy(fontWeight = FontWeight.SemiBold), color = GoatTheme.colors.foreground,
                )
            }
        }
        state.problem?.let { problem -> item(key = "problem") { CloudAgentsProblemText(strings.problem(problem)) } }
        items(state.sessions, key = { "session-${it.id}" }) { session -> CloudAgentRow(session, strings) { onOpen(session.id) } }
        if (state.nextCursor != null) {
            item(key = "more") { GoatSecondaryButton(text = strings.more, onClick = onMore, fullWidth = true) }
        }
    }
}

@Composable
private fun CloudAgentRow(session: CloudAgentSession, strings: CloudAgentsStrings, onOpen: () -> Unit) {
    val colors = GoatTheme.colors
    Row(
        Modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(GoatRadius.Card))
            .background(colors.card)
            .clickable(role = Role.Button, onClick = onOpen)
            .testTag("cloud-session-${session.id}")
            .padding(GoatLayout.CardPadding),
        horizontalArrangement = Arrangement.spacedBy(12.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            Text(
                session.title ?: strings.untitled, maxLines = 2, overflow = TextOverflow.Ellipsis,
                style = MaterialTheme.typography.bodyLarge.copy(fontWeight = FontWeight.Medium), color = colors.foreground,
            )
            CloudAgentBadge(session, strings)
            session.repository?.let {
                Text(it, maxLines = 1, overflow = TextOverflow.Ellipsis, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
            }
        }
        Icon(Icons.AutoMirrored.Rounded.KeyboardArrowRight, contentDescription = null, tint = colors.foregroundTertiary)
    }
}

/** Only a session that waits for the person has a color. A failure is ink, as for threads. */
@Composable
private fun CloudAgentBadge(session: CloudAgentSession, strings: CloudAgentsStrings) {
    val colors = GoatTheme.colors
    val needsYou = session.tone == "needs_you"
    val isLoud = needsYou || session.tone == "failed"
    Row(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically) {
        if (needsYou) Box(Modifier.size(GoatLayout.AttentionDotSize).background(colors.focus, CircleShape))
        Text(
            strings.badge(session.badge),
            style = MaterialTheme.typography.bodyMedium.copy(fontWeight = if (isLoud) FontWeight.Medium else FontWeight.Normal),
            color = if (isLoud) colors.foreground else colors.foregroundMuted,
        )
    }
}

@Composable
private fun CloudAgentsProblemText(text: String) {
    Text(text, Modifier.testTag("cloud-agents-problem"), style = MaterialTheme.typography.bodySmall, color = GoatTheme.colors.danger)
}

@Composable
private fun CloudAgentSessionPage(
    session: CloudAgentSession,
    state: CloudAgentsUiState,
    strings: CloudAgentsStrings,
    onChoose: (CloudAgentAction) -> Unit,
    onHandOff: () -> Unit,
) {
    val colors = GoatTheme.colors
    val links = LocalUriHandler.current
    val context = LocalContext.current
    Column(
        Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(GoatLayout.ScreenHorizontalPadding),
        verticalArrangement = Arrangement.spacedBy(18.dp),
    ) {
        Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Text(
                session.title ?: strings.untitled, Modifier.semantics { heading() },
                style = MaterialTheme.typography.headlineSmall.copy(fontWeight = FontWeight.SemiBold), color = colors.foreground,
            )
            CloudAgentBadge(session, strings)
            session.message?.let { message ->
                GoatSelectionContainer { Text(message, style = MaterialTheme.typography.bodyLarge, color = colors.foreground) }
            }
            val place = listOfNotNull(session.repository, session.branch).joinToString(" · ")
            listOfNotNull(place.ifEmpty { null }, session.accountName, strings.cost(session.spentCents, session.maxCostCents)).forEach {
                Text(it, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
            }
        }
        state.problem?.let { CloudAgentsProblemText(strings.problem(it)) }
        session.notice?.let(strings::notice)?.let {
            Text(it, style = MaterialTheme.typography.bodyMedium, color = colors.foregroundMuted)
        }
        val pages = listOfNotNull(session.pullRequestUrl?.let { strings.openPullRequest to it }, session.url?.let { strings.openPage to it })
        if (pages.isNotEmpty()) {
            Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                pages.forEach { (label, address) ->
                    GoatSecondaryButton(text = label, onClick = { RichContentWebLinks.openBrowserOrSay(context, links, address) }, fullWidth = true)
                }
            }
        }
        Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
            if (session.repository != null) {
                GoatSecondaryButton(
                    text = rememberCloudStartStrings().handOff, onClick = onHandOff, modifier = Modifier.testTag("cloud-hand-off"), fullWidth = true,
                )
            }
            session.offered.forEach { action ->
                strings.action(action.action)?.let { label ->
                    GoatSecondaryButton(
                        text = label, onClick = { onChoose(action) }, modifier = Modifier.testTag("cloud-step-${action.action}"),
                        enabled = state.busySessionId == null, destructive = action.confirm == "ends_session", fullWidth = true,
                    )
                }
            }
        }
    }
}

/** Asks before a step that costs money or ends a session. */
@Composable
private fun CloudAgentsPromptDialog(prompt: CloudAgentPrompt, newLimit: String, strings: CloudAgentsStrings, viewModel: CloudAgentsViewModel) {
    val colors = GoatTheme.colors
    val title = strings.action(prompt.action.action).orEmpty()
    AlertDialog(
        onDismissRequest = viewModel::dismissPrompt,
        containerColor = colors.card,
        tonalElevation = 0.dp,
        titleContentColor = colors.foreground,
        textContentColor = colors.foregroundMuted,
        title = { Text(title) },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                Text(strings.confirm(prompt.action.confirm))
                if (prompt.action.action == "raise_budget") {
                    OutlinedTextField(
                        value = newLimit, onValueChange = viewModel::typeLimit, label = { Text(strings.newLimit) }, singleLine = true,
                        keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Decimal),
                        modifier = Modifier.fillMaxWidth().testTag("cloud-new-limit"),
                    )
                }
            }
        },
        confirmButton = {
            TextButton(onClick = viewModel::agree) {
                Text(title, color = if (prompt.action.confirm == "ends_session") colors.danger else colors.foreground)
            }
        },
        dismissButton = { TextButton(onClick = viewModel::dismissPrompt) { Text(strings.cancel, color = colors.foreground) } },
    )
}
