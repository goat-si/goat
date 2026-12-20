package si.goat.mobile.features.threads.newtask

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Shield
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import si.goat.mobile.core.models.NewTaskRuntimeMode
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.designsystem.components.GoatMenu
import si.goat.mobile.designsystem.components.GoatMenuAction
import si.goat.mobile.features.threads.detail.ModelPickerFavoritesStore
import si.goat.mobile.features.threads.detail.ModelPickerState
import si.goat.mobile.features.threads.detail.PickerEffortStage
import si.goat.mobile.features.threads.detail.PickerModelStage
import si.goat.mobile.designsystem.theme.GoatTheme

/** The draft below the settings routes and its state, or null when it is gone (RN goes back then). */
@Composable
private fun settingsDraft(flow: NewTaskFlow): NewTaskDraftState? {
    val navigator = LocalGoatNavigator.current
    val drafts by flow.store.all.collectAsStateWithLifecycle()
    val draft = navigator.draftBelowTop()
    val state = draft?.let { drafts[it.requestId] ?: flow.store.get(it.requestId) }
        ?.takeIf { it.resolveEffectiveSelection(draft.projectRef()) != null }
    LaunchedEffect(state == null) { if (state == null) navigator.goBack() }
    return state
}

/**
 * RN NewTaskThreadSettingsRouteScreen (ThreadSettingsSheet.tsx:96-141, ThreadSettingsTraits.tsx): the draft's model
 * and effort through lane A3's picker stage, and the Runtime choice. Plan mode is off (NEW_TASK_PLAN_MODE_ENABLED),
 * so RN shows no Build/Plan control.
 */
@Composable
fun NewTaskThreadSettingsScreen(flow: NewTaskFlow) {
    val navigator = LocalGoatNavigator.current
    val colors = GoatTheme.colors
    val state = settingsDraft(flow) ?: return
    val selection = state.resolveEffectiveSelection(state.project) ?: return
    val model = state.availableModels.firstOrNull { it.id == selection.modelId }
    val picker = ModelPickerState.open(selection)
    fun apply(next: ModelPickerState) = flow.controller.setSelection(state.requestId, next.draft)
    Column(Modifier.fillMaxWidth().background(colors.card).navigationBarsPadding()) {
        PickerEffortStage(
            model = model,
            draft = selection,
            onOpenModels = { navigator.navigate(GoatRoute.NewTaskModelPicker) },
            onEffort = { apply(picker.chooseEffort(it, model)) },
            onMode = { apply(picker.chooseMode(it)) },
            onTogglePersistent = { apply(picker.togglePersistent(model)) },
        )
        RuntimeChoice(state.runtimeMode, enabled = !state.submitting) { flow.controller.setRuntimeMode(state.requestId, it) }
    }
}

/** RN NewTaskModelPickerRouteScreen: lane A3's model list; a pick returns to the settings sheet. */
@Composable
fun NewTaskModelPickerScreen(flow: NewTaskFlow) {
    val navigator = LocalGoatNavigator.current
    val colors = GoatTheme.colors
    val context = LocalContext.current
    val state = settingsDraft(flow) ?: return
    val selection = state.resolveEffectiveSelection(state.project) ?: return
    var picker by remember(state.requestId) {
        mutableStateOf(ModelPickerState.open(selection, ModelPickerFavoritesStore.load(context)).openModelList())
    }
    Column(Modifier.fillMaxSize().background(colors.card).statusBarsPadding().navigationBarsPadding()) {
        PickerModelStage(
            models = state.availableModels,
            picker = picker,
            onSelectTab = { picker = picker.selectTab(it) },
            onQueryChange = { picker = picker.updateQuery(it) },
            onBack = { navigator.goBack() },
            onChoose = { option ->
                flow.controller.setSelection(state.requestId, picker.chooseModel(option).draft)
                navigator.goBack()
            },
            onToggleFavorite = { modelId ->
                picker = picker.toggleFavorite(modelId)
                ModelPickerFavoritesStore.save(context, picker.favoriteModelIds)
            },
            modifier = Modifier.weight(1f),
            listModifier = Modifier.weight(1f),
        )
    }
}

/** RN ThreadSettingsFooter's Runtime dropdown (ThreadSettingsControls.tsx:255-271, 459-475). */
@Composable
private fun RuntimeChoice(current: NewTaskRuntimeMode, enabled: Boolean, onChoose: (NewTaskRuntimeMode) -> Unit) {
    val colors = GoatTheme.colors
    var open by remember { mutableStateOf(false) }
    Box(Modifier.padding(horizontal = 16.dp).padding(bottom = 16.dp)) {
        Row(
            modifier = Modifier
                .heightIn(min = 44.dp)
                .semantics(mergeDescendants = true) { contentDescription = "Runtime, " + current.label }
                .clickable(enabled = enabled, role = Role.Button) { open = true }
                .padding(horizontal = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Icon(Icons.Outlined.Shield, contentDescription = null, tint = colors.foregroundMuted, modifier = Modifier.size(14.dp))
            Text(current.label, style = MaterialTheme.typography.bodyMedium, color = if (enabled) colors.foreground else colors.foregroundTertiary)
        }
        GoatMenu(
            expanded = open,
            onDismissRequest = { open = false },
            title = "Runtime",
            items = NewTaskRuntimeMode.entries.map { mode ->
                GoatMenuAction(id = "runtime:" + mode.wire, title = mode.label, subtitle = mode.description, selected = mode == current, onClick = { onChoose(mode) })
            },
        )
    }
}
