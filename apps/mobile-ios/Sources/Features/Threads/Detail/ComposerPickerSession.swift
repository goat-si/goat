import CoreGraphics
import Foundation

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
        stage: ComposerPickerStage = .effort,
        canUpdateRuntime: Bool = true,
        planModeEnabled: Bool = ComposerPlanMode.isEnabled
    ) {
        self.state = ComposerPickerState(
            models: models,
            config: config,
            traits: traits,
            extras: extras,
            stage: stage,
            canUpdateRuntime: canUpdateRuntime,
            planModeEnabled: planModeEnabled
        )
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
        extras: ComposerPickerExtras,
        canUpdateRuntime: Bool? = nil
    ) {
        var favorites = state.extras.favoriteModelIDs
        favorites.formUnion(extras.favoriteModelIDs)
        var hidden = state.extras.hiddenModelIDs
        hidden.formUnion(extras.hiddenModelIDs)
        var unhidden = state.extras.unhiddenModelIDs
        unhidden.formUnion(extras.unhiddenModelIDs)
        unhidden.subtract(hidden)
        var merged = extras
        merged.favoriteModelIDs = favorites
        merged.hiddenModelIDs = hidden
        merged.unhiddenModelIDs = unhidden
        var next = ComposerPickerState(
            models: models,
            config: config,
            traits: traits,
            extras: merged,
            stage: state.stage,
            canUpdateRuntime: canUpdateRuntime ?? state.canUpdateRuntime,
            planModeEnabled: state.planModeEnabled,
            showLegacy: state.showLegacy,
            manageHidden: state.manageHidden
        )
        next.searchQuery = state.searchQuery
        next.keepAccounts(of: state)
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
    /// The running account: its brand and corner dot.
    public let account: ComposerProviderAccount?
    /// Its name, when the provider has more than one account.
    public let accountName: String?

    /// - Parameters:
    ///   - model: the running model, for the account's exact brand and colour. Without it both are read from the instance id.
    ///   - models: every model on offer, to know whether the provider has several accounts.
    public init(
        config: ComposerConfiguration,
        descriptors: [ProviderOptionDescriptor] = [],
        supportsEffort: Bool,
        providerLabel: String? = nil,
        model: ComposerModelOption? = nil,
        models: [ComposerModelOption] = []
    ) {
        let account = model.map(ComposerProviderAccount.init(model:))
            ?? ComposerProviderAccount(providerInstanceID: config.providerInstanceID, label: providerLabel)
        let hasSiblings = account.map { own in
            models.contains { !$0.isProviderPaused && $0.providerKey != own.id && ComposerProviderAccount(model: $0).isSibling(of: own) }
        } ?? false
        self.account = account
        self.accountName = account.flatMap { $0.isExtra || hasSiblings ? $0.name : nil }
        let speed = ComposerSpeedMenuModel.derive(descriptors: descriptors, selections: config.optionSelections)
        self.boltCount = speed?.level.boltCount ?? 0
        self.providerLabel = providerLabel
        self.modelLabel = config.modelLabel
        let persistent = ComposerProviderOptions.isPersistent(descriptors: descriptors, selections: config.optionSelections)
        self.isPersistent = persistent
        if persistent {
            self.effortLabel = "∞"
        } else if let effortModel = ComposerEffortModel.derive(descriptors: descriptors, selections: config.optionSelections) {
            self.effortLabel = effortModel.currentStep?.label
        } else if descriptors.contains(where: ComposerProviderOptions.isReasoning) {
            self.effortLabel = nil
        } else {
            self.effortLabel = supportsEffort ? config.effort.rawValue : nil
        }
    }

    public var accessibilityLabel: String {
        ([GoatL10n.sourceText("Model \(modelLabel)")] + spokenDetails).joined(separator: ", ")
    }

    /// The button never writes the provider or the account, so its words name them.
    var spokenWords: String {
        ([modelLabel] + spokenDetails).joined(separator: ", ")
    }

    private var spokenDetails: [String] {
        var parts: [String] = []
        if let account { parts.append(accountName == nil ? account.name : account.fullLabel) }
        if isPersistent {
            parts.append(GoatL10n.sourceText("Persistent"))
        } else if let effortLabel {
            parts.append(GoatL10n.sourceText("effort \(ComposerPickerL10n.hostLabel(effortLabel))"))
        }
        if boltCount == 1 { parts.append(GoatL10n.sourceText("Fast speed")) }
        if boltCount >= 2 { parts.append(GoatL10n.sourceText("Ultrafast speed")) }
        return parts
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
