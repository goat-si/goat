import SwiftUI

/// Appearance (RN SettingsAppearanceRouteScreen.tsx:15-31 and the four appearance sections).
/// Material You is omitted on iOS (ThemeAppearanceSection.tsx filters it unless system colors exist).
public struct SettingsAppearancePage: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.colorScheme) private var colorScheme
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

    public var body: some View {
        SettingsInsetList(title: SettingsRouteName.settingsAppearance.title) {
            Section {
                HStack(spacing: 8) {
                    ForEach(SettingsThemeMode.allCases, id: \.self) { mode in
                        modeCard(mode)
                    }
                }
                .listRowBackground(Color.clear)
                .listRowInsets(EdgeInsets(top: 8, leading: 0, bottom: 8, trailing: 0))
            } header: {
                Text("Color scheme")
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
                Text("Themes")
            }
            Section {
                SettingsSymbolToggle(
                    symbol: "desktopcomputer",
                    label: "Sync computer theme",
                    subtitle: "Use custom colors and layout set on your connected computer.",
                    isOn: Binding(get: { model.syncHostTheme }, set: { model.setSyncHostTheme($0) })
                )
            } header: {
                Text("Computer theme")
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
                    .listRowBackground(palette.groupedCard.color)
                } header: {
                    Text("Agent theme")
                }
            }
            textSection
            terminalSection
            codeSection
        }
        .task { await model.loadHostAppearance() }
    }

    private func modeCard(_ mode: SettingsThemeMode) -> some View {
        let selected = model.themeMode == mode
        let label = mode == .system ? "System" : (mode == .light ? "Light" : "Dark")
        return Button { model.setThemeMode(mode) } label: {
            VStack(spacing: 8) {
                SettingsSchemePreview(mode: mode, light: model.lightThemeID, dark: model.darkThemeID)
                Text(label)
                    .font(.body)
                    .foregroundStyle(selected ? palette.foreground.color : palette.foregroundMuted.color)
            }
            .frame(maxWidth: .infinity)
            .padding(8)
            .background(selected ? palette.rowSelected.color : palette.groupedCard.color, in: RoundedRectangle(cornerRadius: 16))
            .overlay { RoundedRectangle(cornerRadius: 16).strokeBorder(selected ? palette.focus.color : palette.border.color, lineWidth: selected ? 2 : 1) }
        }
        .buttonStyle(.plain)
        .accessibilityLabel(label + " appearance")
        .accessibilityAddTraits(selected ? [.isButton, .isSelected] : .isButton)
    }

    private func themeCard(_ option: SettingsThemeOption) -> some View {
        let lightOn = model.lightThemeID == option.id
        let darkOn = model.darkThemeID == option.id
        return VStack(spacing: 8) {
            HStack(spacing: 8) {
                orb(option.id, appearance: .light, selected: lightOn)
                orb(option.id, appearance: .dark, selected: darkOn)
            }
            Button { model.selectBoth(option.id) } label: {
                Text(option.label)
                    .font(.body.weight(.medium))
                    .foregroundStyle(palette.foreground.color)
                    .lineLimit(1)
                    .frame(maxWidth: .infinity)
            }
            .buttonStyle(.plain)
            .accessibilityLabel(option.label + " theme")
            .accessibilityHint("Sets both light and dark appearances")
        }
        .padding(.vertical, 12)
        .padding(.horizontal, 8)
        .background(palette.groupedCard.color, in: RoundedRectangle(cornerRadius: 16))
        .overlay { RoundedRectangle(cornerRadius: 16).strokeBorder(palette.border.color, lineWidth: 1) }
    }

    private func orb(_ id: GoatThemePaletteID, appearance: SettingsThemeAppearance, selected: Bool) -> some View {
        let scheme: ColorScheme = appearance == .dark ? .dark : .light
        let swatch = id.previewSwatch(for: scheme)
        let label = optionLabel(id)
        return Button { model.selectTheme(id, appearance: appearance, active: activeAppearance) } label: {
            ZStack {
                Circle().fill(swatch.canvas.color)
                Circle().fill(swatch.accent.color.opacity(0.55))
                Circle().strokeBorder(selected ? palette.focus.color : Color.clear, lineWidth: 3)
                if selected {
                    Image(systemName: appearance == .light ? "sun.max" : "moon")
                        .font(.caption2.weight(.medium))
                        .foregroundStyle(palette.icon.color)
                        .padding(3)
                        .background(palette.groupedCard.color, in: Circle())
                        .overlay { Circle().strokeBorder(palette.border.color, lineWidth: 1) }
                        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .bottomTrailing)
                }
            }
            .frame(width: 56, height: 56)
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
            Text("Text")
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
            Text("Terminal")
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
            Text("Code & Diffs")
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
            HStack {
                Text(label).font(.body)
                Spacer()
                Text(valueLabel).font(.body).foregroundStyle(palette.foregroundMuted.color)
            }
            HStack(spacing: 8) {
                Image(systemName: "textformat.size.smaller").foregroundStyle(palette.iconMuted.color).accessibilityHidden(true)
                Slider(value: Binding(get: { value }, set: { newValue in
                    switch kind {
                    case .text: model.setBaseFontSize(Int(newValue.rounded()))
                    case .terminal: model.setTerminalFontSize(newValue)
                    case .code: model.setCodeFontSize(Int(newValue.rounded()))
                    }
                }), in: range, step: step)
                Image(systemName: "textformat.size.larger").foregroundStyle(palette.iconMuted.color).accessibilityHidden(true)
            }
        }
        .listRowBackground(palette.groupedCard.color)
    }
}

