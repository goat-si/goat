package si.goat.mobile.features.goatbotfull

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

@Composable
fun GoatBotChatScreen(
    viewModel: GoatBotFullViewModel,
    modifier: Modifier = Modifier,
    onOpenArtifact: (artifactId: String, version: Int?) -> Unit = { _, _ -> },
    onOpenRoutines: () -> Unit = {},
) {
    val colors = GoatTheme.colors
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    LaunchedEffect(viewModel) {
        if (viewModel.uiState.value.loadState is GoatBotLoadState.Idle) {
            viewModel.load()
        }
    }
    val botName = state.snapshot?.botName?.takeIf { it.isNotBlank() } ?: "GOAT Bot"
    Column(
        modifier = modifier
            .fillMaxSize()
            .background(colors.screen)
            .windowInsetsPadding(WindowInsets.statusBars)
            .navigationBarsPadding()
            .imePadding(),
    ) {
        GoatBotChatHeader(botName = botName, onOpenRoutines = onOpenRoutines)
        HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)
        Box(modifier = Modifier.weight(1f).fillMaxWidth()) {
            if (state.rows.isEmpty()) {
                GoatBotEmptyChat(state = state, botName = botName, onDraft = viewModel::updateComposer, onRetry = viewModel::load)
            } else {
                GoatBotTranscript(
                    state = state,
                    botName = botName,
                    onOpenArtifact = onOpenArtifact,
                    onAnswer = viewModel::answerQuestion,
                    onRespond = viewModel::respondToApproval,
                    onResolve = viewModel::resolveProposal,
                )
            }
        }
        state.actionErrorMessage?.let { message ->
            GoatBotNotice(message = message, danger = true, onDismiss = viewModel::dismissBanners)
        }
        state.statusBannerMessage?.let { message ->
            GoatBotNotice(message = message, danger = false, onDismiss = viewModel::dismissBanners)
        }
        if (state.isSending) {
            Text(
                text = GoatBotQuestionCopy.SENDING,
                style = MaterialTheme.typography.bodySmall,
                color = colors.foregroundMuted,
                modifier = Modifier.padding(horizontal = 16.dp, vertical = 4.dp),
            )
        }
        GoatBotComposer(
            text = state.composerText,
            botName = botName,
            canSubmit = state.canSubmit,
            onTextChange = viewModel::updateComposer,
            onSend = viewModel::send,
        )
    }
}

@Composable
private fun GoatBotChatHeader(botName: String, onOpenRoutines: () -> Unit) {
    val colors = GoatTheme.colors
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .height(GoatTokens.HeaderRowHeight)
            .padding(horizontal = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(
            text = botName,
            style = MaterialTheme.typography.titleLarge,
            color = colors.foreground,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier
                .weight(1f)
                .padding(horizontal = 8.dp),
        )
        TextButton(
            onClick = onOpenRoutines,
            modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
            colors = ButtonDefaults.textButtonColors(contentColor = colors.foreground),
        ) {
            Text("Routines", style = MaterialTheme.typography.labelLarge)
        }
    }
}

@Composable
private fun GoatBotTranscript(
    state: GoatBotFullUiState,
    botName: String,
    onOpenArtifact: (String, Int?) -> Unit,
    onAnswer: (String, Int) -> Unit,
    onRespond: (String, String) -> Unit,
    onResolve: (String, Boolean) -> Unit,
) {
    val listState = rememberLazyListState()
    LaunchedEffect(state.rows.lastOrNull()?.key) {
        val last = state.rows.lastIndex
        if (last >= 0) listState.scrollToItem(last)
    }
    val canAnswer = state.snapshot?.isOnline == true
    LazyColumn(
        state = listState,
        modifier = Modifier.fillMaxSize(),
        contentPadding = PaddingValues(horizontal = 16.dp, vertical = 8.dp),
    ) {
        items(items = state.rows, key = { it.key }) { row ->
            when (row) {
                is GoatBotChatRow.DayStamp -> GoatBotDayStampRow(row.label)
                is GoatBotChatRow.Item -> {
                    val top = if (
                        row.position == GoatBotGroupPosition.FIRST ||
                        row.position == GoatBotGroupPosition.SINGLE
                    ) {
                        16.dp
                    } else {
                        4.dp
                    }
                    Column(modifier = Modifier.fillMaxWidth().padding(top = top)) {
                        GoatBotEntryBody(
                            entry = row.entry,
                            position = row.position,
                            showReceipt = row.showReceipt,
                            botName = botName,
                            canAnswer = canAnswer,
                            state = state,
                            onOpenArtifact = onOpenArtifact,
                            onAnswer = onAnswer,
                            onRespond = onRespond,
                            onResolve = onResolve,
                        )
                    }
                }
            }
        }
    }
}

@Composable
private fun GoatBotEntryBody(
    entry: GoatBotEntry,
    position: GoatBotGroupPosition,
    showReceipt: Boolean,
    botName: String,
    canAnswer: Boolean,
    state: GoatBotFullUiState,
    onOpenArtifact: (String, Int?) -> Unit,
    onAnswer: (String, Int) -> Unit,
    onRespond: (String, String) -> Unit,
    onResolve: (String, Boolean) -> Unit,
) {
    when (entry) {
        is GoatBotEntry.User -> GoatBotUserBubble(entry = entry, botName = botName, showReceipt = showReceipt)
        is GoatBotEntry.Bot -> {
            if (entry.text.isNotBlank()) {
                GoatBotProseRow(
                    text = entry.text,
                    botName = botName,
                    tone = entry.tone,
                    proactive = entry.proactive,
                    position = position,
                )
            }
            if (entry.options.isNotEmpty()) {
                GoatBotQuestionCard(
                    entry = entry,
                    canAnswer = canAnswer && entry.id !in state.answeringMessageIds,
                    onAnswer = { index -> onAnswer(entry.id, index) },
                )
            }
        }
        is GoatBotEntry.Approval -> GoatBotApprovalCard(
            entry = entry,
            respondingApprovalId = state.respondingApprovalId,
            closed = entry.request.requestId in state.closedApprovalIds,
            onRespond = { optionId -> onRespond(entry.request.requestId, optionId) },
        )
        is GoatBotEntry.Proposal -> GoatBotProposalCard(
            proposal = entry.proposal,
            settled = state.settledProposals[entry.proposal.proposalId],
            saving = entry.proposal.proposalId in state.savingProposalIds,
            nowMillis = state.nowMillis,
            onResolve = { accept -> onResolve(entry.proposal.proposalId, accept) },
        )
        is GoatBotEntry.Artifact -> GoatBotArtifactRow(
            title = entry.displayTitle,
            version = entry.version,
            onClick = { onOpenArtifact(entry.artifactId, entry.version) },
        )
        is GoatBotEntry.Event -> GoatBotEventRow(entry.text)
    }
}
