import SwiftUI

/// One app: account, computer, state in words, and what can be done from here.
struct ConnectAppsPageView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Environment(\.dismiss) private var dismiss
    @Bindable var model: SettingsBotConnectorsModel
    let page: ConnectAppsPage
    let canOpenSettings: Bool
    /// Closes this sheet first, then runs the step, so two sheets never fight over the screen.
    let leaveAnd: (@escaping @MainActor () -> Void) -> Void
    let act: (ConnectApp) -> Void
    let openSettings: (SettingsRouteName) -> Void
    @State private var asksToSignOut = false

    private var language: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }
    private var computer: String { model.computerName(language) }
    private func t(_ text: ConnectAppsText) -> String { text.string(language) }

    private var app: ConnectApp? {
        let id = switch page { case .detail(let id), .addOnComputer(let id): id }
        return model.connectApps.apps.first { $0.id == id }
    }

    var body: some View {
        Group {
            if let app {
                switch page {
                case .detail: detail(app)
                case .addOnComputer: addOnComputer(app)
                }
            } else {
                // The app left the computer while its page was open.
                Color.clear.onAppear { dismiss() }
            }
        }
        .presentationDetents([.large])
    }

    // MARK: Details

    private func detail(_ app: ConnectApp) -> some View {
        ConnectAppsSheetFrame(brandID: app.brandID, title: app.name, onClose: { dismiss() }) {
            ConnectAppsBodyText(text: ConnectAppsWords.about(app, locale: language))
            facts(app)
            if app.action == .reviewAccess, let tools = app.connector.map({ model.toolsToAllow($0.id) }), !tools.isEmpty { ConnectAppsToolList(tools: tools) }
            if let approval = approval(app) { SettingsConnectorApprovalRow(model: model, approval: approval) }
            if app.asksToSignIn, app.state != .connecting { ConnectAppsBodyText(text: t(.signedOutHint)) }
            if app.isInstalled, !app.isChannel {
                ConnectAppsBodyText(text: ConnectAppsText.removeOnComputer.format(language, computer))
            }
            if let error = model.error {
                Text(error).goatScaledFont(size: 14).foregroundStyle(palette.danger.color).fixedSize(horizontal: false, vertical: true)
            }
        } footer: {
            buttons(app)
        }
        .confirmationDialog(ConnectAppsText.signOutTitle.format(language, app.name), isPresented: $asksToSignOut, titleVisibility: .visible) {
            Button(t(.signOut), role: .destructive) {
                guard let id = app.connector?.id else { return }
                Task { await model.perform(.revokeOAuth(server: id)) }
            }
        } message: {
            Text(ConnectAppsText.signOutBody.format(language, computer))
        }
    }

    private func facts(_ app: ConnectApp) -> some View {
        VStack(alignment: .leading, spacing: 14) {
            fact(t(.detailStatus), statusText(app))
            if let accounts = app.connector?.accounts, !accounts.isEmpty {
                fact(t(.detailAccount), accounts.map { account in
                    account.email ?? account.givenName ?? t(.defaultAccount)
                }.joined(separator: "\n"))
            }
            fact(t(.detailComputer), computer)
        }
        .padding(16)
        .frame(maxWidth: .infinity, alignment: .leading)
        .goatCardStyle(palette, radius: GoatTokens.Radius.expandedCard)
    }

    private func fact(_ title: String, _ value: String) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(title).goatScaledFont(size: 13).foregroundStyle(palette.foregroundMuted.color)
            Text(value).goatScaledFont(size: 15, weight: .medium).foregroundStyle(palette.foreground.color).fixedSize(horizontal: false, vertical: true)
        }
        .accessibilityElement(children: .combine)
    }

    private func statusText(_ app: ConnectApp) -> String {
        switch app.note {
        case .approvalExpired: return ConnectAppsText.approvalExpired.format(language, computer)
        case .turnedOff: return t(.stateOff)
        case .needsProviderApproval: return ConnectAppsText.stateNeedsApproval.format(language, app.name)
        case .notReleased: return t(.stateNotReleased)
        case .aiChanged: return t(.stateAIChanged)
        case .finishOnComputer where app.connector != nil && app.state != .needsReconsent:
            return [app.connector?.healthDetail, ConnectAppsText.signInOnComputer.format(language, computer)].compactMap(\.self).joined(separator: "\n")
        default: break
        }
        switch app.state {
        case .notConnected, .cancelled: return t(app.hostState == .needsSignIn ? .stateNeedsSignIn : .stateNotConnected)
        case .connecting: return t(.actionConnecting)
        case .connected: return t(.actionConnected)
        case .needsSignIn: return t(.stateNeedsSignIn)
        case .failed: return app.connector?.healthDetail ?? t(.stateFailed)
        case .pendingApproval: return t(.statePending)
        case .needsReconsent: return t(.stateReconsent)
        }
    }

    private func approval(_ app: ConnectApp) -> SettingsConnectorApproval? {
        guard app.action == .reviewApproval, case let .detailed(_, _, _, approvals, _, _) = model.snapshot else { return nil }
        return approvals.first { approval in
            guard approval.connectorID == app.connector?.id, case .install = approval.details else { return false }
            return true
        }
    }

    @ViewBuilder
    private func buttons(_ app: ConnectApp) -> some View {
        let connector = app.connector
        switch app.action {
        case .connect, .signInAgain, .retry, .setUpClient:
            if model.canStartOAuth {
                primary(ConnectAppsWords.button(app)) { leaveAnd { act(app) } }
            } else {
                ConnectAppsBodyText(text: t(.signInUnavailable))
            }
        case .install, .confirmAI: primary(ConnectAppsWords.button(app)) { leaveAnd { act(app) } }
        case .turnOn: primary(.actionTurnOn) { act(app) }
        case .reviewAccess:
            primary(.allowChange) {
                guard let connector else { return }
                Task { await model.allowTools(connector.id) }
            }
        case .openChannels: primary(.openChannels) { leaveAnd { openSettings(.settingsChannels) } }
        case .openSourceControl: primary(.openSourceControl) { leaveAnd { openSettings(.settingsEnvironmentSourceControl) } }
        case .addOnComputer: ConnectAppsBodyText(text: ConnectAppsText.addStepOpen.format(language, computer))
        case .reviewApproval, .details:
            if app.isUnavailable { EmptyView() } else if app.note == .approvalExpired || app.note == .finishOnComputer { primary(.refreshList) { Task { await model.refresh(preservingSnapshotOnFailure: true) } } }
        }
        if let connector {
            HStack(spacing: 8) {
                // An app that is closed now can still hold an older sign-in, and that one must be able to end.
                let isSignedInButClosed = connector.isSignedIn && (app.isUnavailable || app.note == .aiChanged)
                if app.hostState == .connected || app.action == .confirmAI || isSignedInButClosed, app.signInMode != .unavailable {
                    if app.action != .signInAgain, model.canSignIn(connector.id) { quiet(.actionSignInAgain) { leaveAnd { Task { await model.signIn(to: connector.id) } } } }
                    quiet(.signOut) { asksToSignOut = true }
                }
                if connector.enabled, app.state != .pendingApproval, connector.onboardingState != "failed" {
                    quiet(.turnOff) { Task { await model.toggle(connector) } }
                }
            }
            .disabled(model.busy)
            if app.canChangeClient, connector.enabled, model.canStartOAuth, !app.isUnavailable, app.state != .pendingApproval {
                quiet(.changeClient) { leaveAnd { model.showGoogleSetup(connector.id) } }
            }
            if canOpenSettings, app.isInstalled {
                quiet(.botAccess) { leaveAnd { openSettings(.settingsConnectors) } }
            }
        }
    }

    private func primary(_ title: ConnectAppsText, action: @escaping () -> Void) -> some View {
        ConnectAppsPrimaryButton(title: t(title), isEnabled: !model.busy, isWorking: false, action: action)
    }

    private func quiet(_ title: ConnectAppsText, action: @escaping () -> Void) -> some View {
        Button(action: action) { ConnectAppsPill(title: t(title)) }.buttonStyle(.plain)
    }

    // MARK: Add on the computer

    private func addOnComputer(_ app: ConnectApp) -> some View {
        ConnectAppsSheetFrame(brandID: app.brandID, title: ConnectAppsText.addTitle.format(language, app.name), onClose: { dismiss() }) {
            ConnectAppsBodyText(text: app.isMacOnly ? t(.addMacOnly) : ConnectAppsText.addBody.format(language, computer))
            ConnectAppsSteps(steps: [
                ConnectAppsText.addStepOpen.format(language, computer), ConnectAppsText.addStepSettings.format(language, app.name), t(.addStepReturn),
            ])
        } footer: {
            primary(.refreshList) {
                Task {
                    await model.refresh(preservingSnapshotOnFailure: true)
                    if model.error == nil { dismiss() }
                }
            }
        }
    }
}
