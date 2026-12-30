import SwiftUI

/// Provider sign-in interactions (apps/mobile/src/features/settings/SettingsProviderAccountsRouteScreen.tsx:225-533, origin/goat2).
struct SettingsProviderAccountAuthView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @State private var model: SettingsProviderAccountViewModel
    @State private var revealed = false
    @State private var authRetryGeneration = 0
    @State private var showsSignOutDialog = false
    @State private var refreshingStatus = false
    let environment: SettingsProviderEnvironment
    let provider: SettingsProviderAccount
    private let configClient: SettingsProviderConfigurationClient
    private let onChange: @MainActor () async -> Void
    private var effectiveLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }
    private func localized(_ english: GoatL10nSourceText) -> String { GoatL10n.sourceText(english, locale: effectiveLocale) }

    @MainActor
    init(environment: SettingsProviderEnvironment, provider: SettingsProviderAccount, client: any GoatCoreClientProtocol,
         startsSignIn: Bool = false, onSignInStarted: @escaping @MainActor () -> Void = {}, onChange: @escaping @MainActor () async -> Void) {
        self.environment = environment; self.provider = provider
        self.startsSignIn = startsSignIn; self.onSignInStarted = onSignInStarted
        self.configClient = SettingsProviderConfigurationClient(client: client)
        self.onChange = onChange
        _model = State(initialValue: SettingsProviderAccountViewModel(
            environmentID: environment.id, instanceID: provider.instanceID,
            auth: SettingsProviderAuthClient(client: client), canManage: { environment.canManageProviders },
            canRemoveMethod: { environment.canRemoveAuthMethod }, onChange: onChange
        ))
    }
    /// The account was just added here: its sign-in opens by itself as soon as the computer can start it.
    private let startsSignIn: Bool
    private let onSignInStarted: @MainActor () -> Void
    private var readyToStart: Bool {
        startsSignIn && model.state != nil && !model.pending && SettingsProviderAccountInclusion.canOpenSignIn(provider)
    }
    private var signedIn: Bool { model.signedIn(status: provider.authStatus) }
    private var signInURL: String? {
        let url: String?
        switch model.state?.interaction {
        case let .browser(_, value, _, _), let .deviceCode(_, value, _): url = value
        default: url = model.state?.authorizationURL
        }
        return url
    }
    private var needsExternalSetup: Bool {
        !model.active && !signedIn && (provider.canAuthenticate == false ||
            (provider.driver == "acpRegistry" && model.state?.methods?.isEmpty == true))
    }
    private var discovering: Bool {
        provider.driver == "acpRegistry" && !model.active && !signedIn && model.authError == nil && model.state?.methods == nil
    }
    private var isAsideSetupCopyState: Bool {
        provider.driver == "aside" && !model.active && !signedIn &&
            (provider.canAuthenticate == false || ["unauthenticated", "unknown"].contains(provider.authStatus.lowercased()))
    }
    private var asideProbeDetail: String? {
        guard isAsideSetupCopyState else { return nil }
        return AsideProviderPresentation.distinctProbeMessage(provider.message, comparedTo: message)
    }
    private var message: String {
        if model.active || model.state?.phase == "failed" || model.state?.phase == "cancelled" { return model.state?.message ?? "" }
        if signedIn { return localized("Signed in.") }
        if discovering { return localized("Discovering sign-in methods…") }
        if isAsideSetupCopyState {
            return AsideProviderPresentation.setupGuidance(locale: effectiveLocale)
        }
        if needsExternalSetup { return localized("No in-app sign-in advertised. Follow the provider's docs to finish setup.") }
        return localized("Connect this provider.")
    }
    private var signInTitle: String {
        if signedIn { return localized("Change account") }
        let connects = provider.driver == "antigravity" && ["gemini-api-key", "agent-platform"].contains(provider.authType ?? "")
        return localized(connects ? "Connect" : "Sign in")
    }
    private var disabled: Bool { model.pending || model.authError != nil || discovering }
    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(message).font(.subheadline).foregroundStyle(palette.foregroundMuted.color)
            if let asideProbeDetail {
                Text(asideProbeDetail).font(.footnote).foregroundStyle(palette.foregroundMuted.color)
            }
            if signedIn, !model.active, let email = provider.email, !email.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                Button(revealed ? email : SettingsL10n.pair(en: "Reveal account email", ko: "계정 이메일 표시", locale: effectiveLocale)) { revealed.toggle() }
                    .accessibilityLabel(localized(revealed ? "Hide account email" : "Reveal account email"))
            }
            interaction
            if let error = model.errorMessage ?? model.authError { SettingsProviderErrorLine(text: error) }
            if model.authError != nil { Button(localized("Try again")) { authRetryGeneration += 1 } }
            if model.choosingMethod && !model.active {
                ForEach(model.state?.methods ?? []) { method in
                    Button(method.name, systemImage: "person.crop.circle") { Task { await model.start(methodID: method.id) } }.disabled(disabled)
                }
                Button(localized("Cancel"), systemImage: "xmark") { model.cancelChoosingMethod() }
            }
            if let rawURL = signInURL {
                Button(localized("Open sign-in page"), systemImage: "globe") {
                    Task {
                        if case let .browser(_, _, consent, _) = model.state?.interaction, consent {
                            guard await model.respond(.browserAccept) else { return }
                        }
                        guard let url = SettingsProviderSignInURL.parse(rawURL) else { model.reportError(localized("Could not open the sign-in page.")); return }
                        if !(await SettingsSystemLinks.open(url)) { model.reportError(localized("Could not open the sign-in page.")) }
                    }
                }.disabled(disabled)
            }
            if needsExternalSetup, let rawURL = provider.documentationURL {
                Button(localized("Open docs"), systemImage: "globe") {
                    Task {
                        guard let url = SettingsProviderSignInURL.parse(rawURL) else { model.reportError(localized("Could not open the provider docs.")); return }
                        if !(await SettingsSystemLinks.open(url)) { model.reportError(localized("Could not open the provider docs.")) }
                    }
                }
            } else if model.active, model.state?.flowID != nil {
                Button(localized("Cancel sign-in"), systemImage: "xmark") { Task { await model.cancelSignIn() } }.disabled(disabled)
            } else if !model.active && !needsExternalSetup && provider.canAuthenticate != false {
                Button(signInTitle, systemImage: "person.crop.circle") {
                    Task { await model.chooseSignIn() }
                }.disabled(disabled || !provider.enabled || !provider.installed || model.state == nil)
            }
            if !model.active && signedIn && (provider.canLogout ?? provider.canAuthenticate ?? false) {
                Button(localized("Sign out"), systemImage: "person.crop.circle", role: .destructive) {
                    model.requestSignOut(); showsSignOutDialog = model.signOutConfirmationPresented
                }
                    .disabled(disabled || model.state == nil)
            }
            if !model.active && environment.canRefreshProviders {
                Button(
                    SettingsL10n.pair(
                        en: refreshingStatus ? "Checking status…" : "Check status",
                        ko: refreshingStatus ? "상태 확인 중…" : "상태 확인",
                        locale: effectiveLocale
                    ),
                    systemImage: "arrow.clockwise"
                ) {
                    Task { await refreshProviderStatus() }
                }
                .disabled(refreshingStatus || model.pending || !provider.enabled)
            }
            if !model.active {
                ForEach((model.state?.methods ?? []).filter { SettingsProviderAuthPresentation.showsRemoveMethod(active: model.active, removable: $0.canRemove) }) { method in
                    Button(localized("Remove incomplete connection · \(method.name)"), systemImage: "xmark", role: .destructive) {
                        Task { await model.removeMethod(method.id) }
                    }.disabled(SettingsProviderAuthPresentation.removeMethodDisabled(disabled: disabled, canRemove: environment.canRemoveAuthMethod))
                }
            }
        }
        .buttonStyle(.settingsRowAction)
        .onChange(of: environment) { _, updated in model.updatePermission(updated.canManageProviders, canRemove: updated.canRemoveAuthMethod) }
        .onChange(of: provider.email) { _, _ in revealed = false }
        .task(id: authRetryGeneration) { await model.watch() }
        .onChange(of: readyToStart, initial: true) { _, ready in
            if ready { model.openSignInOnce(status: provider.authStatus, onFinished: onSignInStarted) }
        }
        .alert(localized("Sign out?"), isPresented: $showsSignOutDialog) {
            Button(localized("Sign out"), role: .destructive) { Task { await model.confirmSignOut() } }
            Button(localized("Cancel"), role: .cancel) { model.cancelSignOut() }
        } message: { Text(localized("Running threads sharing this sign-in on \(environment.label) will stop. Thread history is kept.")) }
    }
    @ViewBuilder private var interaction: some View {
        switch model.state?.interaction {
        case let .deviceCode(_, _, code): Text(localized("Enter code \(code) on the sign-in page.")).textSelection(.enabled)
        case let .terminal(_, output):
            ScrollView(.vertical) {
                Text(output.replacingOccurrences(of: "\u{1B}\\[[0-?]*[ -/]*[@-~]", with: "", options: .regularExpression))
                    .font(.system(.caption, design: .monospaced)).textSelection(.enabled)
                    .frame(maxWidth: .infinity, alignment: .leading)
            }.frame(maxHeight: 256)
            if model.active {
                SecureField(localized("Terminal response"), text: value("input", limit: 4_095)).providerUncorrectedInput().disabled(disabled)
                Button(localized("Send response"), systemImage: "arrow.up") { Task { _ = await model.respond(.terminal("\(model.values["input"] ?? "")\r")) } }.disabled(disabled)
            }
        case let .credentials(_, fields):
            ForEach(fields) { field in
                if field.secret { SecureField(field.label, text: value(field.name)).providerUncorrectedInput().disabled(disabled) }
                else { TextField(field.label, text: value(field.name)).providerUncorrectedInput().disabled(disabled) }
            }
            Button(localized("Connect"), systemImage: "person.crop.circle") { Task { _ = await model.respond(.credentials(model.values)) } }.disabled(disabled)
        default: EmptyView()
        }
        if signInURL != nil && acceptsCallback {
            TextField(localized("Final localhost URL"), text: value("callback")).providerUncorrectedInput().disabled(disabled)
            Button(localized("Continue"), systemImage: "arrow.right") { Task { await model.complete(callback: model.values["callback"] ?? "") } }
                .disabled(disabled || (model.values["callback"] ?? "").trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
        }
    }
    private var acceptsCallback: Bool {
        if case let .browser(_, _, _, accepts) = model.state?.interaction { return accepts }
        return model.state?.interaction == nil
    }
    private func value(_ name: String, limit: Int = 16_384) -> Binding<String> {
        Binding(get: { model.values[name] ?? "" }, set: { model.values[name] = String($0.prefix(limit)) })
    }

    private func refreshProviderStatus() async {
        guard !refreshingStatus, environment.canRefreshProviders else { return }
        refreshingStatus = true
        defer { refreshingStatus = false }
        do {
            _ = try await configClient.refresh(environmentID: environment.id, instanceID: provider.instanceID)
            await onChange()
        } catch {
            model.reportError(SettingsProviderErrorText.message(error, fallback: GoatL10n.sourceText("Could not check provider status.", locale: effectiveLocale)))
        }
    }
}

/// Phone-allowed read & refresh status row when provider sign-in mutations are desktop-only (`U-P1-7`).
struct SettingsProviderReadOnlyStatusRow: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @State private var revealed = false
    @State private var refreshing = false
    @State private var errorMessage: String?
    let environment: SettingsProviderEnvironment
    let provider: SettingsProviderAccount
    private let configClient: SettingsProviderConfigurationClient
    private let onChange: @MainActor () async -> Void

    @MainActor
    init(
        environment: SettingsProviderEnvironment,
        provider: SettingsProviderAccount,
        client: any GoatCoreClientProtocol,
        onChange: @escaping @MainActor () async -> Void
    ) {
        self.environment = environment
        self.provider = provider
        self.configClient = SettingsProviderConfigurationClient(client: client)
        self.onChange = onChange
    }

    private var effectiveLocale: Locale {
        GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
    }

    private var isAsideUnauthenticated: Bool {
        provider.driver == "aside" && provider.authStatus.lowercased() != "authenticated"
    }

    private var statusText: String {
        if isAsideUnauthenticated {
            return AsideProviderPresentation.setupGuidance(locale: effectiveLocale)
        }
        switch provider.authStatus.lowercased() {
        case "authenticated":
            return SettingsL10n.pair(en: "Signed in", ko: "로그인됨", locale: effectiveLocale)
        case "unauthenticated":
            return SettingsL10n.pair(en: "Not signed in", ko: "로그인 안 됨", locale: effectiveLocale)
        default:
            return provider.installed
                ? SettingsL10n.pair(en: "Ready on host", ko: "호스트에 설치됨", locale: effectiveLocale)
                : SettingsL10n.pair(en: "Not installed", ko: "설치되지 않음", locale: effectiveLocale)
        }
    }

    var body: some View {
        let renderedStatus = statusText
        VStack(alignment: .leading, spacing: 8) {
            Text(renderedStatus)
                .font(.subheadline)
                .foregroundStyle(palette.foregroundMuted.color)
            if isAsideUnauthenticated,
               let detail = AsideProviderPresentation.distinctProbeMessage(provider.message, comparedTo: renderedStatus) {
                Text(detail)
                    .font(.footnote)
                    .foregroundStyle(palette.foregroundMuted.color)
            }

            if provider.authStatus.lowercased() == "authenticated",
               let email = provider.email,
               !email.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                Button(revealed ? email : SettingsL10n.pair(en: "Reveal account email", ko: "계정 이메일 표시", locale: effectiveLocale)) { revealed.toggle() }
                    .accessibilityLabel(
                        SettingsL10n.pair(
                            en: revealed ? "Hide account email" : "Reveal account email",
                            ko: revealed ? "계정 이메일 숨기기" : "계정 이메일 표시",
                            locale: effectiveLocale
                        )
                    )
            }

            if environment.canRefreshProviders && provider.enabled {
                Button(
                    SettingsL10n.pair(
                        en: refreshing ? "Checking status…" : "Check status",
                        ko: refreshing ? "상태 확인 중…" : "상태 확인",
                        locale: effectiveLocale
                    ),
                    systemImage: "arrow.clockwise"
                ) {
                    Task { await refreshStatus() }
                }
                .disabled(refreshing)
            }

            if let rawURL = provider.documentationURL,
               let url = SettingsProviderSignInURL.parse(rawURL) {
                Button(
                    SettingsL10n.pair(en: "Open docs", ko: "문서 열기", locale: effectiveLocale),
                    systemImage: "globe"
                ) {
                    Task { _ = await SettingsSystemLinks.open(url) }
                }
            }

            if let errorMessage {
                SettingsProviderErrorLine(text: errorMessage)
            }
        }
        .buttonStyle(.settingsRowAction)
        .onChange(of: provider.email) { _, _ in revealed = false }
    }

    private func refreshStatus() async {
        guard !refreshing, environment.canRefreshProviders else { return }
        refreshing = true
        errorMessage = nil
        defer { refreshing = false }
        do {
            _ = try await configClient.refresh(environmentID: environment.id, instanceID: provider.instanceID)
            await onChange()
        } catch {
            errorMessage = SettingsProviderErrorText.message(error, fallback: GoatL10n.sourceText("Could not check provider status.", locale: effectiveLocale))
        }
    }
}

/// RN provider sign-in inputs do not capitalize or autocorrect host-provided values.
extension View {
    @ViewBuilder func providerUncorrectedInput() -> some View {
        #if os(iOS)
        self.textInputAutocapitalization(.never).autocorrectionDisabled()
        #else
        self.autocorrectionDisabled()
        #endif
    }
}

/// Shared copy normalization and live desktop-managed MCP thread-bridge row for Aside provider accounts.
enum AsideProviderPresentation {
    static let setupGuidanceSource: GoatL10nSourceText =
        "Uses your Aside CLI sign-in (aside login) or a Remote Control API token in desktop Settings."

    static var setupGuidanceEnglish: String { setupGuidanceSource.text }

    static func setupGuidance(locale: Locale) -> String {
        ProviderAccountL10n.text(
            setupGuidanceSource,
            "Aside CLI 로그인(aside login) 또는 데스크톱 설정의 Remote Control API 토큰을 사용합니다.",
            locale: locale
        )
    }

    /// Returns a trimmed `probe.message` only when it carries distinct information beyond the setup guidance.
    static func distinctProbeMessage(_ probeMessage: String?, comparedTo localizedGuidance: String) -> String? {
        guard let trimmed = probeMessage?.trimmingCharacters(in: .whitespacesAndNewlines), !trimmed.isEmpty else {
            return nil
        }
        let normalizedProbe = normalizeCopy(trimmed)
        if normalizedProbe == normalizeCopy(localizedGuidance)
            || normalizedProbe == normalizeCopy(setupGuidanceEnglish) {
            return nil
        }
        return trimmed
    }

    private static func normalizeCopy(_ value: String) -> String {
        value.split(whereSeparator: \.isWhitespace).joined(separator: " ").lowercased()
    }
}

/// Read-only live status row for Aside's `shareActiveThreadMcp` setting (`SetProviderInstance` is `LocalUiOnly`).
struct SettingsProviderAsideShareThreadRow: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let shareActiveThreadMcp: Bool

    private var effectiveLocale: Locale {
        GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
    }

    var body: some View {
        let title = ProviderAccountL10n.text(
            "Share active GOAT thread",
            "실행 중인 GOAT 스레드 공유",
            locale: effectiveLocale
        )
        let stateText = GoatL10n.sourceText(shareActiveThreadMcp ? "On" : "Off", locale: effectiveLocale)
        let hint = ProviderAccountL10n.text(
            "While an Aside turn runs, its goat2 MCP server acts as that GOAT thread. Each turn has its own ID, so other conversations and programs cannot act as the thread.",
            "Aside 턴이 실행되는 동안 Aside의 goat2 MCP 서버가 그 GOAT 스레드로 동작해요. 턴마다 고유 ID가 있어서 다른 대화나 프로그램은 그 스레드로 동작할 수 없어요.",
            locale: effectiveLocale
        )
        let desktopNote = ProviderAccountL10n.text(
            "Change this in GOAT desktop Settings.",
            "GOAT 데스크톱 설정에서 변경할 수 있습니다.",
            locale: effectiveLocale
        )

        VStack(alignment: .leading, spacing: 6) {
            Rectangle()
                .fill(palette.hairlineColor)
                .frame(height: GoatTokens.Layout.hairlineWidth)
                .padding(.bottom, 2)
            HStack(alignment: .firstTextBaseline, spacing: 12) {
                Text(title)
                    .font(.subheadline.weight(GoatL10n.fontWeight(for: .medium, locale: effectiveLocale)))
                    .foregroundStyle(palette.foreground.color)
                Spacer(minLength: 8)
                Text(stateText)
                    .font(.subheadline.weight(GoatL10n.fontWeight(for: shareActiveThreadMcp ? .semibold : .medium, locale: effectiveLocale)))
                    .foregroundStyle(shareActiveThreadMcp ? palette.foreground.color : palette.foregroundMuted.color)
            }
            Text("\(hint) \(desktopNote)")
                .font(.footnote)
                .foregroundStyle(palette.foregroundMuted.color)
                .fixedSize(horizontal: false, vertical: true)
        }
        .accessibilityElement(children: .combine)
    }
}
