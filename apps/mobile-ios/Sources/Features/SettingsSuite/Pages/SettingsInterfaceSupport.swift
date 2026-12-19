import Foundation


public struct SettingsMarkedChoice: Equatable, Identifiable, Sendable {
    public var id: String
    public var label: String
    public var detail: String
    public var isSelected: Bool

    public init(id: String, label: String, detail: String = "", isSelected: Bool) {
        self.id = id
        self.label = label
        self.detail = detail
        self.isSelected = isSelected
    }
}

public struct SettingsThemeOption: Equatable, Identifiable, Sendable {
    public var id: GoatThemePaletteID
    public var label: String

    public init(id: GoatThemePaletteID, label: String) {
        self.id = id
        self.label = label
    }
}

public struct SettingsHostAppearance: Equatable, Sendable {
    public var themeID: String?
    public var environmentThemeID: String?
    public var hasLayout: Bool

    public init(themeID: String?, environmentThemeID: String?, hasLayout: Bool) {
        self.themeID = themeID
        self.environmentThemeID = environmentThemeID
        self.hasLayout = hasLayout
    }

    /// RN hostCustomized (ThemeAppearanceSection.tsx): the host theme matches the environment theme, or a layout is set.
    public var isCustomized: Bool {
        let themeMatch = environmentThemeID != nil && themeID == environmentThemeID
        return themeMatch || hasLayout
    }
}

@MainActor
public protocol SettingsHostAppearanceServing: AnyObject {
    func current() async -> SettingsHostAppearance?
    func resetToDefault() async
}

public struct SettingsPromptSuggestionsState: Equatable, Sendable {
    public var enabled: Bool
    public var canWrite: Bool
    public var error: String?

    public init(enabled: Bool, canWrite: Bool, error: String?) {
        self.enabled = enabled
        self.canWrite = canWrite
        self.error = error
    }
}

@MainActor
public protocol SettingsPromptSuggestionsServing: AnyObject {
    func load() async -> SettingsPromptSuggestionsState?
    func setEnabled(_ enabled: Bool) async -> SettingsPromptSuggestionsState
}

public struct SettingsThreadHostSnapshot: Equatable, Sendable {
    public var autoResumeLimitedThreads: Bool
    public var snoozeLimitedThreads: Bool
    public var autoSettleOnMerge: Bool
    public var inactiveDays: Int?
    public var mismatchLabels: [String]
    /// Every selected computer grants settings:write (RN canWriteSettings, SettingsThreadsRouteScreen.tsx:86-88).
    public var canWrite: Bool

    public init(
        autoResumeLimitedThreads: Bool,
        snoozeLimitedThreads: Bool,
        autoSettleOnMerge: Bool,
        inactiveDays: Int?,
        mismatchLabels: [String],
        canWrite: Bool = true
    ) {
        self.autoResumeLimitedThreads = autoResumeLimitedThreads
        self.snoozeLimitedThreads = snoozeLimitedThreads
        self.autoSettleOnMerge = autoSettleOnMerge
        self.inactiveDays = inactiveDays
        self.mismatchLabels = mismatchLabels
        self.canWrite = canWrite
    }
}

@MainActor
public protocol SettingsThreadHostSettingsServing: AnyObject {
    func load() async -> SettingsThreadHostSnapshot?
    func update(_ snapshot: SettingsThreadHostSnapshot) async
    func applyAutoSettleDefaults() async
    /// The computers that refused the last write, one "label: reason" line each; nil when every write landed.
    var lastWriteFailure: String? { get }
    /// Identifies the computers the service reads now; a change means the page should read again.
    var targetKey: String { get }
}

public extension SettingsThreadHostSettingsServing {
    var lastWriteFailure: String? { nil }
    var targetKey: String { "" }
}

public enum SettingsMicrophonePermission: String, Equatable, Sendable {
    case checking
    case granted
    case ask
    case denied
}

@MainActor
public protocol SettingsMicrophonePermissionReading: AnyObject {
    func current() async -> SettingsMicrophonePermission
    func request() async -> SettingsMicrophonePermission
}

public struct SettingsMicrophoneRowState: Equatable, Identifiable, Sendable {
    public var id: String
    public var title: String
    public var subtitle: String
    public var symbol: String
    public var canForget: Bool
    public var accessibilityLabel: String
}

