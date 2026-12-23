import SwiftUI

/// Connect Apps: every app a computer can connect, its state, and the one thing to do next.
struct ConnectAppsSheet: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Environment(\.dismiss) private var dismiss
    @Bindable var model: SettingsBotConnectorsModel
    /// Leaves the sheet, then opens a Settings page. Nil where Settings cannot be opened.
    var openSettings: ((SettingsRouteName) -> Void)?
    /// Previews and pictures start with these.
    var query = ""
    var showsInstalled = false
    var refreshesOnAppear = true

    @State private var text = ""
    @State private var topic: ConnectAppsTopic?
    @State private var installedOnly = false
    @State private var page: ConnectAppsPage?
    @State private var afterPage: (@MainActor () -> Void)?

    private var language: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }
    private func t(_ text: ConnectAppsText) -> String { text.string(language) }

    var body: some View {
        let projection = model.connectApps
        VStack(spacing: 0) {
            ConnectAppsHeader(
                connectedCount: projection.connectedCount, hasInstalledApps: !projection.installed.isEmpty,
                showsDot: projection.showsReauthDot, showsInstalled: $installedOnly, onClose: { dismiss() }
            )
            ScrollView {
                VStack(alignment: .leading, spacing: 20) {
                    ConnectAppsComputerRow(model: model)
                    content(projection)
                }
                .padding(.bottom, 16)
            }
            .scrollDismissesKeyboard(.interactively)
            .refreshable { await model.refresh() }
        }
        .background(palette.sheet.color.ignoresSafeArea())
        .safeAreaInset(edge: .bottom, spacing: 0) {
            if !projection.apps.isEmpty { ConnectAppsSearchBar(text: $text) }
        }
        .presentationDragIndicator(.visible)
        .sheet(item: $page, onDismiss: runAfterPage) { page in
            ConnectAppsPageView(model: model, page: page, canOpenSettings: openSettings != nil) { next in
                afterPage = next
                self.page = nil
            } act: { app in
                perform(app)
            } openSettings: { name in
                leave(for: name)
            }
            .environment(\.goatPalette, palette)
            .environment(\.locale, language)
        }
        .connectorSignInSheets(model, isActive: page == nil, openChangeAI: openSettings == nil ? nil : { leave(for: .settingsGoatBot) })
        .task {
            if text.isEmpty { text = query }
            if showsInstalled { installedOnly = true }
            if refreshesOnAppear { await model.refresh() }
        }
        .onChange(of: projection.installed.isEmpty) { _, isEmpty in if isEmpty { installedOnly = false } }
        .onChange(of: projection.topics) { _, topics in if let topic, !topics.contains(topic) { self.topic = nil } }
    }

    @ViewBuilder
    private func content(_ projection: ConnectAppsProjection) -> some View {
        if let notice = model.signIn.notice {
            ConnectAppsNoticeCard(model: model, notice: notice).padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
        }
        if model.snapshot == .noComputer {
            ConnectAppsMessage(
                symbol: "desktopcomputer", title: t(.noComputerTitle), message: t(.noComputerBody),
                button: openSettings == nil ? nil : t(.openComputers)
            ) { leave(for: .settingsEnvironments) }
        } else if projection.apps.isEmpty {
            emptyContent
        } else {
            if let error = model.error, model.signIn.notice == nil {
                ConnectAppsInlineError(message: error) { Task { await model.refresh() } }
            }
            if installedOnly {
                list(title: t(.connectedTitle), projection.installed.filter { ConnectAppsSearch.matches(text, in: ConnectAppsWords.search($0, locale: language)) })
            } else {
                if projection.topics.count > 1 { ConnectAppsTopicChips(topics: projection.topics, selection: $topic) }
                if topic == nil, ConnectAppsSearch.key(text).isEmpty {
                    ForEach(projection.sections) { section in list(title: t(ConnectAppsWords.section(section.kind)), section.apps) }
                } else {
                    list(title: nil, projection.matching(text, topic: topic) { ConnectAppsWords.search($0, locale: language) })
                }
            }
        }
    }

    @ViewBuilder
    private var emptyContent: some View {
        let computer = model.selectedComputer
        if model.snapshot == nil, model.error == nil {
            ConnectAppsSkeleton()
        } else if let computer, !computer.connected {
            ConnectAppsMessage(
                symbol: "desktopcomputer.trianglebadge.exclamationmark", title: ConnectAppsText.offlineTitle.format(language, computer.label),
                message: t(.offlineBody), button: t(.actionRetry)
            ) { Task { await model.refresh() } }
        } else if let error = model.error {
            ConnectAppsMessage(symbol: "exclamationmark.triangle", title: t(.errorTitle), message: error, button: t(.actionRetry)) {
                Task { await model.refresh() }
            }
        } else {
            ConnectAppsMessage(
                symbol: "square.grid.2x2", title: t(.emptyTitle), message: ConnectAppsText.emptyBody.format(language, model.computerName(language)),
                button: t(.actionRetry)
            ) { Task { await model.refresh() } }
        }
    }

    @ViewBuilder
    private func list(title: String?, _ apps: [ConnectApp]) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            if let title {
                Text(title)
                    .goatScaledFont(size: 14, weight: .semibold)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding + 4)
                    .accessibilityAddTraits(.isHeader)
            }
            if apps.isEmpty {
                ConnectAppsMessage(
                    symbol: "magnifyingglass", title: ConnectAppsText.noResultsTitle.format(language, text.trimmingCharacters(in: .whitespacesAndNewlines)),
                    message: t(.noResultsBody), button: t(.showAll)
                ) { text = ""; topic = nil; installedOnly = false }
            } else {
                VStack(spacing: 0) {
                    ForEach(apps) { app in
                        ConnectAppsRow(app: app, isBusy: model.busy, onOpen: { page = .detail(app.id) }, onAct: { perform(app) })
                    }
                }
                .padding(.vertical, 6)
                .goatCardStyle(palette, radius: GoatTokens.Radius.expandedCard)
                .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
            }
        }
    }

    /// Every button ends here, so each one does what it says or explains what is missing.
    private func perform(_ app: ConnectApp) {
        switch app.action {
        case .connect, .signInAgain, .retry:
            guard let id = app.connector?.id else { return }
            guard model.canStartOAuth else { page = .detail(app.id); return }
            Task { await model.signIn(to: id) }
        case .setUpClient:
            guard let id = app.connector?.id else { return }
            model.showGoogleSetup(id)
        case .install: Task { await model.install(app) }
        case .confirmAI:
            guard let id = app.connector?.id else { return }
            model.askForGoogleConsent(id, signsIn: false)
        case .turnOn:
            guard let connector = app.connector else { return }
            Task { await model.toggle(connector) }
        case .openChannels: leave(for: .settingsChannels)
        case .openSourceControl: leave(for: .settingsEnvironmentSourceControl)
        case .addOnComputer: page = .addOnComputer(app.id)
        case .reviewApproval, .reviewAccess, .details: page = .detail(app.id)
        }
    }

    private func leave(for name: SettingsRouteName) {
        guard let openSettings else { return }
        openSettings(name)
        dismiss()
    }

    private func runAfterPage() {
        let next = afterPage
        afterPage = nil
        next?()
    }
}

/// A second sheet over the list.
enum ConnectAppsPage: Identifiable, Equatable {
    case detail(String)
    case addOnComputer(String)

    var id: String {
        switch self {
        case .detail(let id): "detail:" + id
        case .addOnComputer(let id): "add:" + id
        }
    }
}

extension SettingsBotConnectorsModel {
    /// The computer on screen, or "Computer" when the client does not name one (previews).
    func computerName(_ locale: Locale) -> String { selectedComputer?.label ?? ConnectAppsText.detailComputer.string(locale) }
}
