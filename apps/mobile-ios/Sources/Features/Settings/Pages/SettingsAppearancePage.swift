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
                sectionHeader(SettingsL10n.pair(en: "Color scheme", ko: "색상 모드", locale: effectiveLocale))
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
                sectionHeader(SettingsL10n.pair(en: "Themes", ko: "테마", locale: effectiveLocale))
            }
            Section {
                SettingsSymbolToggle(
                    symbol: "desktopcomputer",
                    label: SettingsL10n.pair(en: "Sync computer theme", ko: "컴퓨터 테마 동기화", locale: effectiveLocale),
                    subtitle: SettingsL10n.pair(en: "Use custom colors and layout set on your connected computer.", ko: "연결된 컴퓨터에 설정된 사용자 지정 색상 및 레이아웃을 사용합니다.", locale: effectiveLocale),
                    isOn: Binding(get: { model.syncHostTheme }, set: { model.setSyncHostTheme($0) })
                )
            } header: {
                sectionHeader(SettingsL10n.pair(en: "Computer theme", ko: "컴퓨터 테마", locale: effectiveLocale))
            }
            SettingsAppearanceAccessibilitySection(model: model, locale: effectiveLocale)
            if model.showsAgentThemeReset {
                Section {
                    Button { Task { await model.resetAgentTheme() } } label: {
                        VStack(alignment: .leading, spacing: 2) {
                            Text(SettingsL10n.pair(en: "Reset to default", ko: "기본값으로 재설정", locale: effectiveLocale)).font(.body).foregroundStyle(palette.foreground.color)
                            Text(SettingsL10n.pair(en: "Removes the theme and layout an agent set on this machine.", ko: "에이전트가 이 기기에 설정한 테마와 레이아웃을 제거합니다.", locale: effectiveLocale))
                                .font(.subheadline)
                                .foregroundStyle(palette.foregroundMuted.color)
                        }
                        .frame(maxWidth: .infinity, alignment: .leading)
                    }
                    .buttonStyle(.plain)
                    .listRowBackground(palette.card.color)
                } header: {
                    sectionHeader(SettingsL10n.pair(en: "Agent theme", ko: "에이전트 테마", locale: effectiveLocale))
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
        .accessibilityLabel(Self.spokenMode(label, effectiveLocale))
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
            .accessibilityLabel(Self.spokenTheme(option.label, nil, effectiveLocale))
            .accessibilityHint(GoatL10n.sourceText("Sets both light and dark appearances", locale: effectiveLocale))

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
        .accessibilityLabel(Self.spokenTheme(label, appearance, effectiveLocale))
        .accessibilityHint(
            appearance == .light
                ? GoatL10n.sourceText("Sets the light appearance only", locale: effectiveLocale)
                : GoatL10n.sourceText("Sets the dark appearance only", locale: effectiveLocale)
        )
        .accessibilityAddTraits(selected ? [.isButton, .isSelected] : .isButton)
    }

    nonisolated static func spokenMode(_ name: String, _ locale: Locale) -> String {
        GoatL10n.sourceText("\(name) appearance", locale: locale)
    }

    /// Without an appearance the card sets the theme for both.
    nonisolated static func spokenTheme(_ name: String, _ appearance: SettingsThemeAppearance?, _ locale: Locale) -> String {
        switch appearance {
        case .light: GoatL10n.sourceText("\(name) light theme", locale: locale)
        case .dark: GoatL10n.sourceText("\(name) dark theme", locale: locale)
        case nil: GoatL10n.sourceText("\(name) theme", locale: locale)
        }
    }

    private func optionLabel(_ id: GoatThemePaletteID) -> String {
        model.themeOptions.first { $0.id == id }?.label ?? id.displayName
    }

    private var textSection: some View {
        Section {
            SettingsTextPreview(fontSize: model.baseFontSize)
            fontSlider(.text)
            SettingsSymbolToggle(symbol: "plusminus", label: SettingsL10n.pair(en: "Render math", ko: "수식 렌더링", locale: effectiveLocale), isOn: Binding(
                get: { model.mathRenderingEnabled },
                set: { model.setMathRenderingEnabled($0) }
            ))
        } header: {
            sectionHeader(SettingsL10n.pair(en: "Text", ko: "텍스트", locale: effectiveLocale))
        }
    }

    private var terminalSection: some View {
        Section {
            SettingsTerminalPreview(fontSize: model.terminalFontSize)
            SettingsSymbolToggle(symbol: "terminal", label: SettingsL10n.pair(en: "Custom font size", ko: "사용자 지정 글꼴 크기", locale: effectiveLocale), isOn: Binding(
                get: { model.terminalFontSizeCustom },
                set: { model.setTerminalFontCustom($0) }
            ))
            if model.terminalFontSizeCustom {
                fontSlider(.terminal)
            }
        } header: {
            sectionHeader(SettingsL10n.pair(en: "Terminal", ko: "터미널", locale: effectiveLocale))
        }
    }

    private var codeSection: some View {
        Section {
            SettingsCodePreview(fontSize: model.codeFontSize, wordBreak: model.codeWordBreak)
            SettingsSymbolToggle(
                symbol: "chevron.left.forwardslash.chevron.right",
                label: SettingsL10n.pair(en: "Custom font size", ko: "사용자 지정 글꼴 크기", locale: effectiveLocale),
                isOn: Binding(get: { model.codeFontSizeCustom }, set: { model.setCodeFontCustom($0) })
            )
            if model.codeFontSizeCustom {
                fontSlider(.code)
            }
            SettingsSymbolToggle(symbol: "text.word.spacing", label: SettingsL10n.pair(en: "Word break", ko: "자동 줄 바꿈", locale: effectiveLocale), isOn: Binding(
                get: { model.codeWordBreak },
                set: { model.setCodeWordBreak($0) }
            ))
        } header: {
            sectionHeader(SettingsL10n.pair(en: "Code & Diffs", ko: "코드 및 변경사항", locale: effectiveLocale))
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
            label = SettingsL10n.pair(en: "Text size", ko: "텍스트 크기", locale: effectiveLocale)
            valueLabel = model.baseFontSizeLabel
            value = Double(model.baseFontSize)
            range = 11...22
            step = 1
        case .terminal:
            label = SettingsL10n.pair(en: "Font size", ko: "글꼴 크기", locale: effectiveLocale)
            valueLabel = model.terminalFontSizeLabel
            value = model.terminalFontSize
            range = 6...14
            step = 0.5
        case .code:
            label = SettingsL10n.pair(en: "Font size", ko: "글꼴 크기", locale: effectiveLocale)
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

/// Keep or Undo for a look an agent just applied on the computer (RN HostAppearanceReviewBanner). It leaves by itself at
/// the deadline, when the computer puts the previous look back.
struct HostThemeReviewBanner: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Environment(\.dynamicTypeSize) private var dynamicTypeSize
    let review: HostLook.Review
    let isAnswering: Bool
    let error: String?
    let onAnswer: (_ keep: Bool) -> Void

    private var effectiveLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }
    private var title: String { SettingsL10n.pair(en: "Keep this look?", ko: "이 모양을 유지할까요?", locale: effectiveLocale) }

    var body: some View {
        TimelineView(.periodic(from: .now, by: 1)) { context in
            let seconds = review.secondsLeft(at: context.date)
            if seconds > 0 { card(seconds: seconds) }
        }
        .onAppear {
            guard review.secondsLeft(at: .now) > 0 else { return }
            AccessibilityNotification.Announcement(title).post()
        }
    }

    private func card(seconds: Int) -> some View {
        let stacked = dynamicTypeSize.isAccessibilitySize
        let layout = stacked ? AnyLayout(VStackLayout(alignment: .leading, spacing: 12)) : AnyLayout(HStackLayout(spacing: 12))
        return layout {
            VStack(alignment: .leading, spacing: 2) {
                Text(title)
                    .goatFont(.body, emphasized: true)
                    .foregroundStyle(palette.foreground.color)
                Text(error ?? detail(seconds: seconds))
                    .goatFont(.caption, tabularDigits: true)
                    .foregroundStyle(error == nil ? palette.foregroundMuted.color : palette.danger.color)
                    .fixedSize(horizontal: false, vertical: true)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            HStack(spacing: 8) {
                button(GoatL10n.string(.actionUndo, locale: effectiveLocale), keep: false)
                button(SettingsL10n.pair(en: "Keep", ko: "유지", locale: effectiveLocale), keep: true)
            }
            .disabled(isAnswering)
        }
        .padding(12)
        .background(palette.card.color, in: RoundedRectangle(cornerRadius: GoatTokens.Radius.card, style: .continuous))
        .overlay {
            RoundedRectangle(cornerRadius: GoatTokens.Radius.card, style: .continuous).strokeBorder(palette.border.color, lineWidth: 1)
        }
        .frame(maxWidth: 560)
        .padding(.horizontal, 12)
        .padding(.top, 8)
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("host-appearance-review")
    }

    private func detail(seconds: Int) -> String {
        let name = review.themeName ?? SettingsL10n.pair(en: "The layout change", ko: "레이아웃 변경", locale: effectiveLocale)
        return SettingsL10n.pair(
            en: "\(name) goes back in \(seconds)s unless you keep it.",
            ko: "유지하지 않으면 \(seconds)초 후 \(name)이(가) 되돌아갑니다.",
            locale: effectiveLocale
        )
    }

    private func button(_ label: String, keep: Bool) -> some View {
        Button { onAnswer(keep) } label: {
            Text(label)
                .goatFont(.caption, emphasized: true)
                .foregroundStyle(keep ? palette.primaryForeground.color : palette.foreground.color)
                .padding(.horizontal, 14)
                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                .background(keep ? palette.primary.color : palette.groupedCard.color, in: Capsule())
                .contentShape(Capsule())
        }
        .buttonStyle(.plain)
        .accessibilityIdentifier(keep ? "host-appearance-keep" : "host-appearance-undo")
    }
}
