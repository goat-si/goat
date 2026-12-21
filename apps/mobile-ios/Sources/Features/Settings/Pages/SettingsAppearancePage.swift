import SwiftUI

/// Appearance (RN SettingsAppearanceRouteScreen.tsx:15-31 and the four appearance sections).
/// Material You is omitted on iOS (ThemeAppearanceSection.tsx filters it unless system colors exist).
public struct SettingsAppearancePage: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.locale) private var locale
    @Bindable private var model: SettingsAppearancePageModel
    private let onOpen: (SettingsRouteRequest) -> Void

    public init(model: SettingsAppearancePageModel, onOpen: @escaping (SettingsRouteRequest) -> Void = { _ in }) {
        self.model = model
        self.onOpen = onOpen
    }

    public func open(_ request: SettingsRouteRequest) { onOpen(request) }

    private var activeAppearance: SettingsThemeAppearance {
        switch model.themeMode {
        case .light: .light
        case .dark: .dark
        case .system: colorScheme == .dark ? .dark : .light
        }
    }

    private var effectiveLocale: Locale {
        GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
    }

    public var body: some View {
        SettingsInsetList(title: SettingsRouteName.settingsAppearance.localizedTitle(locale: effectiveLocale)) {
            Section {
                HStack(spacing: 8) {
                    ForEach(SettingsThemeMode.allCases, id: \.self) { mode in
                        modeCard(mode)
                    }
                }
                .listRowBackground(Color.clear)
                .listRowInsets(EdgeInsets(top: 8, leading: 0, bottom: 8, trailing: 0))
            } header: {
                sectionHeader("Color scheme")
            }
            Section {
                LazyVGrid(columns: [GridItem(.flexible(), spacing: 12), GridItem(.flexible(), spacing: 12)], spacing: 12) {
                    ForEach(model.themeOptions) { option in
                        themeCard(option)
                    }
                }
                .listRowBackground(Color.clear)
                .listRowInsets(EdgeInsets(top: 8, leading: 0, bottom: 8, trailing: 0))
            } header: {
                sectionHeader("Themes")
            }
            Section {
                SettingsSymbolToggle(
                    symbol: "desktopcomputer",
                    label: "Sync computer theme",
                    subtitle: "Use custom colors and layout set on your connected computer.",
                    isOn: Binding(get: { model.syncHostTheme }, set: { model.setSyncHostTheme($0) })
                )
            } header: {
                sectionHeader("Computer theme")
            }
            if model.showsAgentThemeReset {
                Section {
                    Button { Task { await model.resetAgentTheme() } } label: {
                        VStack(alignment: .leading, spacing: 2) {
                            Text("Reset to default").font(.body).foregroundStyle(palette.foreground.color)
                            Text("Removes the theme and layout an agent set on this machine.")
                                .font(.subheadline)
                                .foregroundStyle(palette.foregroundMuted.color)
                        }
                        .frame(maxWidth: .infinity, alignment: .leading)
                    }
                    .buttonStyle(.plain)
                    .listRowBackground(palette.card.color)
                } header: {
                    sectionHeader("Agent theme")
                }
            }
            textSection
            terminalSection
            codeSection
        }
        .task { await model.loadHostAppearance() }
    }

    private func sectionHeader(_ text: String) -> some View {
        Text(text)
            .goatFont(.caption, emphasized: true)
            .foregroundStyle(palette.foregroundMuted.color)
            .textCase(nil)
    }

    private func modeCard(_ mode: SettingsThemeMode) -> some View {
        let selected = model.themeMode == mode
        let label: String = switch mode {
        case .system: GoatL10n.string(.settingsThemeSystem, locale: effectiveLocale)
        case .light: GoatL10n.string(.settingsThemeLight, locale: effectiveLocale)
        case .dark: GoatL10n.string(.settingsThemeDark, locale: effectiveLocale)
        }
        return Button { model.setThemeMode(mode) } label: {
            VStack(spacing: 8) {
                SettingsSchemePreview(mode: mode, light: model.lightThemeID, dark: model.darkThemeID)
                Text(label)
                    .goatFont(.body, emphasized: selected)
                    .foregroundStyle(selected ? palette.foreground.color : palette.foregroundMuted.color)
            }
            .frame(maxWidth: .infinity)
            .padding(.vertical, 12)
            .padding(.horizontal, 8)
            .background(
                selected ? palette.rowSelected.color : palette.card.color,
                in: RoundedRectangle(cornerRadius: GoatTokens.Radius.pairingCard, style: .continuous)
            )
            .overlay {
                RoundedRectangle(cornerRadius: GoatTokens.Radius.pairingCard, style: .continuous)
                    .strokeBorder(selected ? palette.primary.color : palette.border.color, lineWidth: selected ? 2 : 1)
            }
        }
        .buttonStyle(.plain)
        .accessibilityLabel(label + " appearance")
        .accessibilityAddTraits(selected ? [.isButton, .isSelected] : .isButton)
    }

    private func themeCard(_ option: SettingsThemeOption) -> some View {
        let lightOn = model.lightThemeID == option.id
        let darkOn = model.darkThemeID == option.id
        return ZStack {
            Button { model.selectBoth(option.id) } label: {
                RoundedRectangle(cornerRadius: GoatTokens.Radius.pairingCard, style: .continuous)
                    .fill(palette.card.color)
                    .overlay {
                        RoundedRectangle(cornerRadius: GoatTokens.Radius.pairingCard, style: .continuous)
                            .strokeBorder(palette.border.color, lineWidth: 1)
                    }
            }
            .buttonStyle(.plain)
            .accessibilityLabel(option.label + " theme")
            .accessibilityHint("Sets both light and dark appearances")

            VStack(alignment: .leading, spacing: 10) {
                HStack(spacing: 6) {
                    Spacer(minLength: 0)
                    orb(option.id, appearance: .light, selected: lightOn)
                    orb(option.id, appearance: .dark, selected: darkOn)
                    Spacer(minLength: 0)
                }
                Text(option.label)
                    .font(.headline.weight(.medium))
                    .foregroundStyle(palette.foreground.color)
                    .lineLimit(1)
                    .padding(.horizontal, 6)
                    .allowsHitTesting(false)
            }
            .padding(.vertical, 16)
            .padding(.horizontal, 8)
        }
    }

    private func orb(_ id: GoatThemePaletteID, appearance: SettingsThemeAppearance, selected: Bool) -> some View {
        let scheme: ColorScheme = appearance == .dark ? .dark : .light
        let swatch = id.previewSwatch(for: scheme)
        let label = optionLabel(id)
        return Button { model.selectTheme(id, appearance: appearance, active: activeAppearance) } label: {
            ZStack {
                // 66pt outer selection ring with 2pt gap around 56pt orb (ThemeAppearanceSection.tsx:100-158).
                Circle()
                    .strokeBorder(selected ? palette.primary.color : Color.clear, lineWidth: 3)
                    .frame(width: 66, height: 66)

                ZStack {
                    Circle().fill(swatch.canvas.color)
                    Circle().fill(
                        RadialGradient(
                            colors: [swatch.accent.color.opacity(0.85), swatch.accent.color.opacity(0.0)],
                            center: UnitPoint(x: 0.3, y: 0.25),
                            startRadius: 2,
                            endRadius: 34
                        )
                    )
                    Circle().fill(
                        RadialGradient(
                            colors: [swatch.surface.color.opacity(0.7), Color.clear],
                            center: UnitPoint(x: 0.78, y: 0.78),
                            startRadius: 2,
                            endRadius: 28
                        )
                    )
                }
                .frame(width: 56, height: 56)
                .clipShape(Circle())
                .overlay(Circle().strokeBorder(palette.border.color.opacity(0.6), lineWidth: 0.5))

                if selected {
                    Image(systemName: appearance == .light ? "sun.max" : "moon")
                        .font(.caption2.weight(.semibold))
                        .foregroundStyle(palette.icon.color)
                        .padding(4)
                        .background(palette.card.color, in: Circle())
                        .overlay { Circle().strokeBorder(palette.border.color, lineWidth: 1) }
                        .offset(x: 20, y: 20)
                }
            }
            .frame(width: 66, height: 66)
        }
        .buttonStyle(.plain)
        .accessibilityLabel(label + (appearance == .light ? " light theme" : " dark theme"))
        .accessibilityHint(appearance == .light ? "Sets the light appearance only" : "Sets the dark appearance only")
        .accessibilityAddTraits(selected ? [.isButton, .isSelected] : .isButton)
    }

    private func optionLabel(_ id: GoatThemePaletteID) -> String {
        model.themeOptions.first { $0.id == id }?.label ?? id.displayName
    }

    private var textSection: some View {
        Section {
            SettingsTextPreview(fontSize: model.baseFontSize)
            fontSlider(.text)
            SettingsSymbolToggle(symbol: "plusminus", label: "Render math", isOn: Binding(
                get: { model.mathRenderingEnabled },
                set: { model.setMathRenderingEnabled($0) }
            ))
        } header: {
            sectionHeader("Text")
        }
    }

    private var terminalSection: some View {
        Section {
            SettingsTerminalPreview(fontSize: model.terminalFontSize)
            SettingsSymbolToggle(symbol: "terminal", label: "Custom font size", isOn: Binding(
                get: { model.terminalFontSizeCustom },
                set: { model.setTerminalFontCustom($0) }
            ))
            if model.terminalFontSizeCustom {
                fontSlider(.terminal)
            }
        } header: {
            sectionHeader("Terminal")
        }
    }

    private var codeSection: some View {
        Section {
            SettingsCodePreview(fontSize: model.codeFontSize, wordBreak: model.codeWordBreak)
            SettingsSymbolToggle(
                symbol: "chevron.left.forwardslash.chevron.right",
                label: "Custom font size",
                isOn: Binding(get: { model.codeFontSizeCustom }, set: { model.setCodeFontCustom($0) })
            )
            if model.codeFontSizeCustom {
                fontSlider(.code)
            }
            SettingsSymbolToggle(symbol: "text.word.spacing", label: "Word break", isOn: Binding(
                get: { model.codeWordBreak },
                set: { model.setCodeWordBreak($0) }
            ))
        } header: {
            sectionHeader("Code & Diffs")
        }
    }

    private enum FontSliderKind { case text, terminal, code }

    private func fontSlider(_ kind: FontSliderKind) -> some View {
        let label: String
        let valueLabel: String
        let value: Double
        let range: ClosedRange<Double>
        let step: Double
        switch kind {
        case .text:
            label = "Text size"
            valueLabel = model.baseFontSizeLabel
            value = Double(model.baseFontSize)
            range = 11...22
            step = 1
        case .terminal:
            label = "Font size"
            valueLabel = model.terminalFontSizeLabel
            value = model.terminalFontSize
            range = 6...14
            step = 0.5
        case .code:
            label = "Font size"
            valueLabel = model.codeFontSizeLabel
            value = Double(model.codeFontSize)
            range = 8...18
            step = 1
        }
        return VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 10) {
                Image(systemName: "textformat.size")
                    .font(.system(size: 18))
                    .foregroundStyle(palette.icon.color)
                    .frame(width: 24)
                    .accessibilityHidden(true)
                Text(label)
                    .font(.body)
                    .foregroundStyle(palette.foreground.color)
                Spacer()
                Text(valueLabel)
                    .font(.body)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .monospacedDigit()
            }
            HStack(spacing: 10) {
                Image(systemName: "textformat.size.smaller")
                    .font(.system(size: 15))
                    .foregroundStyle(palette.iconMuted.color)
                    .accessibilityHidden(true)
                Slider(value: Binding(get: { value }, set: { newValue in
                    let changed: Bool
                    switch kind {
                    case .text:
                        let rounded = Int(newValue.rounded())
                        changed = rounded != model.baseFontSize
                        model.setBaseFontSize(rounded)
                    case .terminal:
                        changed = abs(newValue - model.terminalFontSize) > 0.01
                        model.setTerminalFontSize(newValue)
                    case .code:
                        let rounded = Int(newValue.rounded())
                        changed = rounded != model.codeFontSize
                        model.setCodeFontSize(rounded)
                    }
                    if changed { GoatHaptics.shared.selectionTick() }
                }), in: range, step: step)
                .tint(palette.primary.color)
                Image(systemName: "textformat.size.larger")
                    .font(.system(size: 22))
                    .foregroundStyle(palette.iconMuted.color)
                    .accessibilityHidden(true)
            }
        }
        .padding(.vertical, 4)
        .listRowBackground(palette.card.color)
    }
}
