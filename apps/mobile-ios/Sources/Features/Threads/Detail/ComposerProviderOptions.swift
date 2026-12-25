import Foundation

/// One step along the reasoning effort slider (RN `EffortStep`, `thread-settings-traits-model.ts:22-26`).
public struct ComposerEffortStep: Identifiable, Sendable, Equatable, Hashable {
    /// Synthetic slider step id for Ultracode when folded into the slider (`ULTRACODE_STEP_ID`).
    public static let ultracodeID = "__ultracode"

    public let id: String
    public let label: String
    public let isDefault: Bool

    public init(id: String, label: String, isDefault: Bool = false) {
        self.id = id
        self.label = label
        self.isDefault = isDefault
    }

    public static let legacyPlaceholderSteps: [ComposerEffortStep] = ReasoningEffortLevel.allCases.map {
        ComposerEffortStep(id: $0.rawValue.lowercased(), label: $0.rawValue, isDefault: false)
    }
}

/// Reasoning effort model derived from a model's `role == .reasoning` descriptor plus optional Ultracode toggle.
/// RN `thread-settings-traits-model.ts:117-166` (`resolveEffortModel`, `effortStepChanges`).
public struct ComposerEffortModel: Sendable, Equatable {
    private static let persistentEffortID = "persistent"
    private static let ultracodeDescriptorID = "ultracode"
    private static let ultracodeEffortID = "xhigh"

    public let reasoning: ProviderOptionDescriptor
    public let steps: [ComposerEffortStep]
    public let index: Int
    public let ultracode: ProviderOptionDescriptor?

    public var currentStep: ComposerEffortStep? {
        steps.indices.contains(index) ? steps[index] : nil
    }

    public static func derive(
        descriptors: [ProviderOptionDescriptor],
        selections: [ProviderOptionSelection]
    ) -> ComposerEffortModel? {
        guard let reasoning = descriptors.first(where: isSelectableReasoning) else { return nil }
        let choices = ComposerProviderOptions.selectableChoices(reasoning).filter { $0.id != persistentEffortID }
        guard !choices.isEmpty else { return nil }
        let ultracode = descriptors.first { descriptor in
            guard descriptor.id == ultracodeDescriptorID, case .boolean = descriptor.kind else { return false }
            return true
        }
        var steps = choices.map {
            ComposerEffortStep(id: $0.id, label: $0.label, isDefault: $0.isDefault)
        }
        if let ultracode {
            steps.append(ComposerEffortStep(id: ComposerEffortStep.ultracodeID, label: ultracode.label, isDefault: false))
        }
        let selectedValue = ComposerProviderOptions.stringValue(of: reasoning, selections: selections)
        let ordinaryIndex: Int
        if let selected = choices.firstIndex(where: { $0.id == selectedValue }) {
            ordinaryIndex = selected
        } else if let defaultIndex = choices.firstIndex(where: { $0.isDefault }) {
            ordinaryIndex = defaultIndex
        } else {
            ordinaryIndex = 0
        }
        let ultracodeOn = ultracode.map { ComposerProviderOptions.boolValue(of: $0, selections: selections) } ?? false
        let resolvedIndex = ultracodeOn ? steps.count - 1 : ordinaryIndex
        return ComposerEffortModel(
            reasoning: reasoning,
            steps: steps,
            index: resolvedIndex,
            ultracode: ultracode
        )
    }

    /// Option changes produced when committing slider step `stepIndex` (RN `effortStepChanges`).
    public func changes(
        forStepAt stepIndex: Int,
        selections: [ProviderOptionSelection]
    ) -> [ProviderOptionSelection] {
        guard steps.indices.contains(stepIndex) else { return [] }
        let step = steps[stepIndex]
        if step.id == ComposerEffortStep.ultracodeID {
            var result: [ProviderOptionSelection] = []
            if case .select(let options, _, _) = reasoning.kind,
               options.contains(where: { $0.id == Self.ultracodeEffortID }) {
                result.append(ProviderOptionSelection(id: reasoning.id, value: .string(Self.ultracodeEffortID)))
            }
            result.append(ProviderOptionSelection(id: Self.ultracodeDescriptorID, value: .bool(true)))
            return result
        }
        var result = [ProviderOptionSelection(id: reasoning.id, value: .string(step.id))]
        if let ultracode, ComposerProviderOptions.boolValue(of: ultracode, selections: selections) {
            result.append(ProviderOptionSelection(id: Self.ultracodeDescriptorID, value: .bool(false)))
        }
        return result
    }

    private static func isSelectableReasoning(_ descriptor: ProviderOptionDescriptor) -> Bool {
        guard ComposerProviderOptions.isReasoning(descriptor),
              case .select(let options, _, _) = descriptor.kind else { return false }
        return options.count > 1
    }
}

/// Bolt count for a derived speed row.
/// RN `ThreadSettingsControls.tsx:139-152` (`bolt` / `bolt.fill` / two `bolt.fill`).
public enum ComposerSpeedTier: String, Sendable, Equatable, Hashable {
    case standard
    case fast
    case ultrafast

    public var boltCount: Int {
        switch self {
        case .standard: return 0
        case .fast: return 1
        case .ultrafast: return 2
        }
    }

    /// RN `thread-settings-traits-model.ts:54-58` `speedLevelForLabel`.
    public static func from(label: String) -> ComposerSpeedTier {
        if label == "Ultrafast" { return .ultrafast }
        if label == "Fast" { return .fast }
        return .standard
    }
}

/// Speed menu derived from provider descriptors.
/// RN `thread-settings-traits-model.ts:61-113` `resolveSpeedControl`.
public struct ComposerSpeedMenuModel: Sendable, Equatable {
    public struct Choice: Identifiable, Sendable, Equatable, Hashable {
        public let id: String
        public let label: String
        public let description: String?
        public let level: ComposerSpeedTier

        public init(id: String, label: String, description: String?, level: ComposerSpeedTier) {
            self.id = id
            self.label = label
            self.description = description
            self.level = level
        }
    }

    public enum Source: Sendable, Equatable {
        case select
        case boolean
    }

    public let descriptorID: String
    public let choices: [Choice]
    public let currentID: String
    public let level: ComposerSpeedTier
    public let source: Source

    public func change(for choiceID: String) -> ProviderOptionSelection? {
        guard choices.contains(where: { $0.id == choiceID }) else { return nil }
        switch source {
        case .select:
            return ProviderOptionSelection(id: descriptorID, value: .string(choiceID))
        case .boolean:
            switch choiceID {
            case "fast": return ProviderOptionSelection(id: descriptorID, value: .bool(true))
            case "standard": return ProviderOptionSelection(id: descriptorID, value: .bool(false))
            default: return nil
            }
        }
    }

    /// `serviceTier` whose choice label is exactly Fast or Ultrafast, else a `fastMode` boolean, else nothing.
    public static func derive(
        descriptors: [ProviderOptionDescriptor],
        selections: [ProviderOptionSelection]
    ) -> ComposerSpeedMenuModel? {
        if let tier = descriptors.first(where: isSpeedTier) {
            return tierMenu(tier, selections: selections)
        }
        if let fast = descriptors.first(where: isFastMode) {
            return fastMenu(fast, selections: selections)
        }
        return nil
    }

    private static func isSpeedTier(_ descriptor: ProviderOptionDescriptor) -> Bool {
        guard descriptor.id == "serviceTier", case .select(let options, _, _) = descriptor.kind else { return false }
        return options.contains { $0.label == "Fast" || $0.label == "Ultrafast" }
    }

    private static func isFastMode(_ descriptor: ProviderOptionDescriptor) -> Bool {
        descriptor.id == "fastMode" && {
            if case .boolean = descriptor.kind { return true }
            return false
        }()
    }

    private static func tierMenu(
        _ descriptor: ProviderOptionDescriptor,
        selections: [ProviderOptionSelection]
    ) -> ComposerSpeedMenuModel? {
        guard case .select(let options, _, _) = descriptor.kind else { return nil }
        let choices = options.map {
            Choice(id: $0.id, label: $0.label, description: $0.description, level: ComposerSpeedTier.from(label: $0.label))
        }
        guard let fallback = choices.first(where: { $0.level == .standard }) ?? choices.first else { return nil }
        let value = ComposerProviderOptions.stringValue(of: descriptor, selections: selections)
        let current = choices.first { $0.id == value } ?? fallback
        return ComposerSpeedMenuModel(
            descriptorID: descriptor.id,
            choices: choices,
            currentID: current.id,
            level: current.level,
            source: .select
        )
    }

    private static func fastMenu(
        _ descriptor: ProviderOptionDescriptor,
        selections: [ProviderOptionSelection]
    ) -> ComposerSpeedMenuModel {
        let choices = [
            Choice(id: "standard", label: "Standard", description: nil, level: .standard),
            Choice(id: "fast", label: "Fast", description: nil, level: .fast),
        ]
        let on = ComposerProviderOptions.boolValue(of: descriptor, selections: selections)
        return ComposerSpeedMenuModel(
            descriptorID: descriptor.id,
            choices: choices,
            currentID: on ? "fast" : "standard",
            level: on ? .fast : .standard,
            source: .boolean
        )
    }
}

/// Options menu, persistence, and the footer summary.
/// RN `thread-settings-traits-model.ts:168-201` and `ThreadSettingsControls.tsx:191-252`.
public enum ComposerProviderOptions {
    /// Reasoning selects belong to the effort slider, not the options menu (`modelTraits.ts` `role: reasoning`).
    private static let reasoningIDs: Set<String> = [
        "variant",
        "effort", "reasoningEffort", "reasoning", "thinking", "thinkingLevel", "thought_level", "thoughtLevel",
    ]

    public static func showsInteractionMode(
        for model: ComposerModelOption?,
        planModeEnabled: Bool = ComposerPlanMode.isEnabled
    ) -> Bool {
        // RN `legacy-plan-mode.ts:20` `providerOffersPlan`: the switch and the host toggle.
        planModeEnabled && model?.showsInteractionModeToggle == true
    }

    public static func showsPersistence(_ descriptors: [ProviderOptionDescriptor]) -> Bool {
        descriptors.contains { $0.id == "persistenceMode" && isBoolean($0) }
    }

    public static func isPersistent(
        descriptors: [ProviderOptionDescriptor],
        selections: [ProviderOptionSelection]
    ) -> Bool {
        guard let descriptor = descriptors.first(where: { $0.id == "persistenceMode" && isBoolean($0) }) else {
            return false
        }
        return boolValue(of: descriptor, selections: selections)
    }

    public static func extraDescriptors(
        descriptors: [ProviderOptionDescriptor],
        selections: [ProviderOptionSelection]
    ) -> [ProviderOptionDescriptor] {
        let speedID = ComposerSpeedMenuModel.derive(descriptors: descriptors, selections: selections)?.descriptorID
        let foldedUltracodeID = ComposerEffortModel.derive(descriptors: descriptors, selections: selections)?.ultracode?.id
        return descriptors.filter { descriptor in
            if descriptor.id == "persistenceMode" || descriptor.id == speedID || descriptor.id == foldedUltracodeID {
                return false
            }
            if isReasoning(descriptor) { return false }
            return true
        }
    }

    /// Up to two non-default select labels joined with " · ". Empty when every select is at its default.
    /// RN `extraOptionsSummary` (`thread-settings-traits-model.ts:186-201`).
    public static func optionsSummary(
        descriptors: [ProviderOptionDescriptor],
        selections: [ProviderOptionSelection]
    ) -> String {
        let labels = descriptors.compactMap { descriptor -> String? in
            guard case .select(let options, _, _) = descriptor.kind else { return nil }
            guard let value = stringValue(of: descriptor, selections: selections),
                  let choice = options.first(where: { $0.id == value }),
                  !choice.isDefault
            else { return nil }
            return ComposerPickerL10n.hostLabel(choice.label)
        }
        return labels.prefix(2).joined(separator: " \u{00B7} ")
    }

    /// Footer title: the summary, or "Options" when nothing non-default is selected (`ThreadSettingsControls.tsx:449`).
    public static func footerLabel(for summary: String) -> String {
        summary.isEmpty ? ComposerPickerL10n.options() : summary
    }

    public static func selections(
        validOn model: ComposerModelOption,
        from selections: [ProviderOptionSelection]
    ) -> [ProviderOptionSelection] {
        var dedupedByID: [String: ProviderOptionSelection] = [:]
        var orderedIDs: [String] = []
        for selection in selections {
            guard let descriptor = model.optionDescriptors.first(where: { $0.id == selection.id }) else { continue }
            let isValid: Bool
            switch (descriptor.kind, selection.value) {
            case (.boolean, .bool):
                isValid = true
            case (.select(let options, _, let injected), .string(let value)):
                isValid = options.contains { $0.id == value } && !injected.contains(value)
            default:
                isValid = false
            }
            guard isValid else { continue }
            if dedupedByID[selection.id] != nil {
                orderedIDs.removeAll { $0 == selection.id }
            }
            dedupedByID[selection.id] = selection
            orderedIDs.append(selection.id)
        }
        return orderedIDs.compactMap { dedupedByID[$0] }
    }

    public static func stringValue(
        of descriptor: ProviderOptionDescriptor,
        selections: [ProviderOptionSelection]
    ) -> String? {
        if case .string(let value) = stored(id: descriptor.id, in: selections) { return value }
        guard case .select(let options, let current, _) = descriptor.kind else { return nil }
        if let current, !current.isEmpty { return current }
        return options.first { $0.isDefault }?.id
    }

    public static func boolValue(
        of descriptor: ProviderOptionDescriptor,
        selections: [ProviderOptionSelection]
    ) -> Bool {
        if case .bool(let value) = stored(id: descriptor.id, in: selections) { return value }
        if case .boolean(let current) = descriptor.kind { return current == true }
        return false
    }

    public static func selectableChoices(_ descriptor: ProviderOptionDescriptor) -> [ProviderOptionChoice] {
        guard case .select(let options, _, let injected) = descriptor.kind else { return [] }
        return options.filter { !injected.contains($0.id) }
    }

    private static func stored(id: String, in selections: [ProviderOptionSelection]) -> ProviderOptionValue? {
        selections.last { $0.id == id }?.value
    }

    private static func isBoolean(_ descriptor: ProviderOptionDescriptor) -> Bool {
        if case .boolean = descriptor.kind { return true }
        return false
    }

    public static func isReasoning(_ descriptor: ProviderOptionDescriptor) -> Bool {
        guard case .select(let options, _, _) = descriptor.kind else { return false }
        if descriptor.role == .reasoning { return true }
        return reasoningIDs.contains(descriptor.id) && options.count > 1
    }
}
