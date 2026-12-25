import Foundation

/// The one terminal text size, shared with Settings > Appearance.
extension TerminalViewModel {
    public var textSize: Double { preferences.document.resolvedTerminalFontSize }

    /// RN TerminalHeader.tsx:71-88 adjusts the persistent size in half-point steps. The sum runs inside the update,
    /// which loads the saved size first when the app has only just started.
    public func adjustTextSize(_ amount: Double) {
        preferences.update {
            $0.terminalFontSize = SettingsAppearanceMath.snapTerminal($0.resolvedTerminalFontSize + amount)
        }
    }

    /// The size a pinch ended with.
    public func setTextSize(_ size: Double) {
        preferences.update { $0.terminalFontSize = SettingsAppearanceMath.snapTerminal(size) }
    }

    /// Moves a size chosen in an earlier build's terminal into Settings once. A size chosen in Settings wins.
    public func adoptLegacyTextSize(from legacy: TerminalTextSize = TerminalTextSize()) async {
        guard let old = legacy.stored else { return }
        await preferences.waitUntilHydrated()
        preferences.update { $0.terminalFontSize = $0.terminalFontSize ?? old }
        legacy.removeStored()
    }
}
