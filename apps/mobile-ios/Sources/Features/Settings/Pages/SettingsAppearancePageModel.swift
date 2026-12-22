import Foundation
import Observation

@Observable
@MainActor
public final class SettingsAppearancePageModel {
    private let preferences: SettingsPreferences
    private let rustPreferences: RustPreferencesStore
    private let onOpen: (SettingsRouteRequest) -> Void
    private let hostAppearanceServing: (any SettingsHostAppearanceServing)?
    public private(set) var hostAppearance: SettingsHostAppearance?
    public private(set) var isResettingAgentTheme = false
    public private(set) var resetErrorMessage: String?

    public init(
        preferences: SettingsPreferences,
        hostAppearance: SettingsHostAppearance? = nil,
        hostAppearanceServing: (any SettingsHostAppearanceServing)? = nil,
        rustPreferences: RustPreferencesStore = .shared,
        onOpen: @escaping (SettingsRouteRequest) -> Void = { _ in }
    ) {
        self.preferences = preferences
        self.rustPreferences = rustPreferences
        self.hostAppearance = hostAppearance
        self.hostAppearanceServing = hostAppearanceServing
        self.onOpen = onOpen
    }

    public func open(_ request: SettingsRouteRequest) { onOpen(request) }

    public var themeMode: SettingsThemeMode { preferences.document.resolvedThemeMode }
    public var lightThemeID: GoatThemePaletteID { preferences.document.resolvedLightThemeID }
    public var darkThemeID: GoatThemePaletteID { preferences.document.resolvedDarkThemeID }
    public var themeOptions: [SettingsThemeOption] {
        GoatThemePaletteID.allCases.map { SettingsThemeOption(id: $0, label: $0.displayName) }
    }
    public var syncHostTheme: Bool { preferences.document.resolvedSyncHostTheme }
    public var showsAgentThemeReset: Bool { hostAppearance?.isCustomized == true }
    public var baseFontSize: Int { preferences.document.resolvedBaseFontSize }
    public var baseFontSizeLabel: String { SettingsAppearanceMath.pointsLabel(Double(baseFontSize), fractionDigits: 0) }
    public var mathRenderingEnabled: Bool { preferences.document.resolvedMathRenderingEnabled }
    public var terminalFontSizeCustom: Bool { preferences.document.isTerminalFontSizeCustom }
    public var terminalFontSize: Double { preferences.document.resolvedTerminalFontSize }
    public var terminalFontSizeLabel: String { SettingsAppearanceMath.pointsLabel(terminalFontSize, fractionDigits: 1) }
    public var codeFontSizeCustom: Bool { preferences.document.isCodeFontSizeCustom }
    public var codeFontSize: Int { preferences.document.resolvedCodeFontSize }
    public var codeFontSizeLabel: String { SettingsAppearanceMath.pointsLabel(Double(codeFontSize), fractionDigits: 0) }
    public var codeWordBreak: Bool { preferences.document.resolvedCodeWordBreak }

    public func setThemeMode(_ mode: SettingsThemeMode) {
        preferences.update { $0.themeMode = mode }
        rustPreferences.applyPatch(["theme": mode.rawValue])
    }

    /// RN createMobileThemeSelectionPatch writes both appearance ids and themeId for the active appearance.
    public func selectTheme(_ id: GoatThemePaletteID, appearance: SettingsThemeAppearance, active: SettingsThemeAppearance) {
        preferences.update { document in
            var light = document.resolvedLightThemeID
            var dark = document.resolvedDarkThemeID
            if appearance == .light { light = id } else { dark = id }
            document.lightThemeId = light.rawValue
            document.darkThemeId = dark.rawValue
            document.themeId = (active == .light ? light : dark).rawValue
        }
    }

    public func selectBoth(_ id: GoatThemePaletteID) {
        preferences.update {
            $0.lightThemeId = id.rawValue
            $0.darkThemeId = id.rawValue
            $0.themeId = id.rawValue
        }
    }

    public func setSyncHostTheme(_ enabled: Bool) {
        preferences.update { $0.syncHostTheme = enabled }
        rustPreferences.applyPatch(["syncHostTheme": enabled])
    }

    public func loadHostAppearance() async {
        guard let hostAppearanceServing else { return }
        hostAppearance = await hostAppearanceServing.current()
    }

    public func dismissResetError() {
        resetErrorMessage = nil
    }

    public func resetAgentTheme() async {
        guard !isResettingAgentTheme else { return }
        isResettingAgentTheme = true
        resetErrorMessage = nil
        defer { isResettingAgentTheme = false }
        if let reporting = hostAppearanceServing as? any SettingsHostAppearanceResetReporting {
            do {
                try await reporting.resetToDefaultThrowing()
                hostAppearance = await reporting.current()
            } catch {
                resetErrorMessage = SettingsHostErrorText.message(error)
            }
            return
        }
        await hostAppearanceServing?.resetToDefault()
        if let hostAppearanceServing {
            hostAppearance = await hostAppearanceServing.current()
        } else {
            hostAppearance = nil
        }
    }

    public func setBaseFontSize(_ value: Int) {
        preferences.update { $0.baseFontSize = SettingsAppearanceMath.clampBase(Double(value)) }
    }

    public func setMathRenderingEnabled(_ enabled: Bool) {
        preferences.update { $0.mathRenderingEnabled = enabled }
    }

    public func setTerminalFontCustom(_ enabled: Bool) {
        let resolved = preferences.document.resolvedTerminalFontSize
        preferences.update { $0.terminalFontSize = enabled ? resolved : nil }
    }

    public func setTerminalFontSize(_ value: Double) {
        preferences.update { $0.terminalFontSize = SettingsAppearanceMath.snapTerminal(value) }
    }

    public func setCodeFontCustom(_ enabled: Bool) {
        let resolved = preferences.document.resolvedCodeFontSize
        preferences.update { $0.codeFontSize = enabled ? resolved : nil }
    }

    public func setCodeFontSize(_ value: Int) {
        preferences.update { $0.codeFontSize = SettingsAppearanceMath.clampCode(Double(value)) }
    }

    public func setCodeWordBreak(_ enabled: Bool) {
        preferences.update { $0.codeWordBreak = enabled }
    }
}

