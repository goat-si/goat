import SwiftUI

/// Gives a page the in-app sign-in session, the browser, and the sheets a sign-in can need. A page under another one passes
/// isActive false, so a sheet shows once.
struct ConnectorSignInSheets: ViewModifier {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Environment(\.openURL) private var openURL
    @Bindable var model: SettingsBotConnectorsModel
    let isActive: Bool
    let openChangeAI: (() -> Void)?
    @State private var authorization = SettingsChannelAuthorization()
    @State private var opensChangeAI = false
    @State private var presence = ConnectorSheetPresence()

    func body(content: Content) -> some View {
        content
            .onAppear {
                let flow = model.signIn, scheme = model.callbackScheme
                flow.authorize = { [unowned flow, authorization, presence] url in
                    // A session that starts while a sheet still slides away has no screen to open on.
                    if flow.sheet == nil { await presence.waitUntilGone() }
                    return try await authorization.authorize(url, callbackScheme: scheme)
                }
                model.setOpenURL { url in
                    let accepted = await withCheckedContinuation { continuation in
                        openURL(url) { continuation.resume(returning: $0) }
                    }
                    if !accepted { throw GoatCoreError.rpcFailure(message: SettingsConnectorText.requestFailed.string()) }
                }
            }
            .onOpenURL { url in Task { await model.handleOAuthReturn(url) } }
            .sheet(item: Binding(
                get: { isActive ? model.signIn.sheet : nil },
                set: { if $0 == nil, isActive { Task { await model.closeSignInSheet() } } }
            ), onDismiss: {
                presence.isUp = false
                // The question is gone first, so the page opens where the person can see it.
                guard opensChangeAI else { return }
                opensChangeAI = false
                openChangeAI?()
            }) { sheet in
                Group {
                    switch sheet {
                    case .googleConsent(let id, _, let transfer, let signsIn):
                        // Another AI is another question, so its box starts empty again.
                        ConnectAppsGoogleConsentSheet(
                            model: model, connectorID: id, transfer: transfer, signsIn: signsIn,
                            onChangeAI: openChangeAI == nil || !model.canOpenSettingsPage(.settingsGoatBot) ? nil : {
                                opensChangeAI = true
                                Task { await model.closeSignInSheet() }
                            }
                        )
                        .id(transfer.consentKey)
                    case .allowTools(let id, let name): ConnectAppsAllowToolsSheet(model: model, connectorID: id, name: name)
                    case .googleSetup(let id, let name): ConnectAppsGoogleSetupSheet(model: model, connectorID: id, name: name)
                    case .guide(let attempt): ConnectAppsSignInGuideSheet(model: model, attempt: attempt)
                    }
                }
                .environment(\.goatPalette, palette)
                .environment(\.locale, GoatL10n.effectiveTypographyLocale(environmentLocale: locale))
                .onAppear { presence.isUp = true }
            }
    }
}

/// Whether a sheet of the sign-in is still on the screen, its closing animation included.
@MainActor
final class ConnectorSheetPresence {
    var isUp = false

    func waitUntilGone(atMost limit: Duration = .seconds(2)) async {
        let end = ContinuousClock.now + limit
        while isUp, ContinuousClock.now < end, !Task.isCancelled { try? await Task.sleep(for: .milliseconds(20)) }
    }
}

extension View {
    func connectorSignInSheets(_ model: SettingsBotConnectorsModel, isActive: Bool = true, openChangeAI: (() -> Void)? = nil) -> some View {
        modifier(ConnectorSignInSheets(model: model, isActive: isActive, openChangeAI: openChangeAI))
    }
}

struct ConnectAppsCheckboxStyle: ToggleStyle {
    func makeBody(configuration: Configuration) -> some View { Box(configuration: configuration) }

    private struct Box: View {
        @Environment(\.goatPalette) private var palette
        let configuration: ToggleStyle.Configuration
        var body: some View {
            Button { configuration.isOn.toggle() } label: {
                HStack(alignment: .top, spacing: 12) {
                    ZStack {
                        RoundedRectangle(cornerRadius: 7, style: .continuous).fill(configuration.isOn ? palette.primary.color : palette.card.color)
                        RoundedRectangle(cornerRadius: 7, style: .continuous).strokeBorder(configuration.isOn ? palette.primary.color : palette.iconMuted.color, lineWidth: 1.5)
                        if configuration.isOn { Image(systemName: "checkmark").font(.system(size: 13, weight: .bold)).foregroundStyle(palette.primaryForeground.color) }
                    }
                    .frame(width: 24, height: 24)
                    .accessibilityHidden(true)
                    configuration.label.multilineTextAlignment(.leading)
                    Spacer(minLength: 0)
                }
                .frame(minHeight: GoatTokens.Layout.minTouchTarget, alignment: .top)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityRepresentation { Toggle(isOn: configuration.$isOn) { configuration.label } }
        }
    }
}

/// Steps for a Google client of the person's own. It disappears once a computer brings GOAT's client (ConnectAppsSignInMode).
struct ConnectAppsGoogleSetupSheet: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Bindable var model: SettingsBotConnectorsModel
    let connectorID: String
    let name: String
    @State private var clientID = ""
    @State private var secret = ""

    var body: some View {
        let language = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        let computer = model.computerName(language)
        let typed = !clientID.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        let isValid = ConnectAppsGoogle.isClientID(clientID)
        ConnectAppsSheetFrame(
            brandID: connectorID, title: ConnectAppsText.googleTitle.string(language), onClose: { Task { await model.closeSignInSheet() } }
        ) {
            ConnectAppsBodyText(text: ConnectAppsText.googleBody.format(language, name))
            ConnectAppsSteps(steps: [
                ConnectAppsText.googleStepProject.format(language, name), ConnectAppsText.googleStepTester.string(language),
                ConnectAppsText.googleStepClient.string(language), ConnectAppsText.googleStepPaste.string(language),
            ])
            Link(destination: ConnectAppsGoogle.console) { ConnectAppsPill(title: ConnectAppsText.googleOpenConsole.string(language)) }
            VStack(alignment: .leading, spacing: 8) {
                TextField(ConnectAppsText.googleClientID.string(language), text: $clientID)
                    .connectAppsCodeField()
                if typed, !isValid {
                    Text(ConnectAppsText.googleInvalidID.string(language))
                        .goatScaledFont(size: 13).foregroundStyle(palette.danger.color).fixedSize(horizontal: false, vertical: true)
                }
                SecureField(ConnectAppsText.googleClientSecret.string(language), text: $secret)
                    .connectAppsCodeField()
            }
            if let error = model.error {
                Text(error).goatScaledFont(size: 14).foregroundStyle(palette.danger.color).fixedSize(horizontal: false, vertical: true)
            }
            ConnectAppsBodyText(text: [
                ConnectAppsText.googlePerApp.format(language, name), ConnectAppsText.googleStoredNote.format(language, computer),
                ConnectAppsText.googleTestNote.string(language),
            ].joined(separator: "\n"))
        } footer: {
            ConnectAppsPrimaryButton(
                title: ConnectAppsText.googleSave.string(language),
                isEnabled: isValid && !secret.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty && !model.busy, isWorking: model.busy
            ) {
                Task {
                    guard await model.saveGoogleClient(connectorID, clientID: clientID, secret: secret) else { return }
                    secret = ""
                    await model.signIn(to: connectorID)
                    model.closeGoogleSetup(connectorID)
                }
            }
            Button {
                Task {
                    model.closeGoogleSetup(connectorID)
                    await model.signIn(to: connectorID)
                }
            } label: { ConnectAppsPill(title: ConnectAppsText.googleAlreadySaved.string(language)) }
            .buttonStyle(.plain)
            .disabled(model.busy)
        }
    }
}

/// For a computer that takes the sign-in on its own 127.0.0.1: open the page, then bring its last address back.
struct ConnectAppsSignInGuideSheet: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Bindable var model: SettingsBotConnectorsModel
    let attempt: SettingsConnectorSignInAttempt
    @State private var address = ""

    var body: some View {
        let language = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        let isEmpty = address.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        ConnectAppsSheetFrame(
            brandID: attempt.connectorID, title: ConnectAppsText.guideTitle.format(language, attempt.name),
            onClose: { Task { await model.closeSignInSheet() } }
        ) {
            ConnectAppsBodyText(text: ConnectAppsText.guideBody.format(language, model.computerName(language)))
            ConnectAppsSteps(steps: [ConnectAppsText.guideStepOpen, .guideStepCopy, .guideStepPaste].map { $0.string(language) })
            Button { Task { await model.openGuidePage() } } label: { ConnectAppsPill(title: ConnectAppsText.guideOpen.string(language)) }
                .buttonStyle(.plain)
            TextField(ConnectAppsText.guideField.string(language), text: $address)
                .connectAppsCodeField()
            if let error = model.signIn.guideError {
                Text(error).goatScaledFont(size: 14).foregroundStyle(palette.danger.color).fixedSize(horizontal: false, vertical: true)
            }
            ConnectAppsBodyText(text: ConnectAppsText.guideExpiry.string(language))
        } footer: {
            ConnectAppsPrimaryButton(title: ConnectAppsText.guideFinish.string(language), isEnabled: !isEmpty && !model.busy, isWorking: model.busy) {
                Task { if await model.submitGuideAddress(address) { address = "" } }
            }
        }
        .onDisappear { address = "" }
    }
}

private extension View {
    func connectAppsCodeField() -> some View { modifier(ConnectAppsCodeField()) }
}

private struct ConnectAppsCodeField: ViewModifier {
    @Environment(\.goatPalette) private var palette
    func body(content: Content) -> some View {
        content
            .goatScaledFont(size: 16)
            .foregroundStyle(palette.foreground.color)
            .textFieldStyle(.plain)
            #if os(iOS)
            .textInputAutocapitalization(.never)
            .keyboardType(.asciiCapable)
            #endif
            .autocorrectionDisabled()
            .padding(.horizontal, 14)
            .frame(minHeight: 48)
            .background(palette.card.color, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: 14, style: .continuous).strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth))
    }
}
