import SwiftUI

/// Web's diff color choices (`packages/contracts/src/settings.ts` DiffColorScheme).
public enum SettingsDiffColorScheme: String, CaseIterable, Sendable {
    case redGreen = "red-green"
    /// Told apart with red-green color blindness.
    case blueOrange = "blue-orange"

    func label(locale: Locale) -> String {
        switch self {
        case .redGreen: return SettingsL10n.pair(en: "Red / Green", ko: "빨강 / 초록", locale: locale)
        case .blueOrange: return SettingsL10n.pair(en: "Blue / Orange", ko: "파랑 / 주황", locale: locale)
        }
    }
}

/// Web's contrast setting, a percentage (`settingsAppearance.ts`, `useAppearancePrefs.ts` HIGH_CONTRAST_VALUE).
public enum SettingsAppearanceContrast {
    public static let standard = 100
    public static let high = 135
}

extension SettingsPreferenceDocument {
    /// Any contrast above the default counts as high, as on Web.
    public var resolvedHighContrast: Bool { (appearanceContrast ?? SettingsAppearanceContrast.standard) > SettingsAppearanceContrast.standard }
    public var resolvedDiffColorScheme: SettingsDiffColorScheme { diffColorScheme ?? .redGreen }

    /// The colors the app draws with: the computer's or the phone's own palette, then the person's accessibility choices.
    func rootPalette(host: GoatColorPalette?, scheme: ColorScheme) -> GoatColorPalette {
        (host ?? GoatColorPalette.resolved(theme: appearance.theme(for: scheme), for: scheme))
            .accessible(highContrast: resolvedHighContrast, diffColors: resolvedDiffColorScheme)
    }

    /// The colors a diff choice stands for. The palette on screen already carries the chosen one, so red and green come
    /// from the phone's own theme while blue and orange are on.
    func diffSample(_ choice: SettingsDiffColorScheme, on current: GoatColorPalette, colorScheme: ColorScheme) -> GoatColorPalette {
        if choice == resolvedDiffColorScheme { return current }
        if choice == .redGreen { return GoatColorPalette.resolved(theme: appearance.theme(for: colorScheme), for: colorScheme) }
        return current.accessible(highContrast: false, diffColors: choice)
    }
}

extension GoatColorPalette {
    private static let highTextContrast = 7.0
    private static let highBorderContrast = 3.0

    /// Lays the accessibility choices over any palette. Without one the palette comes back unchanged.
    func accessible(highContrast: Bool, diffColors: SettingsDiffColorScheme) -> GoatColorPalette {
        let recolored = diffColors == .blueOrange ? blueOrangeDiffs : self
        return highContrast ? recolored.strengthened : recolored
    }

    /// Added lines turn blue and removed lines orange. Hunk headers are blue by default, so they turn neutral here.
    private var blueOrangeDiffs: GoatColorPalette {
        replacing(
            diffAdd: isDark
                ? (GoatHexColor(hex: 0x60A5FA), GoatHexColor(hex: 0x192433))
                : (GoatHexColor(hex: 0x115EA6), GoatHexColor(hex: 0xEFF6FF)),
            diffRemove: isDark
                ? (GoatHexColor(hex: 0xFB923C), GoatHexColor(hex: 0x331F12))
                : (GoatHexColor(hex: 0xB03A06), GoatHexColor(hex: 0xFFF3E8)),
            diffHunk: (foregroundMuted, groupedCard)
        )
    }

    /// Text and signals reach 7:1 and borders 3:1 on every surface they sit on.
    private var strengthened: GoatColorPalette {
        let surfaces = [screen, card, groupedCard, sheet, recessedTray, rowSelected]
        let extreme = isDark ? GoatHexColor(hex: 0xFFFFFF) : GoatHexColor(hex: 0x000000)
        func text(_ color: GoatHexColor, on backgrounds: [GoatHexColor]? = nil) -> GoatHexColor {
            color.strengthened(toward: extreme, on: backgrounds ?? surfaces, minimum: Self.highTextContrast)
        }
        let terminalInk = terminalCanvas.relativeLuminance < 0.2 ? GoatHexColor(hex: 0xFFFFFF) : GoatHexColor(hex: 0x000000)
        func terminal(_ color: GoatHexColor) -> GoatHexColor {
            color.strengthened(toward: terminalInk, on: [terminalCanvas], minimum: Self.highTextContrast)
        }
        return GoatColorPalette(
            screen: screen, card: card, groupedCard: groupedCard,
            border: border.strengthened(toward: extreme, on: surfaces, minimum: Self.highBorderContrast),
            sheet: sheet, recessedTray: recessedTray, rowSelected: rowSelected,
            foreground: text(foreground), foregroundMuted: text(foregroundMuted),
            primary: primary, primaryForeground: primaryForeground,
            icon: text(icon), iconMuted: text(iconMuted),
            focus: text(focus), attention: text(attention), statusOnline: text(statusOnline),
            warning: text(warning), danger: text(danger),
            prOpen: text(prOpen), prMerged: text(prMerged), prClosed: text(prClosed), prDraft: text(prDraft),
            // Diff counts are also drawn on cards, so they are measured there too.
            diffAddForeground: text(diffAddForeground, on: surfaces + [diffAddSurface]), diffAddSurface: diffAddSurface,
            diffRemoveForeground: text(diffRemoveForeground, on: surfaces + [diffRemoveSurface]), diffRemoveSurface: diffRemoveSurface,
            diffHunkForeground: text(diffHunkForeground, on: surfaces + [diffHunkSurface]), diffHunkSurface: diffHunkSurface,
            terminalCanvas: terminalCanvas, terminalForeground: terminal(terminalForeground), terminalMuted: terminal(terminalMuted)
        )
    }

    private func replacing(
        diffAdd: (GoatHexColor, GoatHexColor), diffRemove: (GoatHexColor, GoatHexColor), diffHunk: (GoatHexColor, GoatHexColor)
    ) -> GoatColorPalette {
        GoatColorPalette(
            screen: screen, card: card, groupedCard: groupedCard, border: border, sheet: sheet,
            recessedTray: recessedTray, rowSelected: rowSelected,
            foreground: foreground, foregroundMuted: foregroundMuted, primary: primary, primaryForeground: primaryForeground,
            icon: icon, iconMuted: iconMuted, focus: focus, attention: attention, statusOnline: statusOnline,
            warning: warning, danger: danger, prOpen: prOpen, prMerged: prMerged, prClosed: prClosed, prDraft: prDraft,
            diffAddForeground: diffAdd.0, diffAddSurface: diffAdd.1,
            diffRemoveForeground: diffRemove.0, diffRemoveSurface: diffRemove.1,
            diffHunkForeground: diffHunk.0, diffHunkSurface: diffHunk.1,
            terminalCanvas: terminalCanvas, terminalForeground: terminalForeground, terminalMuted: terminalMuted
        )
    }
}

private extension GoatHexColor {
    /// The first step from this color toward `extreme` that reaches the contrast on every background.
    func strengthened(toward extreme: GoatHexColor, on backgrounds: [GoatHexColor], minimum: Double) -> GoatHexColor {
        for step in 0...20 {
            let candidate = mixed(with: extreme, amount: Double(step) / 20)
            if backgrounds.allSatisfy({ candidate.contrastRatio(against: $0) >= minimum }) { return candidate }
        }
        return extreme
    }

    func mixed(with other: GoatHexColor, amount: Double) -> GoatHexColor {
        func channel(_ from: UInt8, _ to: UInt8) -> UInt8 { UInt8((Double(from) + (Double(to) - Double(from)) * amount).rounded()) }
        return GoatHexColor(red: channel(red, other.red), green: channel(green, other.green), blue: channel(blue, other.blue))
    }
}

extension SettingsAppearancePageModel {
    public var highContrast: Bool { preferences.document.resolvedHighContrast }
    public var diffColorScheme: SettingsDiffColorScheme { preferences.document.resolvedDiffColorScheme }

    /// The default is stored as an absent field, like every other preference here.
    public func setHighContrast(_ enabled: Bool) {
        preferences.update { $0.appearanceContrast = enabled ? SettingsAppearanceContrast.high : nil }
    }

    public func setDiffColorScheme(_ scheme: SettingsDiffColorScheme) {
        preferences.update { $0.diffColorScheme = scheme == .redGreen ? nil : scheme }
    }
}

/// High contrast and diff colors (Web `AppearanceSettingsScreen.tsx:776-850`).
struct SettingsAppearanceAccessibilitySection: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.colorScheme) private var colorScheme
    let model: SettingsAppearancePageModel
    let locale: Locale

    var body: some View {
        Section {
            SettingsSymbolToggle(
                symbol: "circle.lefthalf.filled",
                label: SettingsL10n.pair(en: "High contrast", ko: "고대비", locale: locale),
                subtitle: SettingsL10n.pair(
                    en: "Increase border and muted-text contrast across light and dark surfaces.",
                    ko: "라이트와 다크 화면 모두에서 테두리와 보조 텍스트의 대비를 높여요.",
                    locale: locale
                ),
                isOn: Binding(get: { model.highContrast }, set: { model.setHighContrast($0) })
            )
            ForEach(SettingsDiffColorScheme.allCases, id: \.self) { diffRow($0) }
        } header: {
            header(SettingsL10n.pair(en: "Accessibility", ko: "손쉬운 사용", locale: locale))
        } footer: {
            Text(SettingsL10n.pair(
                en: "Color palette used for added and removed lines in inline diffs and the Diff panel.",
                ko: "인라인 diff와 Diff 패널에서 추가·삭제된 줄을 표시하는 색상 조합이에요.",
                locale: locale
            ))
            .goatFont(.caption)
            .foregroundStyle(palette.foregroundMuted.color)
        }
    }

    private func header(_ text: String) -> some View {
        Text(text)
            .goatFont(.caption, emphasized: true)
            .foregroundStyle(palette.foregroundMuted.color)
            .textCase(nil)
    }

    private func diffRow(_ scheme: SettingsDiffColorScheme) -> some View {
        let selected = model.diffColorScheme == scheme
        let sample = model.preferences.document.diffSample(scheme, on: palette, colorScheme: colorScheme)
        let title = SettingsL10n.pair(en: "Diff colors", ko: "Diff 색상", locale: locale)
        return Button { model.setDiffColorScheme(scheme) } label: {
            HStack(spacing: 12) {
                VStack(alignment: .leading, spacing: 2) {
                    Text(title)
                        .goatFont(.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                    Text(scheme.label(locale: locale))
                        .font(.body)
                        .foregroundStyle(palette.foreground.color)
                }
                Spacer(minLength: 8)
                swatch("+", sample.diffAddForeground, sample.diffAddSurface)
                swatch("\u{2212}", sample.diffRemoveForeground, sample.diffRemoveSurface)
                Image(systemName: "checkmark")
                    .font(.body.weight(.semibold))
                    .foregroundStyle(palette.primary.color)
                    .opacity(selected ? 1 : 0)
            }
            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .listRowBackground(palette.card.color)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("\(title), \(scheme.label(locale: locale))")
        .accessibilityAddTraits(selected ? [.isButton, .isSelected] : .isButton)
        .accessibilityIdentifier("appearance-diff-\(scheme.rawValue)")
    }

    private func swatch(_ sign: String, _ ink: GoatHexColor, _ surface: GoatHexColor) -> some View {
        Text(sign)
            .font(.body.monospaced().weight(.semibold))
            .foregroundStyle(ink.color)
            .frame(width: 28, height: 28)
            .background(surface.color, in: RoundedRectangle(cornerRadius: 6, style: .continuous))
    }
}
