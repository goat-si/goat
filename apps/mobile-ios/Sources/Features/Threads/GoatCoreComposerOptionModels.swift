import Foundation

public enum ReasoningEffortLevel: String, CaseIterable, Identifiable, Sendable, Equatable, Codable {
    case low = "Low"
    case medium = "Medium"
    case high = "High"
    case max = "Max"

    public var id: String { rawValue }
}

public enum ComposerRuntimeMode: String, CaseIterable, Identifiable, Sendable, Equatable, Hashable, Codable {
    /// RN `apps/mobile/src/features/threads/thread-settings-options.ts:8-12` (65516bca12).
    case approvalRequired = "approval-required"
    /// RN `thread-settings-options.ts:13-17`.
    case autoAcceptEdits = "auto-accept-edits"
    /// RN `thread-settings-options.ts:18-22`.
    case auto = "auto"
    /// RN `thread-settings-options.ts:23-27`.
    case fullAccess = "full-access"

    public var id: String { rawValue }

    /// RN `packages/contracts/src/providerPolicy.ts:31` `DEFAULT_RUNTIME_MODE`.
    public static let defaultMode: ComposerRuntimeMode = .fullAccess

    /// Row title. Order is `ComposerRuntimeMode.allCases`, matching `RUNTIME_MODE_CHOICES`.
    public var label: String {
        switch self {
        case .approvalRequired: return GoatL10n.sourceText("Supervised")
        case .autoAcceptEdits: return GoatL10n.sourceText("Auto-accept edits")
        case .auto: return GoatL10n.sourceText("Auto")
        case .fullAccess: return GoatL10n.sourceText("Full access")
        }
    }

    /// Row description (`thread-settings-options.ts:11-26`).
    public var detail: String {
        switch self {
        case .approvalRequired: return GoatL10n.sourceText("Ask before commands and file changes.")
        case .autoAcceptEdits: return GoatL10n.sourceText("Auto-approve edits, ask before other actions.")
        case .auto: return GoatL10n.sourceText("Supported providers approve routine actions; others still ask.")
        case .fullAccess: return GoatL10n.sourceText("Allow commands and edits without prompts.")
        }
    }
}

/// RN `packages/contracts/src/providerPolicy.ts:34` `ProviderInteractionMode` (`default` / `plan`).
public enum ComposerInteractionMode: String, CaseIterable, Identifiable, Sendable, Equatable, Hashable, Codable {
    /// RN `ThreadSettingsControls.tsx:230` Build row. Wire id is `default` (`providerPolicy.ts:35`).
    case build = "default"
    /// RN `ThreadSettingsControls.tsx:231` Plan row. Wire id is `plan`.
    case plan = "plan"

    public var id: String { rawValue }

    public var label: String {
        switch self {
        case .build: return GoatL10n.sourceText("Build")
        case .plan: return GoatL10n.sourceText("Plan")
        }
    }
}

/// RN `packages/goat2-client/src/planMode.ts:7` `PLAN_MODE_ENABLED`.
public enum ComposerPlanMode {
    public static let isEnabled = false
}

/// RN `packages/contracts/src/model.ts:16-20` `ProviderOptionChoice`.
public struct ProviderOptionChoice: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let label: String
    public let description: String?
    public let isDefault: Bool

    public init(id: String, label: String, description: String? = nil, isDefault: Bool = false) {
        self.id = id
        self.label = label
        self.description = description
        self.isDefault = isDefault
    }
}

/// RN `packages/contracts/src/model.ts:33` select `role: "reasoning"`.
public enum ProviderOptionRole: String, Sendable, Equatable, Hashable, Codable {
    case reasoning
}

/// RN `packages/contracts/src/model.ts:27-42` select or boolean descriptor body.
public enum ProviderOptionKind: Sendable, Equatable, Hashable {
    case select(options: [ProviderOptionChoice], currentValue: String?, promptInjectedValues: [String])
    case boolean(currentValue: Bool?)
}

/// RN `packages/contracts/src/model.ts:10-44` `ProviderOptionDescriptor`, including select `role`.
public struct ProviderOptionDescriptor: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let label: String
    public let description: String?
    public let kind: ProviderOptionKind
    public let role: ProviderOptionRole?

    public init(
        id: String,
        label: String,
        description: String? = nil,
        kind: ProviderOptionKind,
        role: ProviderOptionRole? = nil
    ) {
        self.id = id
        self.label = label
        self.description = description
        self.kind = kind
        self.role = role
    }

    public static func select(
        id: String,
        label: String,
        description: String? = nil,
        options: [ProviderOptionChoice],
        currentValue: String? = nil,
        promptInjectedValues: [String] = [],
        role: ProviderOptionRole? = nil
    ) -> ProviderOptionDescriptor {
        ProviderOptionDescriptor(
            id: id,
            label: label,
            description: description,
            kind: .select(options: options, currentValue: currentValue, promptInjectedValues: promptInjectedValues),
            role: role
        )
    }

    public static func boolean(
        id: String,
        label: String,
        description: String? = nil,
        currentValue: Bool? = nil
    ) -> ProviderOptionDescriptor {
        ProviderOptionDescriptor(
            id: id,
            label: label,
            description: description,
            kind: .boolean(currentValue: currentValue)
        )
    }
}

/// RN `packages/contracts/src/model.ts:45-52` `ProviderOptionSelection` value.
public enum ProviderOptionValue: Sendable, Equatable, Hashable {
    case string(String)
    case bool(Bool)
}

/// RN `packages/contracts/src/model.ts:54-57` `ProviderOptionSelection`.
public struct ProviderOptionSelection: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let value: ProviderOptionValue

    public init(id: String, value: ProviderOptionValue) {
        self.id = id
        self.value = value
    }
}

public struct ComposerModelOption: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let displayName: String
    public let providerLabel: String
    /// Wire `provider.instanceId` disambiguating shared slugs (e.g. `"default"`) across providers.
    public let providerInstanceID: String?
    public let supportsReasoningEffort: Bool
    /// RN `packages/contracts/src/model.ts:130` `optionDescriptors`. Empty until the host reports them.
    public let optionDescriptors: [ProviderOptionDescriptor]
    /// RN `apps/mobile/src/lib/modelOptions.ts:44`. Empty means every runtime row (`thread-settings-options.ts:32-35`).
    public let supportedRuntimeModes: [ComposerRuntimeMode]
    /// RN `ServerProviderEntry.showInteractionModeToggle`, projected onto the model the picker is showing.
    public let showsInteractionModeToggle: Bool
    /// RN `ModelOption.isDefault` (`ThreadSettingsModelStage.tsx:190`).
    public let isDefault: Bool
    /// RN `ModelOption.subtitle` (sub-provider route disambiguation, `ThreadSettingsModelStage.tsx:195-199`).
    public let subtitle: String?
    /// Raw wire `model.subProvider` preserved even when `subtitle` carries an unavailability note.
    public let subProvider: String?
    /// Connected upstream model sources advertised by a multi-source runtime (e.g., Aside).
    public let providerSources: [ComposerProviderModelSource]
    /// RN `ModelOption.isLegacy` (`ThreadSettingsModelStage.tsx:191`, hidden unless "Show legacy models" or searching).
    public let isLegacy: Bool
    /// RN `ModelOption.isHidden` (`ThreadSettingsModelStage.tsx:192`, hidden unless "Manage hidden models").
    public let isHidden: Bool
    /// RN `ModelOption.canHide` (`ThreadSettingsModelStage.tsx:203`, allows toggling visibility in "Manage hidden models").
    public let canHide: Bool
    /// RN `ModelOption.isUnavailable` (`ThreadSettingsModelStage.tsx:193`, inert row).
    public let isUnavailable: Bool
    /// Normalized model capability summary projected from wire `capabilities` via `goat2-client-core`.
    public let capabilities: ComposerModelCapabilities
    /// Wire `provider.driver` ("codex"): decides the brand mark and which accounts belong together.
    public let providerDriver: String?
    /// `#RRGGBB` of the account's corner dot; nil draws none (`ProviderAccentStore`).
    public internal(set) var providerAccentColor: String?
    /// The account's sign-in, with an address masked ("b•••@gmail.com").
    public let providerAccountLabel: String?
    /// Place of the account in the picker. The model list itself keeps the host's order.
    public internal(set) var providerSortIndex: Int?
    /// The person paused the account on the PC; the picker leaves it out unless it is the selected one.
    public internal(set) var isProviderPaused = false
    /// The host refuses new work on a paused account that is named in the request (`account_paused`).
    public var canStartWork: Bool { !isUnavailable && !isProviderPaused }

    /// Unique key across providers even when multiple providers share a slug like `"default"`.
    public var selectionKey: String {
        return "\(providerKey)::\(id)"
    }

    /// One per account: two accounts can share a label, never an instance id.
    public var providerKey: String {
        if let providerInstanceID, !providerInstanceID.isEmpty { return providerInstanceID }
        return providerLabel
    }

    public init(
        id: String,
        displayName: String,
        providerLabel: String,
        providerInstanceID: String? = nil,
        supportsReasoningEffort: Bool = true,
        optionDescriptors: [ProviderOptionDescriptor] = [],
        supportedRuntimeModes: [ComposerRuntimeMode] = [],
        showsInteractionModeToggle: Bool = false,
        isDefault: Bool = false,
        subtitle: String? = nil,
        subProvider: String? = nil,
        providerSources: [ComposerProviderModelSource] = [],
        isLegacy: Bool = false,
        isHidden: Bool = false,
        canHide: Bool = true,
        isUnavailable: Bool = false,
        capabilities: ComposerModelCapabilities = .empty,
        providerDriver: String? = nil,
        providerAccentColor: String? = nil,
        providerAccountLabel: String? = nil
    ) {
        self.id = id
        self.displayName = displayName
        self.providerLabel = providerLabel
        self.providerInstanceID = providerInstanceID
        self.supportsReasoningEffort = supportsReasoningEffort
        self.optionDescriptors = optionDescriptors
        self.supportedRuntimeModes = supportedRuntimeModes
        self.showsInteractionModeToggle = showsInteractionModeToggle
        self.isDefault = isDefault
        self.subtitle = subtitle
        self.subProvider = subProvider
        self.providerSources = providerSources
        self.isLegacy = isLegacy
        self.isHidden = isHidden
        self.canHide = canHide
        self.isUnavailable = isUnavailable
        self.capabilities = capabilities
        self.providerDriver = providerDriver
        self.providerAccentColor = providerAccentColor
        self.providerAccountLabel = providerAccountLabel
    }

    /// Resolves a model option by `(providerInstanceID, modelID)` first so shared slugs like `"default"`
    /// never collide across providers (e.g., Pi stealing Codex/Antigravity's `"default"` logo).
    public static func resolve(
        in models: [ComposerModelOption],
        modelID: String,
        providerInstanceID: String? = nil,
        fallbackProviderID: String? = nil
    ) -> ComposerModelOption? {
        let preferredProvider = providerInstanceID?.trimmingCharacters(in: .whitespacesAndNewlines)
        let fallbackProvider = fallbackProviderID?.trimmingCharacters(in: .whitespacesAndNewlines)
        let providerHint: String? = {
            if let preferredProvider, !preferredProvider.isEmpty { return preferredProvider }
            if let fallbackProvider, !fallbackProvider.isEmpty { return fallbackProvider }
            return nil
        }()

        if let hint = providerHint {
            if let exact = models.first(where: { $0.id == modelID && $0.providerInstanceID == hint }) {
                return exact
            }
            let lowerHint = hint.lowercased()
            if let byLabel = models.first(where: {
                $0.id == modelID && (
                    $0.providerInstanceID?.lowercased() == lowerHint
                        || $0.providerLabel.lowercased() == lowerHint
                        || ($0.providerInstanceID?.lowercased().hasPrefix(lowerHint) == true)
                )
            }) {
                return byLabel
            }
            // Never fall back to an unrelated provider's generic `"default"` model when a specific
            // provider was identified (prevents Pi's `"default"` stealing Codex/Antigravity threads).
            if modelID == "default" {
                return nil
            }
        }
        return models.first(where: { $0.id == modelID })
    }
}

public struct ComposerConfiguration: Sendable, Equatable, Hashable {
    public var modelID: String
    public var modelLabel: String
    public var providerInstanceID: String?
    public var effort: ReasoningEffortLevel
    public var runtimeMode: ComposerRuntimeMode
    public var interactionMode: ComposerInteractionMode
    public var optionSelections: [ProviderOptionSelection]

    public init(
        modelID: String = "default",
        modelLabel: String = "Default",
        providerInstanceID: String? = nil,
        effort: ReasoningEffortLevel = .high,
        runtimeMode: ComposerRuntimeMode = .fullAccess,
        interactionMode: ComposerInteractionMode = .build,
        optionSelections: [ProviderOptionSelection] = []
    ) {
        self.modelID = modelID
        self.modelLabel = modelLabel
        self.providerInstanceID = providerInstanceID
        self.effort = effort
        self.runtimeMode = runtimeMode
        self.interactionMode = interactionMode
        self.optionSelections = optionSelections
    }
}

public struct ComposerAttachmentItem: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let fileName: String
    public let mimeType: String
    public let sizeLabel: String
    public let localURI: String

    public init(
        id: String,
        fileName: String,
        mimeType: String,
        sizeLabel: String,
        localURI: String
    ) {
        self.id = id
        self.fileName = fileName
        self.mimeType = mimeType
        self.sizeLabel = sizeLabel
        self.localURI = localURI
    }
}

public enum ComposerAutocompleteTrigger: String, Sendable, Equatable, Hashable {
    case mention = "@"
    case slash = "/"
}

public struct ComposerAutocompleteItem: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let trigger: ComposerAutocompleteTrigger
    public let insertText: String
    public let title: String
    public let subtitle: String
    public let sfSymbol: String

    public init(
        id: String,
        trigger: ComposerAutocompleteTrigger,
        insertText: String,
        title: String,
        subtitle: String,
        sfSymbol: String
    ) {
        self.id = id
        self.trigger = trigger
        self.insertText = insertText
        self.title = title
        self.subtitle = subtitle
        self.sfSymbol = sfSymbol
    }
}
