package si.goat.mobile.features.threads.detail

import androidx.compose.ui.graphics.Color
import java.util.Locale
import kotlin.math.roundToInt
import si.goat.mobile.designsystem.theme.GoatColorTokens
import si.goat.mobile.features.threads.ComposerModelOption
import si.goat.mobile.features.threads.ComposerModelTrait
import si.goat.mobile.features.threads.ComposerOptionValue
import si.goat.mobile.features.threads.ComposerProviderSourceResolver
import si.goat.mobile.features.threads.ComposerRuntimeMode
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.threads.isDefaultProviderInstance
import si.goat.mobile.features.threads.providerDriverLabel
import si.goat.mobile.features.threads.providerTabKey

/** Identical model slugs on separate signed-in accounts remain distinct selections. */
internal fun ComposerModelOption.matchesSelection(selection: ComposerSelection): Boolean =
    id == selection.modelId && providerInstanceId == selection.providerInstanceId

/** The two stages of the Option A one-sheet picker (DESIGN.md §5.1, PHIL-07). */
internal enum class ModelPickerStage {
    /** Stage 1: centered effort title, model switcher, grooved effort rail, and hairline footer. */
    EFFORT,

    /** Stage 2: provider dock, unified search+model card, filter menu, and pinned effort footer. */
    MODELS,
}

/**
 * One tab of the Stage 2 horizontal provider dock: Favorites (`★`) followed by one tab per provider. [Provider.key] is what its
 * accounts share ([ComposerModelOption.providerTabKey]); [Provider.name] is only what it is called.
 */
internal sealed interface ModelPickerProviderTab {
    data object Favorites : ModelPickerProviderTab
    data class Provider(val key: String, val name: String = key) : ModelPickerProviderTab
}

/** One provider group of the Stage 2 model list. */
internal data class ModelPickerGroup(
    val provider: String,
    val models: List<ComposerModelOption>,
)

/** How a Stage 2 model row marks its choice: the selected fill only, never a checkmark (PHIL-01). */
internal data class ModelRowMarking(
    val selectedFill: Boolean,
    val trailingCheckmark: Boolean,
    val border: Boolean,
)

/** Fill and ink of a Stage 2 model row. The selected row uses the full-bodied ink fill (PHIL-03). */
internal data class ModelRowColors(
    val container: Color,
    val content: Color,
    val secondaryContent: Color,
)

internal fun modelRowColors(marking: ModelRowMarking, colors: GoatColorTokens): ModelRowColors =
    if (marking.selectedFill) {
        ModelRowColors(container = colors.primary, content = colors.onPrimary, secondaryContent = colors.onPrimary)
    } else {
        ModelRowColors(container = Color.Transparent, content = colors.foreground, secondaryContent = colors.foregroundMuted)
    }

/** Where a model advertises Persistent: as a mode, as an effort, or not at all. */
internal enum class PersistenceSource { NONE, MODE, EFFORT }

/** One row of the Stage 1 options menu. */
internal data class PickerOptionEntry(
    val label: String,
    val persistent: Boolean,
)

/** Names this state compares and returns. The views draw them in the phone's language (ModelPickerControls.kt). */
internal const val PERSISTENT = "Persistent"
internal const val NO_REASONING = "Reasoning"
private const val STANDARD_REASONING = "Standard"

/**
 * Pure state of the one-sheet picker.
 *
 * The sheet edits [draft] and commits it once when it closes ([committedSelection]), because
 * committing a selection closes the sheet. Back on Stage 2 folds to Stage 1 ([back]).
 */
internal data class ModelPickerState(
    val original: ComposerSelection,
    val draft: ComposerSelection,
    val stage: ModelPickerStage = ModelPickerStage.EFFORT,
    val query: String = "",
    /** The dock tab chosen in Stage 2; null follows the current model's provider. */
    val chosenTab: ModelPickerProviderTab? = null,
    /** The account picked in a tab since Stage 2 opened, by [ModelPickerProviderTab.Provider.key]. */
    val chosenAccounts: Map<String, String> = emptyMap(),
    /** The upstream `providerSources` id picked in a multi-source provider tab, by `providerInstanceKey`. */
    val chosenProviderSources: Map<String, String> = emptyMap(),
    val favoriteModelIds: Set<String> = emptySet(),
    val showLegacy: Boolean = false,
    val manageHidden: Boolean = false,
    val hiddenModelIds: Set<String> = emptySet(),
    val unhiddenModelIds: Set<String> = emptySet(),
) {
    fun openModelList(): ModelPickerState =
        copy(stage = ModelPickerStage.MODELS, query = "", chosenTab = null, chosenAccounts = emptyMap())

    fun selectTab(tab: ModelPickerProviderTab): ModelPickerState = copy(chosenTab = tab, query = "")

    /** Lists the models of [account] in its provider's tab. It only looks: the selection changes when a model is picked. */
    fun selectAccount(account: ComposerModelOption): ModelPickerState = copy(
        chosenTab = ModelPickerProviderTab.Provider(account.providerTabKey, account.provider),
        chosenAccounts = chosenAccounts + (account.providerTabKey to account.providerInstanceKey),
        query = "",
    )

    fun isFavorite(modelId: String): Boolean = modelId in favoriteModelIds

    fun isFavorite(option: ComposerModelOption): Boolean {
        if (option.selectionKey in favoriteModelIds || option.id in favoriteModelIds) return true
        if (option.providerInstanceId.isNullOrBlank()) {
            val providerSlug = option.provider.trim().lowercase(Locale.US)
            if (providerSlug.isNotEmpty() && "$providerSlug::${option.id}" in favoriteModelIds) return true
        }
        return false
    }

    fun toggleFavorite(option: ComposerModelOption): ModelPickerState {
        val providerSlug = option.providerInstanceId?.trim()?.takeIf { it.isNotEmpty() }
            ?: option.provider.trim().lowercase(Locale.US)
        val canonicalKey = if (providerSlug.isNotEmpty()) "$providerSlug::${option.id}" else option.selectionKey
        val currentlyFav = isFavorite(option)
        return copy(
            favoriteModelIds = if (currentlyFav) {
                favoriteModelIds - option.selectionKey - option.id - canonicalKey
            } else {
                favoriteModelIds + canonicalKey
            },
        )
    }

    fun toggleFavorite(modelId: String): ModelPickerState {
        val bareId = modelId.substringAfter("::", "").takeIf { modelId.contains("::") && it.isNotEmpty() }
        val currentlyFav = modelId in favoriteModelIds || (bareId != null && bareId in favoriteModelIds)
        return copy(
            favoriteModelIds = if (currentlyFav) {
                if (bareId != null) favoriteModelIds - modelId - bareId else favoriteModelIds - modelId
            } else {
                favoriteModelIds + modelId
            },
        )
    }

    fun isHidden(option: ComposerModelOption): Boolean = when {
        option.selectionKey in unhiddenModelIds || option.id in unhiddenModelIds -> false
        option.selectionKey in hiddenModelIds || option.id in hiddenModelIds -> true
        else -> option.isHidden
    }

    fun toggleHidden(option: ComposerModelOption): ModelPickerState {
        val key = option.selectionKey
        return if (isHidden(option)) {
            copy(
                hiddenModelIds = hiddenModelIds - key - option.id,
                unhiddenModelIds = if (option.isHidden) unhiddenModelIds + key else unhiddenModelIds,
            )
        } else {
            copy(
                hiddenModelIds = hiddenModelIds + key,
                unhiddenModelIds = unhiddenModelIds - key - option.id,
            )
        }
    }

    fun toggleHidden(modelId: String): ModelPickerState = copy(
        hiddenModelIds = if (modelId in hiddenModelIds) hiddenModelIds - modelId else hiddenModelIds + modelId,
        unhiddenModelIds = unhiddenModelIds - modelId,
    )

    fun toggleShowLegacy(): ModelPickerState = copy(showLegacy = !showLegacy)

    fun toggleManageHidden(): ModelPickerState = copy(manageHidden = !manageHidden)

    fun hasActiveFilters(): Boolean = showLegacy || manageHidden

    fun hasLegacyModels(models: List<ComposerModelOption>): Boolean = models.any { it.isLegacy }

    fun activeTab(models: List<ComposerModelOption>): ModelPickerProviderTab {
        val tabs = providerTabs(models)
        when (val current = chosenTab) {
            ModelPickerProviderTab.Favorites -> return current
            is ModelPickerProviderTab.Provider -> tabs.firstOrNull { it.key == current.key }?.let { return it }
            null -> Unit
        }
        val selectedKey = draftAccount(models)?.providerTabKey
        return tabs.firstOrNull { it.key == selectedKey } ?: tabs.firstOrNull() ?: ModelPickerProviderTab.Favorites
    }

    internal fun draftProviderInstanceKey(models: List<ComposerModelOption>): String? = draftAccount(models)?.providerInstanceKey

    /** The account the draft sends with. It comes before resolve(), which may answer with a sibling that lists the same model. */
    private fun draftAccount(models: List<ComposerModelOption>): ComposerModelOption? {
        val id = draft.providerInstanceId?.trim()
        return models.firstOrNull { it.providerInstanceKey == id } ?: ComposerModelOption.resolve(
            models = models,
            modelId = draft.modelId,
            providerInstanceId = draft.providerInstanceId,
        )
    }

    /**
     * The account whose models the tab [tabKey] lists: the one picked in the menu, else the draft's, else the provider's first
     * account. An account that cannot run any model comes last, because nothing in its list could be picked.
     */
    fun activeAccount(models: List<ComposerModelOption>, tabKey: String): ComposerModelOption? {
        val accounts = tabAccounts(models, tabKey)
        fun listed(key: String?) = accounts.firstOrNull { it.providerInstanceKey == key }
        listed(chosenAccounts[tabKey])?.let { return it }
        listed(draftAccount(models)?.providerInstanceKey)?.let { return it }
        val usable = accounts.filter { account -> models.any { it.providerInstanceKey == account.providerInstanceKey && !it.isUnavailable } }
        return usable.firstOrNull { isDefaultProviderInstance(it.providerDriver.orEmpty(), it.providerInstanceKey) }
            ?: usable.firstOrNull() ?: accounts.firstOrNull()
    }

    /** Rows of the active Stage 2 dock tab: the models of its active account, or favorites (all models while searching). */
    fun visibleModels(models: List<ComposerModelOption>): List<ComposerModelOption> {
        val needle = query.trim()
        val searching = needle.isNotEmpty()
        val tab = activeTab(models)
        val revealLegacy = manageHidden || showLegacy || searching || (tab == ModelPickerProviderTab.Favorites && !searching)
        val scoped = when (tab) {
            ModelPickerProviderTab.Favorites -> if (needle.isEmpty()) models.filter { isFavorite(it) } else models
            is ModelPickerProviderTab.Provider -> {
                val accountKey = activeAccount(models, tab.key)?.providerInstanceKey
                val providerScoped = models.filter { it.providerInstanceKey == accountKey }
                if (needle.isEmpty() && accountKey != null) filterByActiveProviderSource(models, providerScoped, accountKey) else providerScoped
            }
        }
        val visibilityFiltered = scoped.filter { option ->
            val selected = rowMarking(option, draft).selectedFill
            val hidden = isHidden(option)
            val favorited = isFavorite(option)
            (!option.isLegacy || revealLegacy || selected || favorited) && (!hidden || manageHidden || selected)
        }
        val matched = if (needle.isEmpty()) {
            visibilityFiltered
        } else {
            visibilityFiltered.filter { option ->
                option.label.contains(needle, ignoreCase = true) ||
                    option.provider.contains(needle, ignoreCase = true) ||
                    option.id.contains(needle, ignoreCase = true) ||
                    option.subtitle?.contains(needle, ignoreCase = true) == true
            }
        }
        if (tab == ModelPickerProviderTab.Favorites) return matched
        // Float starred models to the top while preserving catalog order within each group (iOS ComposerPickerState.favoritesFirst).
        val starred = matched.filter { isFavorite(it) }
        if (starred.isEmpty() || starred.size == matched.size) return matched
        return starred + matched.filterNot { isFavorite(it) }
    }

    fun searchPlaceholder(models: List<ComposerModelOption>): String = when (val tab = activeTab(models)) {
        is ModelPickerProviderTab.Provider -> {
            // The search covers one account, so with several it names that account.
            val account = activeAccount(models, tab.key).takeIf { it?.providerHasSiblings == true || tabAccounts(models, tab.key).size > 1 }
            "Search ${account?.provider ?: tab.name} models"
        }
        ModelPickerProviderTab.Favorites -> "Search all models"
    }

    fun emptyStateText(models: List<ComposerModelOption>): String {
        val needle = query.trim()
        return when {
            activeTab(models) == ModelPickerProviderTab.Favorites && needle.isEmpty() -> "No favorite models"
            needle.isNotEmpty() -> "No matching models"
            else -> "No available models"
        }
    }

    /** Effective effort step shown by both the heading and the effort rail when [draft.effort] is empty or absent from [model]. */
    fun displayedEffort(model: ComposerModelOption?): String = displayedEffort(draft, model)

    /** Header effort title matching RN `effortTitle` (ThreadSettingsControls.tsx:128-135). */
    fun effortTitle(model: ComposerModelOption?): String {
        if (isPersistent(draft)) return PERSISTENT
        val displayed = displayedEffort(model)
        if (displayed.isNotEmpty()) return displayed
        return if (model != null || draft.modelLabel.isNotBlank()) STANDARD_REASONING else NO_REASONING
    }

    fun isDefaultEffort(model: ComposerModelOption?): Boolean {
        if (model == null || isPersistent(draft)) return false
        val current = displayedEffort(model).takeIf { it.isNotEmpty() } ?: return false
        // OpenCode has a level that is itself called Default.
        if (current.equals("Default", ignoreCase = true)) return false
        return model.defaultEffort != null && current.equals(model.defaultEffort, ignoreCase = true)
    }

    /** Picking a model returns to Stage 1 and keeps the effort and mode when the model has them. */
    fun chooseModel(option: ComposerModelOption): ModelPickerState {
        if (option.isUnavailable || isSourceUnavailable(option)) return this
        val steps = effortSteps(option)
        val matchedSource = ComposerProviderSourceResolver.sourceForModel(option, option.providerSources)
        val nextSources = if (matchedSource != null && matchedSource.available) {
            chosenProviderSources + (option.providerInstanceKey to matchedSource.id)
        } else {
            chosenProviderSources
        }
        return copy(
            draft = draft.copy(
                modelId = option.id,
                modelLabel = option.label,
                providerInstanceId = option.providerInstanceId,
                effort = option.efforts.firstOrNull { it.equals(draft.effort, ignoreCase = true) }
                    ?: steps.firstOrNull { it.equals(option.defaultEffort, ignoreCase = true) }
                    ?: steps.firstOrNull { it.equals("High", ignoreCase = true) }
                    ?: steps.firstOrNull()
                    ?: "",
                mode = option.modes.firstOrNull { it == draft.mode }
                    ?: defaultMode(option)
                    ?: draft.mode,
            ),
            chosenProviderSources = nextSources,
            stage = ModelPickerStage.EFFORT,
            query = "",
        )
    }

    /** An ordinary effort step also leaves Persistent, whichever field carried it. */
    fun chooseEffort(effort: String, model: ComposerModelOption?): ModelPickerState {
        val mode = if (ComposerModeSemantics.isPersistent(draft.mode)) {
            defaultMode(model) ?: draft.mode
        } else {
            draft.mode
        }
        val nextOptions = if (!ComposerModeSemantics.isPersistent(effort) &&
            (draft.optionSelections["persistenceMode"] as? ComposerOptionValue.Flag)?.value == true
        ) {
            LinkedHashMap(draft.optionSelections).apply {
                this["persistenceMode"] = ComposerOptionValue.Flag(false)
            }
        } else {
            draft.optionSelections
        }
        return copy(draft = draft.copy(effort = effort, mode = mode, optionSelections = nextOptions))
    }

    fun chooseMode(mode: String): ModelPickerState {
        val nextOptions = LinkedHashMap(draft.optionSelections)
        when (mode.trim().lowercase(Locale.US)) {
            "fast", "ultrafast" -> nextOptions["fastMode"] = ComposerOptionValue.Flag(true)
            "standard" -> nextOptions["fastMode"] = ComposerOptionValue.Flag(false)
        }
        if (!ComposerModeSemantics.isPersistent(mode) &&
            (nextOptions["persistenceMode"] as? ComposerOptionValue.Flag)?.value == true
        ) {
            nextOptions["persistenceMode"] = ComposerOptionValue.Flag(false)
        }
        return copy(draft = draft.copy(mode = mode, optionSelections = nextOptions))
    }

    fun chooseRuntimeMode(runtimeMode: String): ModelPickerState {
        val canonical = ComposerRuntimeMode.canonicalLabel(runtimeMode) ?: return this
        return copy(draft = draft.copy(runtimeMode = canonical))
    }

    /** Sets one of the model's own options. Going back to an untouched default leaves nothing to send. */
    fun chooseTrait(trait: ComposerModelTrait, value: ComposerOptionValue): ModelPickerState {
        val next = if (trait.id !in original.optionSelections && value == trait.valueIn(emptyMap())) {
            draft.optionSelections - trait.id
        } else {
            draft.optionSelections + (trait.id to value)
        }
        return copy(draft = draft.copy(optionSelections = next))
    }

    /** For drawing only: a thread's mode reads "Code" while its speed is an option, so the menus show that speed as the mode. */
    fun forDisplay(model: ComposerModelOption?): ModelPickerState {
        val speeds = speedModes(model)
        if (speeds.isEmpty() || draft.mode in speeds || isPersistent(draft)) return this
        val speed = when (val chosen = SPEED_OPTION_IDS.firstNotNullOfOrNull(draft.optionSelections::get)) {
            is ComposerOptionValue.Flag -> speeds.firstOrNull { (ComposerModeSemantics.speedBolts(it) > 0) == chosen.value }
            is ComposerOptionValue.Text -> speeds.firstOrNull { it.equals(chosen.value, ignoreCase = true) }
            null -> speeds.first()
        } ?: return this
        return copy(draft = draft.copy(mode = speed))
    }

    /** Turns Persistent on or off in the field the model uses for it. */
    fun togglePersistent(model: ComposerModelOption?): ModelPickerState {
        val on = isPersistent(draft)
        val nextOptions = LinkedHashMap(draft.optionSelections).apply {
            this["persistenceMode"] = ComposerOptionValue.Flag(!on)
        }
        return when (persistenceSource(model)) {
            PersistenceSource.NONE -> this
            PersistenceSource.MODE -> copy(
                draft = draft.copy(
                    mode = if (on) defaultMode(model) ?: draft.mode else persistentLabel(model?.modes),
                    optionSelections = nextOptions,
                ),
            )
            PersistenceSource.EFFORT -> if (on) {
                val steps = effortSteps(model)
                copy(
                    draft = draft.copy(
                        effort = steps.firstOrNull { it.equals("High", ignoreCase = true) }
                            ?: steps.firstOrNull()
                            ?: draft.effort,
                        optionSelections = nextOptions,
                    ),
                )
            } else {
                copy(
                    draft = draft.copy(
                        effort = persistentLabel(model?.efforts),
                        optionSelections = nextOptions,
                    ),
                )
            }
        }
    }

    fun updateQuery(value: String): ModelPickerState = copy(query = value)

    /** Android Back: Stage 2 folds to Stage 1 (non-null); Stage 1 returns null and the sheet closes. */
    fun back(): ModelPickerState? = when (stage) {
        ModelPickerStage.MODELS -> copy(stage = ModelPickerStage.EFFORT, query = "")
        ModelPickerStage.EFFORT -> null
    }

    /** The selection to commit when the sheet closes, or null when nothing changed. */
    fun committedSelection(): ComposerSelection? = draft.takeIf { it != original }

    companion object {
        private val SPEED_OPTION_IDS = listOf("fastMode", "serviceTier", "speed")

        fun open(
            selection: ComposerSelection,
            favoriteModelIds: Set<String> = emptySet(),
            hiddenModelIds: Set<String> = emptySet(),
        ): ModelPickerState = ModelPickerState(
            original = selection,
            draft = selection,
            favoriteModelIds = favoriteModelIds,
            hiddenModelIds = hiddenModelIds,
        )

        /**
         * One tab per provider, in catalog first-seen order. A provider with several accounts goes by its own name, also while
         * only one of them lists models; with one account, by the name of that account.
         */
        private fun providerTabs(models: List<ComposerModelOption>): List<ModelPickerProviderTab.Provider> =
            models.groupBy { it.providerTabKey }.map { (key, options) ->
                val first = options.first()
                val shared = options.any { it.providerHasSiblings || it.providerInstanceKey != first.providerInstanceKey }
                ModelPickerProviderTab.Provider(key, first.providerDriver?.takeIf { shared }?.let(::providerDriverLabel) ?: first.provider)
            }

        /** The accounts with models in the tab [tabKey], one option each. */
        fun tabAccounts(models: List<ComposerModelOption>, tabKey: String): List<ComposerModelOption> =
            models.filter { it.providerTabKey == tabKey }.distinctBy { it.providerInstanceKey }

        /** Stage 2 horizontal provider dock tabs: Favorites first, then one tab per provider. */
        fun dockTabs(models: List<ComposerModelOption>): List<ModelPickerProviderTab> =
            listOf(ModelPickerProviderTab.Favorites) + providerTabs(models)

        /** Effort rail steps. Persistent is its own option (infinity), never a rail step. */
        fun effortSteps(model: ComposerModelOption?): List<String> =
            model?.efforts.orEmpty().filterNot { ComposerModeSemantics.isPersistent(it) }

        /** Effective effort step for both title and effort rail: explicit selection, else model default, else first step. */
        fun displayedEffort(draft: ComposerSelection, model: ComposerModelOption?): String {
            if (isPersistent(draft)) return ""
            val steps = effortSteps(model)
            if (steps.isEmpty()) return ""
            return steps.firstOrNull { it.equals(draft.effort, ignoreCase = true) }
                ?: steps.firstOrNull { it.equals(model?.defaultEffort, ignoreCase = true) }
                ?: steps.first()
        }

        /** The model's default mode: its first mode that is not Persistent. */
        fun defaultMode(model: ComposerModelOption?): String? =
            model?.modes?.firstOrNull { !ComposerModeSemantics.isPersistent(it) }

        fun persistenceSource(model: ComposerModelOption?): PersistenceSource = when {
            model == null -> PersistenceSource.NONE
            model.modes.any { ComposerModeSemantics.isPersistent(it) } -> PersistenceSource.MODE
            model.efforts.any { ComposerModeSemantics.isPersistent(it) } -> PersistenceSource.EFFORT
            else -> PersistenceSource.NONE
        }

        fun isPersistent(selection: ComposerSelection): Boolean =
            ComposerModeSemantics.isPersistent(selection.mode) ||
                ComposerModeSemantics.isPersistent(selection.effort) ||
                (selection.optionSelections["persistenceMode"] as? ComposerOptionValue.Flag)?.value == true

        private fun persistentLabel(values: List<String>?): String =
            values?.firstOrNull { ComposerModeSemantics.isPersistent(it) } ?: PERSISTENT

        /**
         * The modes a menu may list. Plan is off on every host (iOS `ComposerPlanMode.isEnabled`), and Code is what a thread
         * has anyway, so it shows only beside another mode.
         */
        private fun choosableModes(model: ComposerModelOption?): List<String> {
            val modes = model?.modes.orEmpty().filterNot { ComposerModeSemantics.isPersistent(it) || it.equals("Plan", ignoreCase = true) }
            val others = modes.filterNot { it.equals("Code", ignoreCase = true) }
            return if (others.isEmpty() || others.any { ComposerModeSemantics.speedBolts(it) > 0 }) others else modes
        }

        /** Options menu rows: the model's modes, then Persistent when the model offers it anywhere. */
        fun optionEntries(model: ComposerModelOption?): List<PickerOptionEntry> {
            val modes = choosableModes(model).map { PickerOptionEntry(label = it, persistent = false) }
            val persistent = if (persistenceSource(model) != PersistenceSource.NONE) {
                listOf(PickerOptionEntry(label = PERSISTENT, persistent = true))
            } else {
                emptyList()
            }
            return modes + persistent
        }

        /** Speed-only modes (Standard / Fast / Ultrafast) for the Speed corner / footer trigger. */
        fun speedModes(model: ComposerModelOption?): List<String> {
            val modes = choosableModes(model)
            return if (modes.any { ComposerModeSemantics.speedBolts(it) > 0 }) modes else emptyList()
        }

        /** Stage 2 groups by provider in catalog order, filtered by model or provider name. */
        fun groups(models: List<ComposerModelOption>, query: String): List<ModelPickerGroup> {
            val needle = query.trim()
            return models
                .filter { option ->
                    needle.isEmpty() ||
                        option.label.contains(needle, ignoreCase = true) ||
                        option.provider.contains(needle, ignoreCase = true) ||
                        option.id.contains(needle, ignoreCase = true)
                }
                .groupBy { it.providerInstanceKey }
                .map { (_, options) -> ModelPickerGroup(options.first().provider, options) }
        }

        fun rowMarking(option: ComposerModelOption, draft: ComposerSelection): ModelRowMarking {
            val idMatches = option.id == draft.modelId
            val draftProv = draft.providerInstanceId?.trim()?.takeIf { it.isNotEmpty() }
            val optProv = option.providerInstanceId?.trim()?.takeIf { it.isNotEmpty() }
            val providerMatches = when {
                draftProv != null && optProv != null -> optProv == draftProv
                draftProv != null && option.id.equals("default", ignoreCase = true) -> false
                else -> true
            }
            return ModelRowMarking(
                selectedFill = idMatches && providerMatches,
                trailingCheckmark = false,
                border = false,
            )
        }

        /** Stage 1 options row summary: null at the default (PHIL-02), else the chosen option. */
        fun optionsSummary(draft: ComposerSelection, model: ComposerModelOption?): String? {
            if (isPersistent(draft)) return PERSISTENT
            val mode = draft.mode.trim()
            val speed = ComposerModeSemantics.speedBolts(mode) > 0
            return if (!speed && ComposerModeSemantics.isSilentMode(mode, model)) null else mode
        }

        /**
         * Rail step under a horizontal pointer position: tap, drag start and drag share this mapping.
         * In right-to-left layouts the rail is mirrored (first step at the right), so [x] is measured
         * from the right edge.
         */
        fun effortIndexAt(x: Float, width: Float, count: Int, rtl: Boolean = false): Int {
            if (count <= 0 || width <= 0f) return -1
            val fromStart = if (rtl) width - x else x
            return ((fromStart / width) * count).toInt().coerceIn(0, count - 1)
        }

        /** Rail step for an accessibility progress value (TalkBack adjust, setProgress). */
        fun effortIndexForProgress(value: Float, count: Int): Int {
            if (count <= 0) return -1
            return value.roundToInt().coerceIn(0, count - 1)
        }
    }
}
