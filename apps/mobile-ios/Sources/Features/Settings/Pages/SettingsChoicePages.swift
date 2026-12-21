import SwiftUI

/// Language (RN SettingsLanguageRouteScreen.tsx:20-47). One section, no footer.
public struct SettingsLanguagePage: View {
    @Environment(\.locale) private var locale
    @Bindable private var model: SettingsLanguagePageModel
    private let onOpen: (SettingsRouteRequest) -> Void

    public init(model: SettingsLanguagePageModel, onOpen: @escaping (SettingsRouteRequest) -> Void = { _ in }) {
        self.model = model
        self.onOpen = onOpen
    }

    public func open(_ request: SettingsRouteRequest) { onOpen(request) }

    public var body: some View {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        SettingsChoicePage(
            title: SettingsRouteName.settingsLanguage.localizedTitle(locale: effectiveLocale),
            footer: model.footer,
            choices: model.choices(locale: effectiveLocale),
            select: model.select
        )
    }
}

/// Keyboard return key (RN SettingsKeyboardRouteScreen.tsx:17-76).
/// Prompt suggestions stay hidden until a host answers (HostPromptSuggestionsSetting.tsx:67).
public struct SettingsKeyboardPage: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Bindable private var model: SettingsKeyboardPageModel
    private let onOpen: (SettingsRouteRequest) -> Void

    public init(model: SettingsKeyboardPageModel, onOpen: @escaping (SettingsRouteRequest) -> Void = { _ in }) {
        self.model = model
        self.onOpen = onOpen
    }

    public func open(_ request: SettingsRouteRequest) { onOpen(request) }

    public var body: some View {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        SettingsInsetList(title: SettingsRouteName.settingsKeyboard.localizedTitle(locale: effectiveLocale)) {
            Section {
                ForEach(model.choices(locale: effectiveLocale)) { choice in
                    SettingsMarkedChoiceRow(choice: choice) { model.select(choice.id) }
                }
            } header: {
                Text(SettingsL10n.pair(en: "Return key", ko: "Return 키", locale: effectiveLocale))
                    .font(.footnote.weight(.medium))
                    .foregroundStyle(palette.foregroundMuted.color)
                    .textCase(nil)
            } footer: {
                Text(model.localizedFooter(locale: effectiveLocale))
                    .font(.footnote)
                    .foregroundStyle(palette.foregroundMuted.color)
            }
            if let suggestions = model.promptSuggestions {
                Section {
                    // RN HostPromptSuggestionsSetting.tsx:91-98 renders no leading icon on Prompt suggestions.
                    SettingsSymbolToggle(
                        symbol: nil,
                        label: SettingsL10n.pair(en: "Prompt suggestions", ko: "프롬프트 제안", locale: effectiveLocale),
                        subtitle: SettingsL10n.pair(
                            en: "After a reply, show a likely next prompt above the empty composer. Tap it to fill the composer; it is never sent for you.",
                            ko: "응답 후 빈 입력창 위에 예상되는 다음 프롬프트를 표시합니다. 탭하면 입력창에 채워지며 자동으로 전송되지는 않습니다.",
                            locale: effectiveLocale
                        ),
                        isOn: Binding(
                            get: { suggestions.enabled },
                            set: { enabled in Task { await model.setPromptSuggestions(enabled) } }
                        )
                    )
                    .disabled(!suggestions.canWrite || model.savingPromptSuggestions)
                    .opacity(!suggestions.canWrite || model.savingPromptSuggestions ? 0.5 : 1)
                    if let error = suggestions.error {
                        SettingsSectionErrorBanner(text: error)
                            .listRowBackground(palette.card.color)
                    }
                } header: {
                    Text(SettingsL10n.pair(en: "Composer", ko: "입력창", locale: effectiveLocale))
                        .font(.footnote.weight(.medium))
                        .foregroundStyle(palette.foregroundMuted.color)
                        .textCase(nil)
                }
            }
        }
        .task { await model.loadPromptSuggestions() }
    }
}

/// Project grouping (RN SettingsProjectGroupingRouteScreen.tsx:17-80).
public struct SettingsProjectGroupingPage: View {
    @Environment(\.locale) private var locale
    @Bindable private var model: SettingsProjectGroupingPageModel
    private let onOpen: (SettingsRouteRequest) -> Void

    public init(model: SettingsProjectGroupingPageModel, onOpen: @escaping (SettingsRouteRequest) -> Void = { _ in }) {
        self.model = model
        self.onOpen = onOpen
    }

    public func open(_ request: SettingsRouteRequest) { onOpen(request) }

    public var body: some View {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        SettingsChoicePage(
            title: SettingsRouteName.settingsProjectGrouping.localizedTitle(locale: effectiveLocale),
            footer: model.footer,
            choices: model.choices(locale: effectiveLocale),
            select: model.select
        )
    }
}

/// Follow-ups (RN SettingsFollowUpRouteScreen.tsx:34-79). The footer is the iOS copy.
public struct SettingsFollowUpsPage: View {
    @Environment(\.locale) private var locale
    @Bindable private var model: SettingsFollowUpsPageModel
    private let onOpen: (SettingsRouteRequest) -> Void

    public init(model: SettingsFollowUpsPageModel, onOpen: @escaping (SettingsRouteRequest) -> Void = { _ in }) {
        self.model = model
        self.onOpen = onOpen
    }

    public func open(_ request: SettingsRouteRequest) { onOpen(request) }

    public var body: some View {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        SettingsChoicePage(
            title: SettingsRouteName.settingsFollowUp.localizedTitle(locale: effectiveLocale),
            sectionTitle: model.localizedSectionTitle(locale: effectiveLocale),
            footer: model.localizedFooter(locale: effectiveLocale),
            choices: model.choices(locale: effectiveLocale),
            select: model.select
        )
    }
}

