package si.goat.mobile.features.demo

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.WindowInsetsSides
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.only
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.lazy.items
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Description
import androidx.compose.material.icons.outlined.Inbox
import androidx.compose.material.icons.rounded.Folder
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.getValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import si.goat.mobile.R
import si.goat.mobile.designsystem.components.GoatCard
import si.goat.mobile.designsystem.components.GoatEmptyState
import si.goat.mobile.designsystem.components.GoatFloatingDockLayout
import si.goat.mobile.designsystem.components.GoatHairline
import si.goat.mobile.designsystem.components.GoatInboxActionPill
import si.goat.mobile.designsystem.components.GoatInboxQuestionOption
import si.goat.mobile.designsystem.components.GoatLibraryRow
import si.goat.mobile.designsystem.components.GoatListSectionHeader
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.designsystem.theme.GoatType
import si.goat.mobile.features.bots.face.BotFacePlace
import si.goat.mobile.features.bots.tab.BotDrawnFace
import si.goat.mobile.navigation.WorkspaceMuseDock
import si.goat.mobile.navigation.WorkspaceTab
import si.goat.mobile.navigation.WorkspaceTabHeader

/** Draws the demo while [session] has one, else the app with a way into it. */
@Composable
fun DemoModeHost(session: DemoModeSession, app: @Composable () -> Unit) {
    val state by session.state.collectAsStateWithLifecycle()
    val demo = state
    if (demo == null) {
        CompositionLocalProvider(LocalDemoModeEntry provides session::enter, content = app)
    } else {
        DemoModeScreen(demo, session)
    }
}

@Composable
internal fun DemoModeScreen(state: DemoModeState, session: DemoModeSession) {
    BackHandler(onBack = session::back)
    Column(
        Modifier
            .fillMaxSize()
            .background(GoatTheme.colors.screen)
            .windowInsetsPadding(WindowInsets.safeDrawing.only(WindowInsetsSides.Top + WindowInsetsSides.Horizontal))
            .testTag("demo-mode"),
    ) {
        DemoBanner(onExit = session::exit)
        Box(Modifier.weight(1f)) {
            val page = state.page
            if (page == null) DemoTabs(state, session) else DemoPageView(page, state, session)
        }
    }
}

/** Always on screen, so nobody takes the samples for their own work. Both ends lead back to the pairing page. */
@Composable
private fun DemoBanner(onExit: () -> Unit) {
    val colors = GoatTheme.colors
    Column {
        Row(
            Modifier.fillMaxWidth().background(colors.groupedCard).padding(start = 16.dp, end = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Box(
                Modifier
                    .weight(1f)
                    .heightIn(min = GoatTokens.MinTouchTarget)
                    .clickable(role = Role.Button, onClick = onExit)
                    .testTag("demo-pair"),
                contentAlignment = Alignment.CenterStart,
            ) {
                Text(
                    stringResource(R.string.demo_banner), style = GoatType.Caption, color = colors.foreground,
                    maxLines = 2, overflow = TextOverflow.Ellipsis,
                )
            }
            Box(
                Modifier
                    .heightIn(min = GoatTokens.MinTouchTarget)
                    .clickable(role = Role.Button, onClick = onExit)
                    .testTag("demo-exit")
                    .padding(horizontal = 12.dp),
                contentAlignment = Alignment.Center,
            ) {
                Text(stringResource(R.string.demo_exit), style = GoatType.Caption, color = colors.foregroundMuted, maxLines = 1)
            }
        }
        GoatHairline()
    }
}

@Composable
private fun DemoTabs(state: DemoModeState, session: DemoModeSession) {
    GoatFloatingDockLayout(
        dock = { WorkspaceMuseDock(state.tab, state.dotCount, composer = null, onComposer = {}, onSelectTab = session::select) },
    ) { dockPadding ->
        Column(Modifier.fillMaxSize()) {
            WorkspaceTabHeader(
                title = stringResource(state.tab.labelRes), accountInitial = "G", onOpenAccount = { session.open(DemoPage.Settings) },
            )
            DemoList(dockPadding) {
                when (state.tab) {
                    WorkspaceTab.BOTS -> bots(session)
                    WorkspaceTab.THREADS -> threads(state, session)
                    WorkspaceTab.INBOX -> inbox(state, session)
                    WorkspaceTab.LIBRARY -> library(session)
                }
            }
        }
    }
}

/** One column in the middle of a wide window. */
@Composable
internal fun DemoList(bottom: PaddingValues, modifier: Modifier = Modifier, content: LazyListScope.() -> Unit) {
    Box(modifier.fillMaxSize(), contentAlignment = Alignment.TopCenter) {
        LazyColumn(
            Modifier.widthIn(max = 720.dp).fillMaxSize(),
            contentPadding = PaddingValues(start = 16.dp, end = 16.dp, top = 8.dp, bottom = bottom.calculateBottomPadding() + 16.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
            content = content,
        )
    }
}

private fun LazyListScope.bots(session: DemoModeSession) {
    item {
        Column(Modifier.padding(bottom = 6.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            Text(stringResource(R.string.demo_intro_title), style = GoatType.SectionTitle, color = GoatTheme.colors.foreground)
            Text(stringResource(R.string.demo_intro), style = GoatType.Caption, color = GoatTheme.colors.foregroundMuted)
        }
    }
    items(DemoBot.entries) { bot ->
        GoatLibraryRow(demoBotName(bot), stringResource(bot.aboutRes), onClick = { session.open(DemoPage.Bot(bot)) }) {
            DemoFace(bot, small = false)
        }
    }
}

@Composable
internal fun demoBotName(bot: DemoBot): String = bot.nameRes?.let { stringResource(it) } ?: "GOAT"

@Composable
internal fun DemoFace(bot: DemoBot, small: Boolean) =
    BotDrawnFace(bot.shape, accent = null, size = if (small) 26.dp else 40.dp, seed = bot.name, state = bot.face, place = BotFacePlace.STILL)

private fun LazyListScope.threads(state: DemoModeState, session: DemoModeSession) = items(DemoThread.entries) { thread ->
    val status = stringResource(
        when {
            thread == DemoThread.SEARCH -> R.string.bot_live_phase_working
            thread == DemoThread.SIGN_IN && state.runsTests == null -> R.string.b22_bot_state_waiting
            else -> R.string.demo_done
        },
    )
    GoatLibraryRow(stringResource(thread.titleRes), thread.project + " · " + status, onClick = { session.open(DemoPage.Thread(thread)) }) {}
}

private fun LazyListScope.inbox(state: DemoModeState, session: DemoModeSession) {
    if (state.waitingCount == 0) {
        item { GoatEmptyState(Icons.Outlined.Inbox, stringResource(R.string.demo_inbox_empty), stringResource(R.string.demo_inbox_empty_detail)) }
        return
    }
    if (state.runsTests == null) item {
        Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
            Text(stringResource(R.string.demo_thread_sign_in), style = GoatType.Caption, color = GoatTheme.colors.foregroundMuted)
            DemoApproval(session)
        }
    }
    if (!state.isColorSent) item { DemoQuestion(state, session) }
}

@Composable
private fun DemoQuestion(state: DemoModeState, session: DemoModeSession) = GoatCard(Modifier.fillMaxWidth()) {
    Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
        Text(stringResource(R.string.demo_question), style = GoatType.RowTitle, color = GoatTheme.colors.foreground)
        DemoSamples.colors.forEach { color ->
            GoatInboxQuestionOption(stringResource(color), null, selected = color == state.chosenColor, multi = false, enabled = true) {
                session.chooseColor(color)
            }
        }
        GoatInboxActionPill(
            stringResource(R.string.inbox_queue_submit_answers), primary = state.chosenColor != null, enabled = state.chosenColor != null,
            modifier = Modifier.fillMaxWidth(), onClick = session::sendColor,
        )
    }
}

private fun LazyListScope.library(session: DemoModeSession) {
    item { GoatListSectionHeader(stringResource(R.string.files_title)) }
    items(DemoSamples.projects) { (name, path) ->
        GoatLibraryRow(name, path) { Icon(Icons.Rounded.Folder, contentDescription = null, tint = GoatTheme.colors.foregroundMuted) }
    }
    DemoDocument.entries.forEach { document ->
        item { GoatListSectionHeader(stringResource(document.kindRes)) }
        item {
            GoatLibraryRow(stringResource(document.titleRes), stringResource(document.kindRes), onClick = { session.open(DemoPage.Document(document)) }) {
                Icon(Icons.Outlined.Description, contentDescription = null, tint = GoatTheme.colors.foregroundMuted)
            }
        }
    }
}
