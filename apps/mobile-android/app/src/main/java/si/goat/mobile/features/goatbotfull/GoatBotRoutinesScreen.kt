package si.goat.mobile.features.goatbotfull

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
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
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

@Composable
fun GoatBotRoutinesScreen(
    viewModel: GoatBotFullViewModel,
    modifier: Modifier = Modifier,
    onBack: (() -> Unit)? = null,
) {
    val colors = GoatTheme.colors
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    LaunchedEffect(viewModel) {
        if (viewModel.uiState.value.loadState is GoatBotLoadState.Idle) {
            viewModel.load()
        }
    }
    val confirmation = state.pendingRunConfirmation
    BackHandler(enabled = confirmation != null || onBack != null) {
        if (confirmation != null) viewModel.cancelRunRoutine() else onBack?.invoke()
    }
    if (confirmation != null) {
        AlertDialog(
            onDismissRequest = viewModel::cancelRunRoutine,
            containerColor = colors.card,
            titleContentColor = colors.foreground,
            textContentColor = colors.foreground,
            title = {
                Text(confirmation.title, style = MaterialTheme.typography.titleMedium)
            },
            text = {
                Text(confirmation.message, style = MaterialTheme.typography.bodyMedium)
            },
            confirmButton = {
                TextButton(
                    onClick = { viewModel.confirmRunRoutine(confirmation) },
                    modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                ) {
                    Text(
                        text = confirmation.confirmLabel,
                        color = colors.foreground,
                        style = MaterialTheme.typography.labelLarge,
                    )
                }
            },
            dismissButton = {
                TextButton(
                    onClick = viewModel::cancelRunRoutine,
                    modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                ) {
                    Text(
                        text = confirmation.cancelLabel,
                        color = colors.foreground,
                        style = MaterialTheme.typography.labelLarge,
                    )
                }
            },
        )
    }
    Column(
        modifier = modifier
            .fillMaxSize()
            .background(colors.screen)
            .windowInsetsPadding(WindowInsets.statusBars)
            .navigationBarsPadding()
            .imePadding(),
    ) {
        GoatBotRoutinesHeader(onBack = onBack)
        HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)
        when {
            state.loadState is GoatBotLoadState.Idle || state.loadState is GoatBotLoadState.Loading -> {
                GoatBotRoutineMessage(
                    headline = GoatBotEmptyCopy.ROUTINES_LOADING,
                    loading = true,
                )
            }
            state.loadState is GoatBotLoadState.Failed -> {
                val failed = state.loadState as GoatBotLoadState.Failed
                GoatBotRoutineMessage(
                    headline = GoatBotEmptyCopy.ROUTINES_ERROR,
                    detail = failed.message.takeIf { it.isNotBlank() },
                    actionLabel = "Try again",
                    onAction = viewModel::load,
                )
            }
            state.snapshot?.isOnline == false -> {
                val name = state.snapshot?.botName?.takeIf { it.isNotBlank() } ?: "GOAT Bot"
                GoatBotRoutineMessage(headline = GoatBotEmptyCopy.routinesOffline(name))
            }
            state.snapshot != null && state.snapshot?.routines.isNullOrEmpty() -> {
                GoatBotRoutineMessage(headline = GoatBotEmptyCopy.ROUTINES_EMPTY)
            }
            else -> GoatBotRoutineList(state = state, viewModel = viewModel)
        }
    }
}

@Composable
private fun GoatBotRoutinesHeader(onBack: (() -> Unit)?) {
    val colors = GoatTheme.colors
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .height(GoatTokens.HeaderRowHeight)
            .padding(horizontal = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        if (onBack != null) {
            IconButton(
                onClick = onBack,
                modifier = Modifier.size(GoatTokens.MinTouchTarget),
            ) {
                Icon(
                    imageVector = Icons.AutoMirrored.Rounded.ArrowBack,
                    contentDescription = "Back",
                    tint = colors.foreground,
                )
            }
        }
        Text(
            text = "Routines",
            style = MaterialTheme.typography.titleLarge,
            color = colors.foreground,
            modifier = Modifier
                .weight(1f)
                .padding(horizontal = 8.dp),
        )
    }
}

@Composable
private fun GoatBotRoutineMessage(
    headline: String,
    detail: String? = null,
    loading: Boolean = false,
    actionLabel: String? = null,
    onAction: (() -> Unit)? = null,
) {
    val colors = GoatTheme.colors
    Column(
        modifier = Modifier
            .fillMaxSize()
            .verticalScroll(rememberScrollState())
            .padding(horizontal = 24.dp, vertical = 24.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        if (loading) {
            CircularProgressIndicator(
                modifier = Modifier.size(24.dp),
                color = colors.foreground,
                strokeWidth = 2.dp,
            )
        }
        Text(
            text = headline,
            style = MaterialTheme.typography.bodyLarge,
            color = colors.foreground,
        )
        if (!detail.isNullOrBlank()) {
            Text(
                text = detail,
                style = MaterialTheme.typography.bodySmall,
                color = colors.foregroundMuted,
            )
        }
        if (actionLabel != null && onAction != null) {
            TextButton(
                onClick = onAction,
                modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                colors = ButtonDefaults.textButtonColors(contentColor = colors.foreground),
            ) {
                Text(actionLabel, style = MaterialTheme.typography.labelLarge)
            }
        }
    }
}

@Composable
private fun GoatBotRoutineList(state: GoatBotFullUiState, viewModel: GoatBotFullViewModel) {
    val colors = GoatTheme.colors
    val nowMillis = state.nowMillis
    val routines = state.visibleRoutines
    val total = state.snapshot?.routines?.size ?: routines.size
    LazyColumn(
        modifier = Modifier.fillMaxSize(),
        contentPadding = PaddingValues(horizontal = 16.dp, vertical = 16.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        val actionError = state.actionErrorMessage
        if (actionError != null) {
            item(key = "action-error") {
                Text(
                    text = actionError,
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.danger,
                )
            }
        }
        item(key = "routine-group") {
            Surface(
                modifier = Modifier.fillMaxWidth(),
                shape = RoundedCornerShape(GoatTokens.SheetRadius),
                color = colors.groupedCard,
                contentColor = colors.foreground,
                tonalElevation = 0.dp,
                shadowElevation = 0.dp,
            ) {
                Column {
                    routines.forEachIndexed { index, routine ->
                        GoatBotRoutineBlock(
                            routine = routine,
                            nowMillis = nowMillis,
                            toggling = routine.id in state.togglingRoutineIds,
                            running = routine.id in state.runningRoutineIds,
                            onToggle = { enabled -> viewModel.setRoutineEnabled(routine.id, enabled) },
                            onRun = { viewModel.requestRunRoutine(routine.id) },
                        )
                        if (index < routines.lastIndex) {
                            HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)
                        }
                    }
                }
            }
        }
        if (total > GoatBotRoutineFormat.VISIBLE_LIMIT) {
            item(key = "show-more") {
                TextButton(
                    onClick = viewModel::toggleShowAllRoutines,
                    modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                    colors = ButtonDefaults.textButtonColors(contentColor = colors.foreground),
                ) {
                    Text(
                        text = if (state.showAllRoutines) {
                            GoatBotRoutineFormat.SHOW_LESS
                        } else {
                            GoatBotRoutineFormat.SHOW_MORE
                        },
                        style = MaterialTheme.typography.labelLarge,
                    )
                }
            }
        }
    }
}
