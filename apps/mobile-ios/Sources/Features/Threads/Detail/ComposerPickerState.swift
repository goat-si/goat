import CoreGraphics
import Foundation

/// The two stages of the one composer picker sheet (owner Option A, RN `#6356` `ThreadSettingsStages.tsx`).
public enum ComposerPickerStage: String, Sendable, Equatable {
    /// Stage 1: the compact effort sheet that opens by default.
    case effort
    /// Stage 2: the same sheet expanded upward into the model picker.
    case models
}

/// What a model offers in the picker. Models without explicit traits fall back to `inferred(from:)`.
public struct ComposerModelTraits: Sendable, Equatable, Hashable {
    /// Reasoning steps in ascending order; empty for models without reasoning levels.
    public var effortLevels: [ReasoningEffortLevel]
    /// The provider's default step (shown with a quiet `Default` tag).
    public var defaultEffort: ReasoningEffortLevel?
    /// Whether this model is the host's default model (quiet `Default` tag on its row).
    public var isDefault: Bool

    public init(
        effortLevels: [ReasoningEffortLevel],
        defaultEffort: ReasoningEffortLevel? = nil,
        isDefault: Bool = false
    ) {
        self.effortLevels = effortLevels
        self.defaultEffort = defaultEffort
        self.isDefault = isDefault
    }

    /// Traits implied by `ComposerModelOption`: descriptor-derived efforts whenever present, falling back to
    /// legacy effort steps only when a model has no explicit descriptors at all.
    public static func inferred(from model: ComposerModelOption?) -> ComposerModelTraits {
        guard let model else {
            return ComposerModelTraits(effortLevels: [])
        }
        if !model.capabilities.effortOptions.isEmpty || model.capabilities.hasExplicitOptionDescriptors {
            let derived = ComposerModelCapabilitiesResolver.effortLevels(
                from: model.capabilities, supportsReasoningFallback: false
            )
            return ComposerModelTraits(
                effortLevels: derived.levels,
                defaultEffort: derived.defaultEffort,
                isDefault: model.isDefault
            )
        }
        if !model.optionDescriptors.isEmpty {
            let extracted = ComposerModelCapabilitiesResolver.effortOptions(from: model.optionDescriptors)
            let caps = ComposerModelCapabilities(
                effortOptions: extracted.options,
                defaultEffortID: extracted.defaultID,
                hasExplicitOptionDescriptors: true
            )
            let derived = ComposerModelCapabilitiesResolver.effortLevels(
                from: caps, supportsReasoningFallback: false
            )
            return ComposerModelTraits(
                effortLevels: derived.levels,
                defaultEffort: derived.defaultEffort,
                isDefault: model.isDefault
            )
        }
        guard model.supportsReasoningEffort else {
            return ComposerModelTraits(effortLevels: [], isDefault: model.isDefault)
        }
        return ComposerModelTraits(
            effortLevels: ReasoningEffortLevel.allCases,
            defaultEffort: ComposerConfiguration().effort,
            isDefault: model.isDefault
        )
    }
}

/// Favorites and hidden overrides the configuration does not carry. Speed and Persistent live on `optionSelections`.
public struct ComposerPickerExtras: Sendable, Equatable, Hashable {
    public var favoriteModelIDs: Set<String>
    public var hiddenModelIDs: Set<String>
    /// Catalog-hidden models explicitly shown again by the person in "Manage hidden models".
    public var unhiddenModelIDs: Set<String>

    public init(
        favoriteModelIDs: Set<String> = [],
        hiddenModelIDs: Set<String> = [],
        unhiddenModelIDs: Set<String> = []
    ) {
        self.favoriteModelIDs = favoriteModelIDs
        self.hiddenModelIDs = hiddenModelIDs
        self.unhiddenModelIDs = unhiddenModelIDs
    }
}

/// What the picker lists: the `★` favorites, or the models of one provider account (`ComposerModelOption.providerKey`). The dock
/// shows one tab per provider, which stands for the account in use there (`dockTabs`).
public enum ComposerProviderTab: Hashable, Sendable {
    case favorites
    case provider(String)
}

/// Pure state of the two-stage composer picker. Views render it; tests drive it directly.
public struct ComposerPickerState: Sendable, Equatable {
    public let models: [ComposerModelOption]
    public let traitsByModelID: [String: ComposerModelTraits]
    public let canUpdateRuntime: Bool
    public let planModeEnabled: Bool
    public private(set) var stage: ComposerPickerStage
    public private(set) var config: ComposerConfiguration
    public private(set) var extras: ComposerPickerExtras
    public var searchQuery: String
    /// RN `ThreadSettingsModelStage.tsx:257-263`: model filter menu toggles.
    public var showLegacy: Bool
    public var manageHidden: Bool
    /// The tab the person picked; `nil` follows the current model's provider.
    public internal(set) var chosenTab: ComposerProviderTab?
    /// The account last opened or chosen of each provider (`ComposerProviderAccount.groupID`).
    var openedAccountIDs: [String: String] = [:]
    /// The upstream `providerSources` id last chosen for a multi-source provider (`providerKey`).
    var chosenProviderSourceIDs: [String: String] = [:]

    public init(
        models: [ComposerModelOption],
        config: ComposerConfiguration,
        traits: [String: ComposerModelTraits] = [:],
        extras: ComposerPickerExtras = ComposerPickerExtras(),
        stage: ComposerPickerStage = .effort,
        canUpdateRuntime: Bool = true,
        planModeEnabled: Bool = ComposerPlanMode.isEnabled,
        showLegacy: Bool = false,
        manageHidden: Bool = false
    ) {
        self.models = models
        self.traitsByModelID = traits
        self.canUpdateRuntime = canUpdateRuntime
        self.planModeEnabled = planModeEnabled
        self.config = config
        self.extras = extras
        self.stage = stage
        self.searchQuery = ""
        self.showLegacy = showLegacy
        self.manageHidden = manageHidden
        self.chosenTab = nil
    }

    // MARK: Stage

    /// Grows the sheet into the model picker on the current model's provider with an empty search.
    public mutating func expand() {
        searchQuery = ""
        chosenTab = nil
        stage = .models
    }

    /// Folds the picker back into the effort stage.
    public mutating func collapse() {
        stage = .effort
    }

    // MARK: Model & provider dock

    public var selectedModel: ComposerModelOption? {
        ComposerModelOption.resolve(
            in: models,
            modelID: config.modelID,
            providerInstanceID: config.providerInstanceID
        )
    }

    public func traits(for model: ComposerModelOption?) -> ComposerModelTraits {
        guard let model else { return ComposerModelTraits(effortLevels: []) }
        return traitsByModelID[model.selectionKey]
            ?? traitsByModelID[model.id]
            ?? ComposerModelTraits.inferred(from: model)
    }

    public var activeTraits: ComposerModelTraits {
        traits(for: selectedModel)
    }

    /// Keys of the accounts, in the order of the dock.
    public var providers: [String] { accounts.map(\.id) }

    public var activeTab: ComposerProviderTab {
        if let chosenTab { return chosenTab }
        if let provider = selectedModel?.providerKey ?? providers.first { return .provider(provider) }
        return .favorites
    }

    public mutating func selectTab(_ tab: ComposerProviderTab) {
        searchQuery = ""
        chosenTab = tab
        if let account = account(for: tab) { openedAccountIDs[account.groupID] = account.id }
    }

    private var trimmedQuery: String {
        searchQuery.trimmingCharacters(in: .whitespacesAndNewlines)
    }

    /// Whether any model in the catalog is legacy (`ThreadSettingsModelStage.tsx:258`).
    public var hasLegacyModels: Bool {
        models.contains(where: \.isLegacy)
    }

    /// Whether any filter menu toggle is active (`ThreadSettingsModelStage.tsx:263`).
    public var hasActiveModelFilter: Bool {
        (hasLegacyModels && showLegacy) || manageHidden
    }

    public func isHidden(_ model: ComposerModelOption) -> Bool {
        if extras.hiddenModelIDs.contains(model.id) { return true }
        if extras.unhiddenModelIDs.contains(model.id) { return false }
        return model.isHidden
    }

    /// RN `PickerModelRow` (`ThreadSettingsModelStage.tsx:151`): unavailable, hidden, or source-unavailable models cannot be picked.
    public func isInert(_ model: ComposerModelOption) -> Bool {
        model.isUnavailable || isHidden(model) || isSourceUnavailable(model)
    }

    /// Rows of the open tab: one provider's models, or favorites (every model while searching),
    /// respecting hidden/legacy filters and favorites-first ordering (RN `providerTabModels`, `visibleCatalogModels`).
    public var visibleModels: [ComposerModelOption] {
        let query = trimmedQuery
        let searching = !query.isEmpty
        let scoped: [ComposerModelOption]
        switch activeTab {
        case .favorites:
            let shown = Set(providers)
            let listed = models.filter { shown.contains($0.providerKey) && (searching || extras.favoriteModelIDs.contains($0.id)) }
            scoped = listed.enumerated().sorted {
                ($0.element.providerSortIndex ?? Int.max, $0.offset) < ($1.element.providerSortIndex ?? Int.max, $1.offset)
            }.map(\.element)
        case .provider(let provider):
            let providerScoped = models.filter { $0.providerKey == provider }
            scoped = searching ? providerScoped : visibleModelsForActiveProviderSource(providerScoped, providerKey: provider)
        }
        let includeLegacy = manageHidden || showLegacy || (activeTab == .favorites && !searching) || searching
        let filtered = scoped.filter { model in
            if !manageHidden && isHidden(model) && !isSelected(model) {
                return false
            }
            if !includeLegacy && model.isLegacy && !isSelected(model) && !isFavorite(model) {
                return false
            }
            guard searching else { return true }
            return model.displayName.localizedCaseInsensitiveContains(query)
                || (model.subtitle?.localizedCaseInsensitiveContains(query) ?? false)
                || model.providerLabel.localizedCaseInsensitiveContains(query)
                || (ProviderAccountIdentity.driverName(model.providerDriver)?.localizedCaseInsensitiveContains(query) ?? false)
                || (model.providerAccountLabel?.localizedCaseInsensitiveContains(query) ?? false)
                || model.id.localizedCaseInsensitiveContains(query)
        }
        // RN `favoritesFirst` (`thread-settings-sheet-state.ts:8-18`): starred models rise to the top.
        var favorites: [ComposerModelOption] = []
        var others: [ComposerModelOption] = []
        for model in filtered {
            if isFavorite(model) {
                favorites.append(model)
            } else {
                others.append(model)
            }
        }
        return favorites + others
    }

    public func emptyStateText(locale: Locale? = nil) -> String {
        // RN ThreadSettingsModelStage.tsx:36-44: no models at all says so on every tab.
        if !models.isEmpty, !trimmedQuery.isEmpty { return ComposerPickerL10n.noMatchingModels(locale) }
        if !models.isEmpty, activeTab == .favorites { return ComposerPickerL10n.noFavoriteModels(locale) }
        return ComposerPickerL10n.noModels(locale)
    }

    public func searchPlaceholder(locale: Locale? = nil) -> String {
        ComposerPickerL10n.search(account(for: activeTab)?.dockName, locale)
    }

    /// A chosen row is marked once, by its selected fill (`PHIL-01`).
    public func isSelected(_ model: ComposerModelOption) -> Bool {
        guard model.id == config.modelID else { return false }
        if let cfgProvider = config.providerInstanceID, !cfgProvider.isEmpty,
           let modelProvider = model.providerInstanceID, !modelProvider.isEmpty {
            return cfgProvider == modelProvider
        }
        return selectedModel?.selectionKey == model.selectionKey
    }

    public func isFavorite(_ model: ComposerModelOption) -> Bool {
        extras.favoriteModelIDs.contains(model.id)
    }

    public func isDefaultModel(_ model: ComposerModelOption) -> Bool {
        traits(for: model).isDefault || model.isDefault
    }

    public mutating func toggleFavorite(modelID: String) {
        if extras.favoriteModelIDs.contains(modelID) {
            extras.favoriteModelIDs.remove(modelID)
        } else {
            extras.favoriteModelIDs.insert(modelID)
        }
    }

    public mutating func toggleHidden(modelID: String) {
        let catalogHidden = models.first(where: { $0.id == modelID })?.isHidden ?? false
        let currentlyHidden: Bool
        if extras.hiddenModelIDs.contains(modelID) {
            currentlyHidden = true
        } else if extras.unhiddenModelIDs.contains(modelID) {
            currentlyHidden = false
        } else {
            currentlyHidden = catalogHidden
        }
        if currentlyHidden {
            extras.hiddenModelIDs.remove(modelID)
            if catalogHidden {
                extras.unhiddenModelIDs.insert(modelID)
            }
        } else {
            extras.unhiddenModelIDs.remove(modelID)
            if !catalogHidden {
                extras.hiddenModelIDs.insert(modelID)
            }
        }
    }

    /// Applies a model and keeps effort, speed and Persistent inside what the new model offers.
    public mutating func selectModel(id: String, providerInstanceID: String? = nil) {
        guard let model = ComposerModelOption.resolve(
            in: models,
            modelID: id,
            providerInstanceID: providerInstanceID
        ), !isInert(model) else { return }
        let hadReasoningSelection = config.optionSelections.contains(where: {
            LiveThreadEngineConfig.reasoningOptionIDs.contains($0.id.lowercased())
        })
        config.modelID = model.id
        config.modelLabel = model.displayName
        config.providerInstanceID = model.providerInstanceID
        rememberSelectedAccount()
        rememberProviderSource(for: model)
        config.optionSelections = ComposerProviderOptions.selections(validOn: model, from: config.optionSelections)
        let hasDescriptor = model.optionDescriptors.contains(where: ComposerProviderOptions.isReasoning)
        if !hasDescriptor {
            let next = traits(for: model)
            if !next.effortLevels.isEmpty {
                if !next.effortLevels.contains(config.effort) {
                    config.effort = next.defaultEffort.flatMap { next.effortLevels.contains($0) ? $0 : nil }
                        ?? next.effortLevels[next.effortLevels.count - 1]
                }
                if hadReasoningSelection {
                    syncLegacyReasoningOptionSelection(for: config.effort)
                }
            }
        }
        config.runtimeMode = ComposerRuntimeOptions.displayed(
            current: config.runtimeMode,
            choices: ComposerRuntimeOptions.choices(for: model),
            canUpdate: canUpdateRuntime
        )
        if !ComposerProviderOptions.showsInteractionMode(for: model, planModeEnabled: planModeEnabled) {
            config.interactionMode = .build
        }
    }

    // MARK: Effort

    /// Effort model derived from the selected model's `role == .reasoning` descriptor (and Ultracode), if present.
    public var effortModel: ComposerEffortModel? {
        ComposerEffortModel.derive(
            descriptors: selectedModel?.optionDescriptors ?? [],
            selections: config.optionSelections
        )
    }

    private var hasReasoningDescriptor: Bool {
        selectedModel?.optionDescriptors.contains(where: ComposerProviderOptions.isReasoning) == true
    }

    public var isEffortAvailable: Bool {
        !effortSteps.isEmpty
    }

    /// The model's selectable reasoning steps (from its reasoning descriptor, projected capabilities, or legacy traits).
    public var effortSteps: [ComposerEffortStep] {
        if let effortModel {
            return effortModel.steps
        }
        if hasReasoningDescriptor {
            return []
        }
        if let projected = selectedModel?.capabilities.effortOptions, !projected.isEmpty {
            return projected.map {
                ComposerEffortStep(id: $0.id, label: $0.label, isDefault: $0.isDefault)
            }
        }
        return activeTraits.effortLevels.map {
            ComposerEffortStep(
                id: $0.rawValue.lowercased(),
                label: $0.rawValue,
                isDefault: activeTraits.defaultEffort == $0
            )
        }
    }

    /// The stops the slider draws: the model's steps, or placeholder stops dimmed in place (`PHIL-04`).
    public var displayedSliderSteps: [ComposerEffortStep] {
        isEffortAvailable ? effortSteps : ComposerEffortStep.legacyPlaceholderSteps
    }

    /// The stops the slider draws: the model's steps, or every step dimmed in place when it has none (`PHIL-04`).
    public var sliderSteps: [ReasoningEffortLevel] {
        isEffortAvailable ? activeTraits.effortLevels : ReasoningEffortLevel.allCases
    }

    /// The stop the thumb sits on. An effort the model does not offer shows on the model's default step (else its
    /// top step) without changing the saved value, so the slider and VoiceOver adjustment never go dead.
    public var sliderIndex: Int? {
        if let effortModel {
            return effortModel.index
        }
        if hasReasoningDescriptor {
            return nil
        }
        if let projected = selectedModel?.capabilities.effortOptions, !projected.isEmpty {
            let steps = effortSteps
            if let exact = steps.firstIndex(where: { Self.effortLevel(matchingStep: $0) == config.effort }) {
                return exact
            }
            if let defID = selectedModel?.capabilities.defaultEffortID,
               let defIdx = steps.firstIndex(where: { $0.id.caseInsensitiveCompare(defID) == .orderedSame }) {
                return defIdx
            }
            if let defIdx = steps.firstIndex(where: \.isDefault) {
                return defIdx
            }
            return steps.count - 1
        }
        let steps = activeTraits.effortLevels
        guard !steps.isEmpty else { return nil }
        if let exact = steps.firstIndex(of: config.effort) { return exact }
        if let fallback = activeTraits.defaultEffort, let index = steps.firstIndex(of: fallback) { return index }
        return steps.count - 1
    }

    public var isSliderInteractive: Bool { isEffortAvailable }

    /// The saved effort is not one of the model's steps, so the thumb shows a fallback stop; committing that stop
    /// (even unchanged) saves it.
    public var isSliderOnFallback: Bool {
        if effortModel != nil || hasReasoningDescriptor { return false }
        return isEffortAvailable && !activeTraits.effortLevels.contains(config.effort)
    }

    /// Persistent keeps the chosen step but shows the slider quiet until the person picks a step again.
    public var isSliderDimmed: Bool { !isEffortAvailable || isPersistent }

    public var effortTitle: String {
        if isPersistent { return GoatL10n.sourceText("Persistent") }
        guard let index = sliderIndex, effortSteps.indices.contains(index) else { return GoatL10n.sourceText("Standard") }
        return ComposerPickerL10n.hostLabel(effortSteps[index].label)
    }

    public var showsDefaultTag: Bool {
        showsDefaultTag(previewIndex: nil)
    }

    public func showsDefaultTag(previewIndex: Int?) -> Bool {
        guard isEffortAvailable, !isPersistent else { return false }
        guard let index = previewIndex ?? sliderIndex,
              effortSteps.indices.contains(index) else { return false }
        return effortSteps[index].isDefault
    }

    public var effortUnavailableNote: String? {
        guard !isEffortAvailable else { return nil }
        guard let selectedModel else { return GoatL10n.sourceText("Choose a model to set its reasoning.") }
        return GoatL10n.sourceText("\(selectedModel.displayName) has no reasoning levels to choose from.")
    }

    /// Commits a step. A commit while Persistent leaves Persistent, like the RN slider.
    public mutating func setEffort(_ level: ReasoningEffortLevel) {
        if let effortModel {
            guard let index = effortModel.steps.firstIndex(where: {
                Self.effortLevel(matchingStep: $0) == level
            }) else { return }
            setEffort(index: index)
            return
        }
        guard isEffortAvailable, activeTraits.effortLevels.contains(level) else { return }
        config.effort = level
        syncLegacyReasoningOptionSelection(for: level)
        if showsPersistentButton && isPersistent {
            upsert(ProviderOptionSelection(id: "persistenceMode", value: .bool(false)))
        }
    }

    private mutating func syncLegacyReasoningOptionSelection(for level: ReasoningEffortLevel) {
        let existingID = config.optionSelections.first(where: {
            LiveThreadEngineConfig.reasoningOptionIDs.contains($0.id.lowercased())
        })?.id ?? "reasoningEffort"
        config.optionSelections.removeAll { LiveThreadEngineConfig.reasoningOptionIDs.contains($0.id.lowercased()) }
        config.optionSelections.append(
            ProviderOptionSelection(id: existingID, value: .string(level.rawValue.lowercased()))
        )
    }

    private static func effortLevel(matchingStep step: ComposerEffortStep) -> ReasoningEffortLevel? {
        for candidate in [step.id, step.label] {
            switch candidate.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() {
            case "low", "minimal": return .low
            case "medium", "med": return .medium
            case "high": return .high
            case "max", "xhigh", "__ultracode", "ultrabrowse", "extra high": return .max
            default: continue
            }
        }
        return nil
    }

    public mutating func setEffort(index: Int) {
        if let effortModel {
            let changes = effortModel.changes(forStepAt: index, selections: config.optionSelections)
            guard !changes.isEmpty else { return }
            for change in changes {
                upsert(change)
            }
            if effortModel.steps.indices.contains(index),
               let matched = Self.effortLevel(matchingStep: effortModel.steps[index]) {
                config.effort = matched
            }
            if showsPersistentButton && isPersistent {
                upsert(ProviderOptionSelection(id: "persistenceMode", value: .bool(false)))
            }
            return
        }
        guard !hasReasoningDescriptor else { return }
        if let projected = selectedModel?.capabilities.effortOptions, projected.indices.contains(index) {
            let step = ComposerEffortStep(id: projected[index].id, label: projected[index].label, isDefault: projected[index].isDefault)
            if let matched = Self.effortLevel(matchingStep: step) {
                config.effort = matched
            }
            let existingID = config.optionSelections.first(where: {
                LiveThreadEngineConfig.reasoningOptionIDs.contains($0.id.lowercased())
            })?.id ?? "reasoningEffort"
            config.optionSelections.removeAll { LiveThreadEngineConfig.reasoningOptionIDs.contains($0.id.lowercased()) }
            config.optionSelections.append(ProviderOptionSelection(id: existingID, value: .string(step.id)))
            if showsPersistentButton && isPersistent {
                upsert(ProviderOptionSelection(id: "persistenceMode", value: .bool(false)))
            }
            return
        }
        let steps = activeTraits.effortLevels
        guard steps.indices.contains(index) else { return }
        setEffort(steps[index])
    }

    // MARK: Speed, Persistent, runtime, options

    public var speedMenu: ComposerSpeedMenuModel? {
        ComposerSpeedMenuModel.derive(
            descriptors: selectedModel?.optionDescriptors ?? [],
            selections: config.optionSelections
        )
    }

    public var showsSpeedControl: Bool { speedMenu != nil }

    /// Standard when the model has no speed descriptor (`thread-settings-traits-model.ts:61-113`).
    public var speedLevel: ComposerSpeedTier { speedMenu?.level ?? .standard }

    public mutating func setSpeed(choiceID: String) {
        guard let change = speedMenu?.change(for: choiceID) else { return }
        upsert(change)
    }

    public var showsPersistentButton: Bool {
        ComposerProviderOptions.showsPersistence(selectedModel?.optionDescriptors ?? [])
    }

    public var isPersistent: Bool {
        ComposerProviderOptions.isPersistent(
            descriptors: selectedModel?.optionDescriptors ?? [],
            selections: config.optionSelections
        )
    }

    public mutating func togglePersistent() {
        guard showsPersistentButton else { return }
        upsert(ProviderOptionSelection(id: "persistenceMode", value: .bool(!isPersistent)))
    }

    public var runtimeChoices: [ComposerRuntimeOptions.Choice] {
        ComposerRuntimeOptions.choices(for: selectedModel)
    }

    public var displayedRuntime: ComposerRuntimeMode {
        ComposerRuntimeOptions.displayed(current: config.runtimeMode, choices: runtimeChoices, canUpdate: canUpdateRuntime)
    }

    public var runtimeLabel: String {
        runtimeChoices.first { $0.mode == displayedRuntime }?.label ?? displayedRuntime.label
    }

    public mutating func setRuntime(_ mode: ComposerRuntimeMode) {
        guard isRuntimeEditable, runtimeChoices.contains(where: { $0.mode == mode }) else { return }
        config.runtimeMode = mode
    }

    public var isRuntimeEditable: Bool {
        canUpdateRuntime && !runtimeChoices.isEmpty
    }

    public var showsReadOnlyRuntime: Bool {
        !isRuntimeEditable
    }

    public var showsInteractionMode: Bool {
        ComposerProviderOptions.showsInteractionMode(for: selectedModel, planModeEnabled: planModeEnabled)
    }

    public var showsFooterOptionsMenu: Bool {
        !extraDescriptors.isEmpty || showsInteractionMode
    }

    public var showsOptionsCornerMenu: Bool {
        showsFooterOptionsMenu || isRuntimeEditable || showsReadOnlyRuntime
    }

    public mutating func setInteractionMode(_ mode: ComposerInteractionMode) {
        guard showsInteractionMode else { return }
        config.interactionMode = mode
    }

    public var extraDescriptors: [ProviderOptionDescriptor] {
        ComposerProviderOptions.extraDescriptors(
            descriptors: selectedModel?.optionDescriptors ?? [],
            selections: config.optionSelections
        )
    }

    public var optionsSummary: String {
        ComposerProviderOptions.optionsSummary(descriptors: extraDescriptors, selections: config.optionSelections)
    }

    public var optionsFooterLabel: String {
        ComposerProviderOptions.footerLabel(for: optionsSummary)
    }

    /// One quiet dot while a non-default option or a non-default runtime is selected (`PHIL-02`).
    public var optionsDeviateFromDefault: Bool {
        !optionsSummary.isEmpty || config.runtimeMode != ComposerRuntimeMode.defaultMode
    }

    public mutating func setOption(id: String, value: ProviderOptionValue) {
        guard let descriptor = extraDescriptors.first(where: { $0.id == id }) else { return }
        switch (descriptor.kind, value) {
        case (.boolean, .bool):
            upsert(ProviderOptionSelection(id: id, value: value))
        case (.select(let options, _, let injected), .string(let raw)):
            guard options.contains(where: { $0.id == raw }), !injected.contains(raw) else { return }
            upsert(ProviderOptionSelection(id: id, value: value))
        default:
            return
        }
    }

    private mutating func upsert(_ selection: ProviderOptionSelection) {
        if let index = config.optionSelections.firstIndex(where: { $0.id == selection.id }) {
            config.optionSelections[index] = selection
        } else {
            config.optionSelections.append(selection)
        }
    }
}
