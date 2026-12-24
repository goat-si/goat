package si.goat.mobile.features.bots.chat

import androidx.compose.ui.res.stringResource
import si.goat.mobile.R

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.BorderStroke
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
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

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
    GoatBotRunConfirmationDialog(state = state, viewModel = viewModel)
    Column(
        modifier = modifier
            .fillMaxSize()
            .background(colors.screen)
            .windowInsetsPadding(WindowInsets.statusBars)
            .navigationBarsPadding()
            .imePadding(),
    ) {
        GoatBotRoutinesHeader(onBack = onBack)
        GoatBotRoutinesBodyContent(
            state = state,
            viewModel = viewModel,
            embedded = false,
            modifier = Modifier.weight(1f).fillMaxWidth(),
        )
    }
}

/** Shared run-now confirmation dialog used by both standalone Routines and the Home sheet (`MobileBotRoutines.tsx`). */
@Composable
internal fun GoatBotRunConfirmationDialog(
    state: GoatBotFullUiState,
    viewModel: GoatBotFullViewModel,
) {
    val colors = GoatTheme.colors
    val confirmation = state.pendingRunConfirmation ?: return
    AlertDialog(
        onDismissRequest = viewModel::cancelRunRoutine,
        containerColor = colors.card,
        titleContentColor = colors.foreground,
        textContentColor = colors.foreground,
        title = {
            Text(
                text = stringResource(R.string.bot_routine_run_confirm_title, confirmation.machineName),
                style = MaterialTheme.typography.titleMedium,
            )
        },
        text = {
            Text(
                text = stringResource(R.string.bot_routine_run_confirm_message, confirmation.routineTitle, confirmation.machineName),
                style = MaterialTheme.typography.bodyMedium,
            )
        },
        confirmButton = {
            TextButton(
                onClick = { viewModel.confirmRunRoutine(confirmation) },
                modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
            ) {
                Text(
                    text = stringResource(R.string.bot_routine_run_confirm_action, confirmation.machineName),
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
                    text = stringResource(R.string.bot_roster_cancel),
                    color = colors.foreground,
                    style = MaterialTheme.typography.labelLarge,
                )
            }
        },
    )
}

/**
 * Reusable routines body shared by `GoatBotRoutinesScreen` and the bot Home sheet (`MobileBotWork.tsx:672-710`).
 * When [embedded] is true, renders directly inside a parent scroll container without a nested `LazyColumn`.
 */
@Composable
internal fun GoatBotRoutinesBodyContent(
    state: GoatBotFullUiState,
    viewModel: GoatBotFullViewModel,
    embedded: Boolean,
    onRoutineEdit: (() -> Unit)? = null,
    modifier: Modifier = Modifier,
) {
    when {
        state.loadState is GoatBotLoadState.Idle || state.loadState is GoatBotLoadState.Loading -> {
            GoatBotRoutineMessage(
                headline = GoatBotEmptyCopy.ROUTINES_LOADING,
                loading = true,
                embedded = embedded,
                modifier = modifier,
            )
        }
        state.loadState is GoatBotLoadState.Failed -> {
            val failed = state.loadState as GoatBotLoadState.Failed
            GoatBotRoutineMessage(
                headline = GoatBotEmptyCopy.ROUTINES_ERROR,
                detail = failed.message.takeIf { it.isNotBlank() },
                actionLabel = stringResource(R.string.bot_roster_retry),
                onAction = viewModel::load,
                embedded = embedded,
                modifier = modifier,
            )
        }
        state.snapshot?.isOnline == false -> {
            val name = state.snapshot?.botName?.takeIf { it.isNotBlank() } ?: "GOAT Bot"
            GoatBotRoutineMessage(
                headline = GoatBotEmptyCopy.routinesOffline(name),
                embedded = embedded,
                modifier = modifier,
            )
        }
        embedded -> GoatBotRoutineCardBlock(state, viewModel, modifier, onRoutineEdit)
        else -> GoatBotRoutineList(state = state, viewModel = viewModel, modifier = modifier)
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
                    contentDescription = stringResource(R.string.library_rn_d894f6cb29f7a3ea),
                    tint = colors.foreground,
                )
            }
        }
        Text(
            text = stringResource(R.string.bot_home_routines_heading),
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
    embedded: Boolean = false,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val content = @Composable {
        Column(
            modifier = if (embedded) {
                Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 14.dp)
            } else {
                Modifier
                    .fillMaxSize()
                    .verticalScroll(rememberScrollState())
                    .padding(horizontal = 24.dp, vertical = 24.dp)
            },
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            if (loading) {
                CircularProgressIndicator(
                    modifier = Modifier.size(20.dp),
                    color = colors.foreground,
                    strokeWidth = 2.dp,
                )
            }
            Text(
                text = headline,
                style = MaterialTheme.typography.bodyMedium,
                color = colors.foregroundMuted,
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
    if (embedded) {
        Surface(
            modifier = modifier.fillMaxWidth(),
            shape = RoundedCornerShape(GoatTokens.CardRadius),
            color = colors.groupedCard,
            border = BorderStroke(GoatTokens.BorderWidth, colors.border),
            contentColor = colors.foreground,
            tonalElevation = 0.dp,
            shadowElevation = 0.dp,
        ) {
            content()
        }
    } else {
        content()
    }
}

@Composable
private fun GoatBotRoutineCardBlock(
    state: GoatBotFullUiState,
    viewModel: GoatBotFullViewModel,
    modifier: Modifier = Modifier,
    onRoutineEdit: (() -> Unit)? = null,
) {
    val colors = GoatTheme.colors
    val nowMillis = state.nowMillis
    val routines = state.visibleRoutines
    val snapshot = state.snapshot ?: return
    val total = snapshot.routines.size
    val access = snapshot.routineContext
    val edits = viewModel.routineEdits
    val busy = edits.state.collectAsStateWithLifecycle().value.busy
    Column(
        modifier = modifier.fillMaxWidth(),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        RoutineManagement(snapshot, edits)
        snapshot.routinesError?.let { RoutineListError(it, viewModel::load) }
        if (total == 0 && snapshot.routinesKnown) Text(GoatBotEmptyCopy.ROUTINES_EMPTY, color = colors.foregroundMuted)
        // Inside the open Home sheet the error alerts over the sheet (homeSheetAlert), so it is not drawn twice.
        state.actionErrorMessage?.takeIf { state.homeSheetAlert() == null }?.let { actionError ->
            Text(
                text = actionError,
                style = MaterialTheme.typography.bodySmall,
                color = colors.danger,
            )
        }
        Surface(
            modifier = Modifier.fillMaxWidth(),
            shape = RoundedCornerShape(GoatTokens.CardRadius),
            color = colors.groupedCard,
            border = BorderStroke(GoatTokens.BorderWidth, colors.border),
            contentColor = colors.foreground,
            tonalElevation = 0.dp,
            shadowElevation = 0.dp,
        ) {
            Column {
                routines.forEachIndexed { index, routine ->
                    GoatBotRoutineBlock(
                        routine = routine,
                        access = access,
                        editing = busy,
                        onEdit = onRoutineEdit,
                        onDelete = { edits.requestDelete(routine) },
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
        if (access?.goat2 == true && !access.canManage) {
            Text(
                text = if (access.showCrud) {
                    stringResource(R.string.bot_routine_permission_required)
                } else {
                    stringResource(R.string.bot_routine_manage_desktop)
                },
                color = colors.foregroundMuted,
                style = MaterialTheme.typography.bodySmall,
            )
        }
        if (total > GoatBotRoutineFormat.VISIBLE_LIMIT) {
            TextButton(
                onClick = viewModel::toggleShowAllRoutines,
                modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                colors = ButtonDefaults.textButtonColors(contentColor = colors.foreground),
            ) {
                Text(
                    text = if (state.showAllRoutines) {
                        stringResource(R.string.bot_roster_show_less)
                    } else {
                        stringResource(R.string.bot_home_show_more)
                    },
                    style = MaterialTheme.typography.labelLarge,
                )
            }
        }
    }
}

/** The list could not be read. Routines shown under it are the last ones that were. */
@Composable
private fun RoutineListError(detail: String, onRetry: () -> Unit) {
    val colors = GoatTheme.colors
    Row(verticalAlignment = Alignment.CenterVertically) {
        Column(Modifier.weight(1f)) {
            Text(stringResource(R.string.b22_bot_routines_failed), style = MaterialTheme.typography.bodyMedium, color = colors.danger)
            if (detail.isNotBlank()) Text(detail, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
        }
        TextButton(onClick = onRetry, modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget)) {
            Text(stringResource(R.string.bot_roster_retry), style = MaterialTheme.typography.labelLarge, color = colors.foreground)
        }
    }
}

@Composable
private fun GoatBotRoutineList(
    state: GoatBotFullUiState,
    viewModel: GoatBotFullViewModel,
    modifier: Modifier = Modifier,
) {
    LazyColumn(
        modifier = modifier.fillMaxSize(),
        contentPadding = PaddingValues(horizontal = 16.dp, vertical = 16.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        item(key = "routine-group") {
            GoatBotRoutineCardBlock(state = state, viewModel = viewModel)
        }
    }
}
