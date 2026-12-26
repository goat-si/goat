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
/// Prompt suggestions stay hidden until a host answers (HostPromptSuggestionsSetting.tsx:67), and are read again when
/// the host the page writes to changes (its connect effect, :48-65).
public struct SettingsKeyboardPage: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Bindable private var model: SettingsKeyboardPageModel
    private let promptSuggestionsHost: (@MainActor () -> String?)?
    private let onOpen: (SettingsRouteRequest) -> Void

    public init(
        model: SettingsKeyboardPageModel,
        promptSuggestionsHost: (@MainActor () -> String?)? = nil,
        onOpen: @escaping (SettingsRouteRequest) -> Void = { _ in }
    ) {
        self.model = model
        self.promptSuggestionsHost = promptSuggestionsHost
        self.onOpen = onOpen
    }

    public func open(_ request: SettingsRouteRequest) { onOpen(request) }

    /// The switch goes with its host: a late answer from a computer that is gone shows nothing.
    var promptSuggestions: SettingsPromptSuggestionsState? {
        if let promptSuggestionsHost, promptSuggestionsHost() == nil { return nil }
        return model.promptSuggestions
    }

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
            if let suggestions = promptSuggestions {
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
        .task(id: promptSuggestionsHost?()) { await model.loadPromptSuggestions() }
    }
}

/// The composer prompt suggestions switch of the GOAT Bot home computer, else the first connected one
/// (RN HostPromptSuggestionsSetting.tsx:35-87), over subscribe_settings and update_settings.
@MainActor
final class LivePromptSuggestionsService: SettingsPromptSuggestionsServing {
    private let client: any GoatCoreClientProtocol
    private let machines: @MainActor () -> [SettingsMachineRecord]
    private let preferences: SettingsPreferences?
    /// The host and value on screen. A change goes to that host.
    private var shown: (environmentID: String, state: SettingsPromptSuggestionsState)?
    /// Changes with every load. A write that outlives a load no longer decides what is on screen.
    private var generation = 0

    init(
        client: any GoatCoreClientProtocol, machines: @escaping @MainActor () -> [SettingsMachineRecord],
        preferences: SettingsPreferences? = nil
    ) {
        self.client = client
        self.machines = machines
        self.preferences = preferences
    }

    var targetID: String? {
        ClientHostNotificationSettings.target(in: machines(), preferredID: preferences?.document.goatBotEnvironmentId)
    }

    func load() async -> SettingsPromptSuggestionsState? {
        shown = nil
        generation += 1
        let loading = generation
        guard let environmentID = targetID, let live = try? await mobileLiveClient(client),
              let state = await live.readPromptSuggestions(environmentID: environmentID) else { return nil }
        guard loading == generation else { return shown?.state }
        shown = (environmentID, state)
        return state
    }

    func setEnabled(_ enabled: Bool) async -> SettingsPromptSuggestionsState {
        guard let shown else {
            return SettingsPromptSuggestionsState(enabled: !enabled, canWrite: false, error: Self.notSaved)
        }
        let writing = generation
        var next = shown.state
        do {
            let live = try await mobileLiveClient(client)
            next.enabled = try await live.writePromptSuggestions(enabled, environmentID: shown.environmentID)
            next.error = nil
        } catch {
            next.error = SettingsHostErrorText.message(error)
        }
        guard writing == generation else {
            // Another host is on screen, or none yet: this answer must not make the old one editable again.
            next.canWrite = false
            next.error = nil
            return self.shown?.state ?? next
        }
        self.shown = (shown.environmentID, next)
        return next
    }

    private static var notSaved: String {
        SettingsL10n.pair(en: "The computer did not save the setting.", ko: "컴퓨터에 설정을 저장하지 못했습니다.")
    }
}

extension LiveGoatCoreClient {
    /// One settings read, or nil when the host does not answer. An absent value is on, the host's default
    /// (packages/client-runtime/src/goat2/notificationsMethods.ts:78).
    func readPromptSuggestions(environmentID: String, timeout: Duration = .milliseconds(1500)) async -> SettingsPromptSuggestionsState? {
        guard let socketID = try? requireAttachedSocket(for: environmentID),
              let session = frames.memory.session(environmentID, socketID: socketID),
              let updates = try? frames.memory.subscribe(
                  session, bridge: bridge, topic: "subscribe_settings", response: "settings", timeout: timeout,
                  decode: { frame -> Bool in
                      guard let settings = frame["settings"] as? [String: Any] else {
                          throw GoatCoreError.rpcFailure(message: "Missing settings payload.")
                      }
                      return (settings["promptSuggestions"] as? Bool) ?? true
                  }
              ) else { return nil }
        do {
            for try await enabled in updates {
                let canWrite = frames.botSettings.snapshot(for: environmentID).canWriteSettings(connected: true)
                return SettingsPromptSuggestionsState(enabled: enabled, canWrite: canWrite, error: nil)
            }
        } catch {
            return nil
        }
        return nil
    }

    func writePromptSuggestions(_ enabled: Bool, environmentID: String) async throws -> Bool {
        guard frames.botSettings.snapshot(for: environmentID).canWriteSettings(connected: true) else {
            throw GoatCoreError.rpcFailure(message: GoatL10n.sourceText("This phone does not have permission to change settings on this computer."))
        }
        let raw = try await performCanonicalRPC(
            environmentID: environmentID, method: "update_settings",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(["promptSuggestions": enabled]),
            clientRequestID: UUID().uuidString
        )
        let settings = LiveGoatCoreClientProjections.parseJSONObject(raw)?["settings"] as? [String: Any]
        return (settings?["promptSuggestions"] as? Bool) ?? enabled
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

