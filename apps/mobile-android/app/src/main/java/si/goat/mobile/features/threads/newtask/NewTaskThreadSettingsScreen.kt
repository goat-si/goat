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
import si.goat.mobile.core.models.NewTaskProjectRef
import si.goat.mobile.core.models.NewTaskRuntimeMode
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.designsystem.components.GoatMenu
import si.goat.mobile.designsystem.components.GoatMenuAction
import si.goat.mobile.features.threads.detail.ModelPickerFavoritesStore
import si.goat.mobile.features.threads.detail.ModelPickerState
import si.goat.mobile.features.threads.detail.PickerEffortStage
import si.goat.mobile.features.threads.detail.PickerModelStage
import si.goat.mobile.features.threads.detail.matchesSelection
import si.goat.mobile.features.threads.detail.selectProviderSource
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.l10n.appCopy

/** Maps Option A picker runtime labels onto [NewTaskRuntimeMode] so Stage 1 & 2 footers stay in sync. */
internal fun pickerRuntimeModeToNewTaskRuntimeMode(label: String): NewTaskRuntimeMode = when (label.trim().lowercase()) {
    "full access", "full-access" -> NewTaskRuntimeMode.FULL_ACCESS
    "supervised", "approval-required", "read only", "read-only" -> NewTaskRuntimeMode.APPROVAL_REQUIRED
    "auto-accept edits", "auto-accept-edits" -> NewTaskRuntimeMode.AUTO_ACCEPT_EDITS
    "auto" -> NewTaskRuntimeMode.AUTO
    else -> NewTaskRuntimeMode.entries.firstOrNull {
        it.label.equals(label, ignoreCase = true) || it.wire.equals(label, ignoreCase = true)
    } ?: NewTaskRuntimeMode.DEFAULT
}

/** The draft below the settings routes and its state, or null when it is gone (RN goes back then). */
@Composable
private fun settingsDraft(flow: NewTaskFlow): NewTaskDraftState? {
    val navigator = LocalGoatNavigator.current
    val drafts by flow.store.all.collectAsStateWithLifecycle()
    val draft = navigator.draftBelowTop()
    val state = draft?.let { drafts[it.requestId] ?: flow.store.get(it.requestId) }
        ?.takeIf { it.shownSelection(draft.projectRef()) != null }
    LaunchedEffect(state == null) { if (state == null) navigator.goBack() }
    return state
}

/** The model the settings start from, also while the computer does not list it. */
private fun NewTaskDraftState.shownSelection(project: NewTaskProjectRef?) = resolveEffectiveSelection(project) ?: missingSelection(project)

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
    val baseSelection = state.shownSelection(state.project) ?: return
    val selection = baseSelection.copy(runtimeMode = state.runtimeMode.label)
    val model = si.goat.mobile.features.threads.ComposerModelOption.resolve(
        models = state.availableModels,
        modelId = selection.modelId,
        providerInstanceId = selection.providerInstanceId,
    )
    val picker = ModelPickerState.open(selection)
    fun apply(next: ModelPickerState) = flow.controller.setSelection(state.requestId, next.draft)
    Column(Modifier.fillMaxWidth().background(colors.card).navigationBarsPadding()) {
        PickerEffortStage(
            model = model,
            picker = picker.forDisplay(model),
            onOpenModels = { navigator.navigate(GoatRoute.NewTaskModelPicker) },
            onEffort = { apply(picker.withoutImpliedSpeed(picker.chooseEffort(it, model), model)) },
            onMode = { apply(picker.chooseSpeedMode(it)) },
            onRuntimeMode = { modeLabel ->
                apply(picker.chooseRuntimeMode(modeLabel))
                flow.controller.setRuntimeMode(state.requestId, pickerRuntimeModeToNewTaskRuntimeMode(modeLabel))
            },
            onTogglePersistent = { apply(picker.withoutImpliedSpeed(picker.togglePersistent(model), model)) },
            onTrait = { trait, value -> apply(picker.chooseTrait(trait, value)) },
        )
        RuntimeChoice(state.runtimeMode, enabled = !state.submitting) { mode ->
            flow.controller.setRuntimeMode(state.requestId, mode)
            apply(picker.chooseRuntimeMode(mode.label))
        }
    }
}

/** RN NewTaskModelPickerRouteScreen: lane A3's model list; a pick returns to the settings sheet. */
@Composable
fun NewTaskModelPickerScreen(flow: NewTaskFlow) {
    val navigator = LocalGoatNavigator.current
    val colors = GoatTheme.colors
    val context = LocalContext.current
    val state = settingsDraft(flow) ?: return
    val baseSelection = state.shownSelection(state.project) ?: return
    val selection = baseSelection.copy(runtimeMode = state.runtimeMode.label)
    var picker by remember(state.requestId) {
        mutableStateOf(
            ModelPickerState.open(
                selection = selection,
                favoriteModelIds = ModelPickerFavoritesStore.load(context),
                hiddenModelIds = ModelPickerFavoritesStore.loadHidden(context),
            ).openModelList(),
        )
    }
    val syncedFavorites by ModelPickerFavoritesStore.favoritesFlow.collectAsStateWithLifecycle()
    LaunchedEffect(syncedFavorites) {
        if (syncedFavorites != picker.favoriteModelIds) {
            picker = picker.copy(favoriteModelIds = syncedFavorites)
        }
    }
    val activeModel = si.goat.mobile.features.threads.ComposerModelOption.resolve(
        models = state.availableModels,
        modelId = picker.draft.modelId,
        providerInstanceId = picker.draft.providerInstanceId,
    ) ?: if (picker.draft.modelId.isBlank()) state.availableModels.firstOrNull() else null
    fun commitDraft(next: ModelPickerState) {
        picker = next
        flow.controller.setSelection(state.requestId, next.draft)
    }
    Column(Modifier.fillMaxSize().background(colors.card).statusBarsPadding().navigationBarsPadding()) {
        PickerModelStage(
            models = state.availableModels,
            picker = picker.forDisplay(activeModel),
            onSelectTab = { picker = picker.selectTab(it) },
            onSelectAccount = { picker = picker.selectAccount(it) },
            onSelectProviderSource = { key, source -> picker = picker.selectProviderSource(key, source) },
            onQueryChange = { picker = picker.updateQuery(it) },
            onBack = { navigator.goBack() },
            onChoose = { option ->
                commitDraft(picker.withoutImpliedSpeed(picker.chooseModel(option), option))
                navigator.goBack()
            },
            onEffort = { effort -> commitDraft(picker.withoutImpliedSpeed(picker.chooseEffort(effort, activeModel), activeModel)) },
            onMode = { mode -> commitDraft(picker.chooseSpeedMode(mode)) },
            onRuntimeMode = { modeLabel ->
                commitDraft(picker.chooseRuntimeMode(modeLabel))
                flow.controller.setRuntimeMode(state.requestId, pickerRuntimeModeToNewTaskRuntimeMode(modeLabel))
            },
            onTogglePersistent = { commitDraft(picker.withoutImpliedSpeed(picker.togglePersistent(activeModel), activeModel)) },
            onToggleShowLegacy = { picker = picker.toggleShowLegacy() },
            onToggleManageHidden = { picker = picker.toggleManageHidden() },
            onToggleHidden = { option ->
                val next = picker.toggleHidden(option)
                picker = next
                ModelPickerFavoritesStore.saveHidden(context, next.hiddenModelIds)
            },
            onToggleFavorite = { modelId ->
                picker = ModelPickerFavoritesStore.toggleAndSync(context, picker, state.availableModels, modelId)
            },
            modifier = Modifier.weight(1f),
            listModifier = Modifier.weight(1f),
        )
    }
}

/** RN ThreadSettingsFooter's Runtime dropdown (ThreadSettingsControls.tsx:255-271, 459-475). */
@Composable
private fun RuntimeChoice(current: NewTaskRuntimeMode, enabled: Boolean, onChoose: (NewTaskRuntimeMode) -> Unit) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    var open by remember { mutableStateOf(false) }
    Box(Modifier.padding(horizontal = 16.dp).padding(bottom = 16.dp)) {
        Row(
            modifier = Modifier
                .heightIn(min = 44.dp)
                .semantics(mergeDescendants = true) { contentDescription = tr("Runtime") + ", " + tr.phrase(current.label) }
                .clickable(enabled = enabled, role = Role.Button) { open = true }
                .padding(horizontal = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Icon(Icons.Outlined.Shield, contentDescription = null, tint = colors.foregroundMuted, modifier = Modifier.size(14.dp))
            Text(tr.phrase(current.label), style = MaterialTheme.typography.bodyMedium, color = if (enabled) colors.foreground else colors.foregroundTertiary)
        }
        GoatMenu(
            expanded = open,
            onDismissRequest = { open = false },
            title = tr("Runtime"),
            items = NewTaskRuntimeMode.entries.map { mode ->
                GoatMenuAction(id = "runtime:" + mode.wire, title = mode.label, subtitle = mode.description, selected = mode == current, onClick = { onChoose(mode) })
            },
        )
    }
}
