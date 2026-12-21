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
                ForEach(model.choices) { choice in
                    SettingsMarkedChoiceRow(choice: choice) { model.select(choice.id) }
                }
            } header: {
                Text("Return key")
                    .font(.footnote.weight(.medium))
                    .foregroundStyle(palette.foregroundMuted.color)
                    .textCase(nil)
            } footer: {
                Text(model.footer)
                    .font(.footnote)
                    .foregroundStyle(palette.foregroundMuted.color)
            }
            if let suggestions = model.promptSuggestions {
                Section {
                    // RN HostPromptSuggestionsSetting.tsx:91-98 renders no leading icon on Prompt suggestions.
                    SettingsSymbolToggle(
                        symbol: nil,
                        label: "Prompt suggestions",
                        subtitle: "After a reply, show a likely next prompt above the empty composer. Tap it to fill the composer; it is never sent for you.",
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
                    Text("Composer")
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
            choices: model.choices,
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
            sectionTitle: model.sectionTitle,
            footer: model.footer,
            choices: model.choices,
            select: model.select
        )
    }
}

