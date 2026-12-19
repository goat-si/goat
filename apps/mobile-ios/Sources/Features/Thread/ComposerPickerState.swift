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

    /// Traits implied by `ComposerModelOption` alone: every effort step when it reasons, nothing else.
    public static func inferred(from model: ComposerModelOption?) -> ComposerModelTraits {
        guard let model, model.supportsReasoningEffort else {
            return ComposerModelTraits(effortLevels: [])
        }
        return ComposerModelTraits(
            effortLevels: ReasoningEffortLevel.allCases,
            defaultEffort: ComposerConfiguration().effort
        )
    }
}

/// Favorites the configuration does not carry. Speed and Persistent live on `optionSelections`.
public struct ComposerPickerExtras: Sendable, Equatable, Hashable {
    public var favoriteModelIDs: Set<String>

    public init(favoriteModelIDs: Set<String> = []) {
        self.favoriteModelIDs = favoriteModelIDs
    }
}

/// One tab of the horizontal provider dock: `★` favorites, then one tab per provider.
public enum ComposerProviderTab: Hashable, Sendable {
    case favorites
    case provider(String)
}

/// Pure state of the two-stage composer picker. Views render it; tests drive it directly.
public struct ComposerPickerState: Sendable, Equatable {
    public let models: [ComposerModelOption]
    public let traitsByModelID: [String: ComposerModelTraits]
    public private(set) var stage: ComposerPickerStage
    public private(set) var config: ComposerConfiguration
    public private(set) var extras: ComposerPickerExtras
    public var searchQuery: String
    /// The tab the person picked; `nil` follows the current model's provider.
    public fileprivate(set) var chosenTab: ComposerProviderTab?

    public init(
        models: [ComposerModelOption],
        config: ComposerConfiguration,
        traits: [String: ComposerModelTraits] = [:],
        extras: ComposerPickerExtras = ComposerPickerExtras(),
        stage: ComposerPickerStage = .effort
    ) {
        self.models = models
        self.traitsByModelID = traits
        self.config = config
        self.extras = extras
        self.stage = stage
        self.searchQuery = ""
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
        models.first { $0.id == config.modelID }
    }

    public func traits(for model: ComposerModelOption?) -> ComposerModelTraits {
        guard let model else { return ComposerModelTraits(effortLevels: []) }
        return traitsByModelID[model.id] ?? ComposerModelTraits.inferred(from: model)
    }

    public var activeTraits: ComposerModelTraits {
        traits(for: selectedModel)
    }

    /// Provider labels in first-seen order.
    public var providers: [String] {
        var seen = Set<String>()
        return models.compactMap { seen.insert($0.providerLabel).inserted ? $0.providerLabel : nil }
    }

    public var dockTabs: [ComposerProviderTab] {
        [.favorites] + providers.map { .provider($0) }
    }

    public var activeTab: ComposerProviderTab {
        if let chosenTab { return chosenTab }
        if let provider = selectedModel?.providerLabel ?? providers.first { return .provider(provider) }
        return .favorites
    }

    public mutating func selectTab(_ tab: ComposerProviderTab) {
        searchQuery = ""
        chosenTab = tab
    }

    private var trimmedQuery: String {
        searchQuery.trimmingCharacters(in: .whitespacesAndNewlines)
    }

    /// Rows of the open tab: one provider's models, or favorites (every model while searching).
    public var visibleModels: [ComposerModelOption] {
        let query = trimmedQuery
        let scoped: [ComposerModelOption]
        switch activeTab {
        case .favorites:
            scoped = query.isEmpty ? models.filter { extras.favoriteModelIDs.contains($0.id) } : models
        case .provider(let provider):
            scoped = models.filter { $0.providerLabel == provider }
        }
        guard !query.isEmpty else { return scoped }
        return scoped.filter {
            $0.displayName.localizedCaseInsensitiveContains(query)
                || $0.providerLabel.localizedCaseInsensitiveContains(query)
                || $0.id.localizedCaseInsensitiveContains(query)
        }
    }

    public var emptyStateText: String {
        if activeTab == .favorites && trimmedQuery.isEmpty { return "No favorite models" }
        if !trimmedQuery.isEmpty { return "No matching models" }
        return "No available models"
    }

    public var searchPlaceholder: String {
        if case .provider(let provider) = activeTab { return "Search \(provider) models" }
        return "Search all models"
    }

    /// A chosen row is marked once, by its selected fill (`PHIL-01`).
    public func isSelected(_ model: ComposerModelOption) -> Bool {
        model.id == config.modelID
    }

    public func isFavorite(_ model: ComposerModelOption) -> Bool {
        extras.favoriteModelIDs.contains(model.id)
    }

    public func isDefaultModel(_ model: ComposerModelOption) -> Bool {
        traits(for: model).isDefault
    }

    public mutating func toggleFavorite(modelID: String) {
        if extras.favoriteModelIDs.contains(modelID) {
            extras.favoriteModelIDs.remove(modelID)
        } else {
            extras.favoriteModelIDs.insert(modelID)
        }
    }

    /// Applies a model and keeps effort, speed and Persistent inside what the new model offers.
    public mutating func selectModel(id: String) {
        guard let model = models.first(where: { $0.id == id }) else { return }
        config.modelID = model.id
        config.modelLabel = model.displayName
        let next = traits(for: model)
        if !next.effortLevels.isEmpty, !next.effortLevels.contains(config.effort) {
            config.effort = next.defaultEffort.flatMap { next.effortLevels.contains($0) ? $0 : nil }
                ?? next.effortLevels[next.effortLevels.count - 1]
        }
        config.runtimeMode = ComposerRuntimeOptions.displayed(
            current: config.runtimeMode,
            choices: ComposerRuntimeOptions.choices(for: model),
            canUpdate: true
        )
        if !ComposerProviderOptions.showsInteractionMode(for: model) {
            config.interactionMode = .build
        }
        config.optionSelections = ComposerProviderOptions.selections(validOn: model, from: config.optionSelections)
    }

    // MARK: Effort

    public var isEffortAvailable: Bool {
        !activeTraits.effortLevels.isEmpty
    }

    /// The stops the slider draws: the model's steps, or every step dimmed in place when it has none (`PHIL-04`).
    public var sliderSteps: [ReasoningEffortLevel] {
        isEffortAvailable ? activeTraits.effortLevels : ReasoningEffortLevel.allCases
    }

    /// The stop the thumb sits on. An effort the model does not offer shows on the model's default step (else its
    /// top step) without changing the saved value, so the slider and VoiceOver adjustment never go dead.
    public var sliderIndex: Int? {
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
        isEffortAvailable && !activeTraits.effortLevels.contains(config.effort)
    }

    /// Persistent keeps the chosen step but shows the slider quiet until the person picks a step again.
    public var isSliderDimmed: Bool { !isEffortAvailable || isPersistent }

    public var effortTitle: String {
        if isPersistent { return "Persistent" }
        guard let index = sliderIndex else { return "Standard" }
        return activeTraits.effortLevels[index].rawValue
    }

    public var showsDefaultTag: Bool {
        isEffortAvailable && !isPersistent && activeTraits.defaultEffort == config.effort
    }

    public var effortUnavailableNote: String? {
        guard !isEffortAvailable else { return nil }
        guard let selectedModel else { return "Choose a model to set its reasoning." }
        return "\(selectedModel.displayName) has no reasoning levels to choose from."
    }

    /// Commits a step. A commit while Persistent leaves Persistent, like the RN slider.
    public mutating func setEffort(_ level: ReasoningEffortLevel) {
        guard isEffortAvailable, activeTraits.effortLevels.contains(level) else { return }
        config.effort = level
        if showsPersistentButton && isPersistent {
            upsert(ProviderOptionSelection(id: "persistenceMode", value: .bool(false)))
        }
    }

    public mutating func setEffort(index: Int) {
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
        ComposerRuntimeOptions.displayed(current: config.runtimeMode, choices: runtimeChoices, canUpdate: true)
    }

    public var runtimeLabel: String {
        runtimeChoices.first { $0.mode == displayedRuntime }?.label ?? displayedRuntime.label
    }

    public mutating func setRuntime(_ mode: ComposerRuntimeMode) {
        guard runtimeChoices.contains(where: { $0.mode == mode }) else { return }
        config.runtimeMode = mode
    }

    public var showsInteractionMode: Bool {
        ComposerProviderOptions.showsInteractionMode(for: selectedModel)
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

/// One presentation of the picker.
///
/// The sheet can open while the thread is still loading, so the parent's configuration may arrive after the
/// sheet's state was created. Until the person edits something, `reconcile` follows the parent. A setting
/// change is returned immediately for apply-on-tap. Navigation, search and favorites are not settings.
public struct ComposerPickerSession: Sendable, Equatable {
    public private(set) var state: ComposerPickerState
    public private(set) var hasUserEdits: Bool = false

    public init(
        models: [ComposerModelOption],
        config: ComposerConfiguration,
        traits: [String: ComposerModelTraits] = [:],
        extras: ComposerPickerExtras = ComposerPickerExtras(),
        stage: ComposerPickerStage = .effort
    ) {
        self.state = ComposerPickerState(models: models, config: config, traits: traits, extras: extras, stage: stage)
    }

    /// Model, effort, runtime, speed, options and Persistent return the configuration to save now.
    @discardableResult
    public mutating func update(_ next: ComposerPickerState) -> ComposerConfiguration? {
        let changed = next.config != state.config
        if changed { hasUserEdits = true }
        state = next
        return changed ? state.config : nil
    }

    /// Follows new parent inputs (late load, host refresh, a failed write's rollback). Apply-on-tap makes the parent
    /// configuration the source of truth, so this follows it even after edits; stage, search, tab and favorites stay.
    public mutating func reconcile(
        models: [ComposerModelOption],
        config: ComposerConfiguration,
        traits: [String: ComposerModelTraits],
        extras: ComposerPickerExtras
    ) {
        var favorites = state.extras.favoriteModelIDs
        favorites.formUnion(extras.favoriteModelIDs)
        var merged = extras
        merged.favoriteModelIDs = favorites
        var next = ComposerPickerState(models: models, config: config, traits: traits, extras: merged, stage: state.stage)
        next.searchQuery = state.searchQuery
        if case .provider(let provider) = state.chosenTab, !next.providers.contains(provider) {
            next.chosenTab = nil
        } else {
            next.chosenTab = state.chosenTab
        }
        state = next
    }
}


/// Fixed sheet geometry: heights depend on the stage only, never on the model or its options (`PHIL-04`).
public enum ComposerPickerLayout {
    /// Stage 1 compact effort sheet height (header, slider with labels, note line, footer, home inset).
    public static let effortStageHeight: CGFloat = 300
    /// Sheet top corner radius (`DESIGN.md` section 10.2 Bottom Sheets).
    public static let sheetCornerRadius: CGFloat = 20
    /// Model list hero card radius (concentric with the 20pt sheet).
    public static let heroCardRadius: CGFloat = 20
    /// Corner trigger and icon button hit size.
    public static let cornerSlot: CGFloat = 44
}

/// The closed composer rail phrase: provider, name, speed bolts, and the effort word.
/// RN ComposerModelControl.tsx:48-59 and 154-197: infinity replaces the effort word only while persistent.
public struct ComposerRailPhrase: Sendable, Equatable {
    public let boltCount: Int
    public let providerLabel: String?
    public let modelLabel: String
    public let effortLabel: String?
    public let isPersistent: Bool

    public init(
        config: ComposerConfiguration,
        descriptors: [ProviderOptionDescriptor] = [],
        supportsEffort: Bool,
        providerLabel: String? = nil
    ) {
        let speed = ComposerSpeedMenuModel.derive(descriptors: descriptors, selections: config.optionSelections)
        self.boltCount = speed?.level.boltCount ?? 0
        self.providerLabel = providerLabel
        self.modelLabel = config.modelLabel
        let persistent = ComposerProviderOptions.isPersistent(descriptors: descriptors, selections: config.optionSelections)
        self.isPersistent = persistent
        if persistent {
            self.effortLabel = "∞"
        } else {
            self.effortLabel = supportsEffort ? config.effort.rawValue : nil
        }
    }

    public var accessibilityLabel: String {
        var parts = ["Model \(modelLabel)"]
        if isPersistent {
            parts.append("Persistent")
        } else if let effortLabel {
            parts.append("effort \(effortLabel)")
        }
        if boltCount == 1 { parts.append("Fast speed") }
        if boltCount >= 2 { parts.append("Ultrafast speed") }
        return parts.joined(separator: ", ")
    }
}

/// Snap geometry of the recessed effort slider (RN `ReasoningStepSlider`), shared by the view and tests.
public struct ComposerEffortSliderGeometry: Sendable, Equatable {
    public static let trackHeight: CGFloat = 34
    public static let thumbSize: CGFloat = 28
    /// Hairline rim plus a 1pt gap keeps the thumb inside the groove.
    public static let thumbInset: CGFloat = 3

    public let width: CGFloat
    public let stepCount: Int

    public init(width: CGFloat, stepCount: Int) {
        self.width = max(0, width)
        self.stepCount = max(0, stepCount)
    }

    public var travel: CGFloat {
        max(0, width - Self.thumbSize - Self.thumbInset * 2)
    }

    public func fraction(at index: Int) -> CGFloat {
        guard stepCount > 1 else { return stepCount == 1 ? 1 : 0 }
        return CGFloat(min(max(index, 0), stepCount - 1)) / CGFloat(stepCount - 1)
    }

    public func stopCenter(at index: Int) -> CGFloat {
        Self.thumbInset + Self.thumbSize / 2 + travel * fraction(at: index)
    }

    /// Ink fill width: wraps the thumb, and reaches the rim exactly at the top stop (`PHIL-03`).
    public func fillWidth(at index: Int) -> CGFloat {
        min(width, stopCenter(at: index) + Self.thumbSize / 2 + Self.thumbInset)
    }

    public func thumbLeading(at index: Int) -> CGFloat {
        stopCenter(at: index) - Self.thumbSize / 2
    }

    /// Whether a drag moved mostly vertically (a sheet swipe, not a slider drag), like RN's `failOffsetY([-14, 14])`.
    public static func isVerticalSwipe(_ translation: CGSize) -> Bool {
        abs(translation.height) > 14 && abs(translation.height) > abs(translation.width)
    }

    /// Nearest stop under `x`, or `nil` when the slider has no steps.
    public func index(atX x: CGFloat) -> Int? {
        guard stepCount > 0 else { return nil }
        guard travel > 0, stepCount > 1 else { return 0 }
        let raw = (x - Self.thumbInset - Self.thumbSize / 2) / travel * CGFloat(stepCount - 1)
        return min(stepCount - 1, max(0, Int(raw.rounded())))
    }
}
