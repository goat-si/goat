package si.goat.mobile.features.threads.board

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.AddCircleOutline
import androidx.compose.material.icons.outlined.RemoveCircleOutline
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import si.goat.mobile.R
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.liveview.overlay.Wave11FText
import si.goat.mobile.features.liveview.overlay.resolve

/** The plan form, shown in the board sheet in place of the board (iOS ThreadBoardPlanEditorView). */
@Composable
internal fun ThreadBoardPlanEditorBody(editor: ThreadBoardPlanEditor, onClose: () -> Unit, modifier: Modifier = Modifier) {
    val state by editor.state.collectAsStateWithLifecycle()
    var confirmsDiscard by remember { mutableStateOf(false) }
    val cancel = {
        if (!state.isSaving) {
            if (state.isDirty) confirmsDiscard = true else onClose()
        }
    }
    BackHandler(onBack = cancel)
    Column(modifier.fillMaxWidth()) {
        Row(
            Modifier.fillMaxWidth().padding(horizontal = 8.dp, vertical = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            BoardTextButton(stringResource(R.string.b22_plan_cancel), enabled = !state.isSaving, onClick = cancel)
            Box(Modifier.weight(1f), contentAlignment = Alignment.Center) {
                BoardText(stringResource(R.string.b22_plan_edit), BoardType.HeaderTitle, maxLines = 1)
            }
            BoardTextButton(
                stringResource(if (state.isSaving) R.string.b22_plan_saving else R.string.b22_plan_save),
                enabled = state.canSave,
                onClick = { editor.save(onSaved = onClose) },
            )
        }
        when (state.phase) {
            BoardPlanEditorPhase.LOADING -> PlanLoading(Modifier.weight(1f))
            BoardPlanEditorPhase.FAILED -> Column(
                Modifier.weight(1f).fillMaxWidth().padding(horizontal = GoatTokens.HeaderEdgePadding),
                horizontalAlignment = Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.spacedBy(8.dp, Alignment.CenterVertically),
            ) {
                BoardText(stringResource(R.string.b22_plan_unreadable), BoardType.Body)
                BoardTextButton(stringResource(R.string.w11f_board_try_again), onClick = editor::load)
            }
            BoardPlanEditorPhase.READY -> PlanForm(state, editor, Modifier.weight(1f))
        }
    }
    if (confirmsDiscard) {
        AlertDialog(
            onDismissRequest = { confirmsDiscard = false },
            title = { Text(stringResource(R.string.b22_plan_discard_title)) },
            text = { Text(stringResource(R.string.b22_plan_discard_body)) },
            confirmButton = {
                TextButton(onClick = { confirmsDiscard = false; onClose() }) {
                    Text(stringResource(R.string.b22_plan_discard), color = GoatTheme.colors.danger)
                }
            },
            dismissButton = {
                TextButton(onClick = { confirmsDiscard = false }) { Text(stringResource(R.string.b22_plan_keep_editing)) }
            },
        )
    }
}

@Composable
private fun PlanLoading(modifier: Modifier) {
    val label = stringResource(R.string.b22_plan_loading)
    Box(modifier.fillMaxWidth(), contentAlignment = Alignment.Center) {
        CircularProgressIndicator(
            color = GoatTheme.colors.foregroundMuted,
            strokeWidth = 2.dp,
            modifier = Modifier.size(28.dp).semantics {
                contentDescription = label
                liveRegion = LiveRegionMode.Polite
            },
        )
    }
}

@Composable
private fun PlanForm(state: BoardPlanEditorState, editor: ThreadBoardPlanEditor, modifier: Modifier) {
    val enabled = !state.isSaving
    val radius = GoatTokens.PairingCardRadius
    LazyColumn(modifier.fillMaxWidth(), contentPadding = PaddingValues(GoatTokens.HeaderEdgePadding, 8.dp)) {
        state.message?.let { message ->
            item(key = "plan-message") {
                Row(Modifier.fillMaxWidth().padding(bottom = 8.dp), verticalAlignment = Alignment.CenterVertically) {
                    BoardText(
                        message.resolve(),
                        BoardType.Caption,
                        Modifier.weight(1f).semantics { liveRegion = LiveRegionMode.Polite },
                    )
                    if (state.needsReload) {
                        BoardTextButton(stringResource(R.string.w11f_board_try_again), enabled = enabled, onClick = editor::reviewLatest)
                    }
                }
            }
        }
        item(key = "plan-goal") {
            Column(Modifier.fillMaxWidth().background(GoatTheme.colors.card, RoundedCornerShape(radius))) {
                PlanSectionLabel(stringResource(R.string.w11f_board_goal))
                PlanField(state.goalTitle, editor::setGoalTitle, stringResource(R.string.b22_plan_goal_title), enabled)
                PlanChangedElsewhere(state.changedElsewhere[BOARD_PLAN_GOAL_TITLE])
                BoardHairline()
                PlanField(state.goalLine, editor::setGoalLine, stringResource(R.string.b22_plan_goal_line), enabled)
                PlanChangedElsewhere(state.changedElsewhere[BOARD_PLAN_GOAL_LINE])
            }
        }
        item(key = "plan-outcomes-head") {
            Column {
                Spacer(Modifier.height(12.dp))
                Column(
                    Modifier.fillMaxWidth().background(GoatTheme.colors.card, RoundedCornerShape(topStart = radius, topEnd = radius)),
                ) { PlanSectionLabel(stringResource(R.string.w11f_board_outcomes)) }
            }
        }
        items(state.outcomes, key = { "plan-outcome:${it.id}" }) { outcome ->
            Column(Modifier.fillMaxWidth().background(GoatTheme.colors.card)) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    PlanField(
                        outcome.text,
                        { editor.setOutcome(outcome.id, it) },
                        stringResource(R.string.b22_plan_outcome),
                        enabled,
                        Modifier.weight(1f),
                    )
                    PlanIconButton(
                        Icons.Outlined.RemoveCircleOutline,
                        stringResource(R.string.b22_plan_remove_outcome, outcome.text),
                        enabled,
                    ) { editor.removeOutcome(outcome.id) }
                }
                PlanChangedElsewhere(state.changedElsewhere[outcome.id])
                BoardHairline()
            }
        }
        item(key = "plan-outcome-add") {
            val label = stringResource(R.string.w11f_board_add_outcome)
            Row(
                Modifier.fillMaxWidth().background(GoatTheme.colors.card, RoundedCornerShape(bottomStart = radius, bottomEnd = radius)),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                PlanField(state.newOutcome, editor::setNewOutcome, label, enabled, Modifier.weight(1f))
                PlanIconButton(Icons.Outlined.AddCircleOutline, label, state.canAddOutcome, editor::addOutcome)
            }
        }
    }
}

@Composable
private fun PlanSectionLabel(text: String) {
    Box(Modifier.padding(start = 14.dp, end = 14.dp, top = 14.dp)) { BoardSectionLabel(text) }
}

@Composable
private fun PlanChangedElsewhere(text: Wave11FText?) {
    if (text == null) return
    BoardText(text.resolve(), BoardType.Caption, Modifier.padding(start = 14.dp, end = 14.dp, bottom = 10.dp), muted = true)
}

@Composable
private fun PlanIconButton(icon: ImageVector, label: String, enabled: Boolean, onClick: () -> Unit) {
    val colors = GoatTheme.colors
    IconButton(onClick = onClick, enabled = enabled, modifier = Modifier.size(GoatTokens.MinTouchTarget)) {
        Icon(icon, contentDescription = label, tint = if (enabled) colors.foreground else colors.foregroundTertiary, modifier = Modifier.size(20.dp))
    }
}

@Composable
private fun PlanField(
    value: String,
    onValueChange: (String) -> Unit,
    label: String,
    enabled: Boolean,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    BasicTextField(
        value = value,
        onValueChange = onValueChange,
        enabled = enabled,
        maxLines = 6,
        textStyle = boardTextStyle(BoardType.Body).copy(color = colors.foreground),
        cursorBrush = SolidColor(colors.foreground),
        modifier = modifier.fillMaxWidth().heightIn(min = GoatTokens.MinTouchTarget).semantics { contentDescription = label },
        decorationBox = { inner ->
            Box(
                Modifier.fillMaxWidth().heightIn(min = GoatTokens.MinTouchTarget).padding(horizontal = 14.dp, vertical = 10.dp),
                contentAlignment = Alignment.CenterStart,
            ) {
                if (value.isEmpty()) BoardText(label, BoardType.Body, color = colors.foregroundTertiary, maxLines = 1)
                inner()
            }
        },
    )
}
