import SwiftUI

/// OpenCodex Home status and guarded route changes (apps/mobile/src/features/settings/CodexHomeRouteStatus.tsx:152-416, origin/goat2).
struct SettingsProviderHomeControls: View {
    @Environment(\.goatPalette) private var palette
    let environment: SettingsProviderEnvironment
    let provider: SettingsProviderAccount
    let client: any GoatCoreClientProtocol
    let canOpen: @MainActor (SettingsRouteName) -> Bool
    let onOpen: @MainActor (SettingsRouteRequest) -> Void
    let onChange: @MainActor () async -> Void
    @State private var model: SettingsProviderHomeControlsModel
    @State private var routeConfirmation = false
    @State private var authChoice = false
    @State private var chosenPatch: [String: SettingsProviderJSONValue] = [:]
    @MainActor init(environment: SettingsProviderEnvironment, provider: SettingsProviderAccount,
                    client: any GoatCoreClientProtocol, canOpen: @escaping @MainActor (SettingsRouteName) -> Bool,
                    onOpen: @escaping @MainActor (SettingsRouteRequest) -> Void, onChange: @escaping @MainActor () async -> Void) {
        self.environment = environment; self.provider = provider; self.client = client
        self.canOpen = canOpen; self.onOpen = onOpen; self.onChange = onChange
        _model = State(initialValue: SettingsProviderHomeControlsModel(environment: environment, instanceID: provider.instanceID,
            source: SettingsProviderConfigurationClient(client: client), onChange: onChange))
    }
    private var instance: SettingsProviderJSONValue? { model.instance }
    private var config: [String: SettingsProviderJSONValue]? { model.config }
    private var codex: Bool { provider.driver == "codex" }
    private var usesHome: Bool {
        if let config { return config["modelRoute"] == .string("opencodex") }
        return provider.modelRoute == "opencodex"
    }
    private var managed: Bool { codex && config?["setupMode"] == .string("managed") }
    private var homeAuth: String { managed || config?["opencodexAuth"] == .string("none") ? "none" : "openai" }
    private var canManage: Bool { model.canManage }
    private var canWrite: Bool { model.canWrite }
    private var needsSetup: Bool { SettingsProviderHomeStatus.needsSetup(driver: provider.driver, modelRoute: provider.modelRoute, state: provider.routeState) }
    private var summary: String? {
        SettingsProviderHomeStatus.summary(driver: provider.driver, modelRoute: provider.modelRoute, state: provider.routeState,
                                           endpoint: provider.routeEndpoint, label: provider.routeHomeLabel, reason: provider.routeReason,
                                           machine: environment.label) ?? (usesHome ? (codex ? "OpenCodex Home status not checked. Check status." : "OpenCodex Home route not checked. Check status.") : nil)
    }
    var body: some View {
        if !(provider.modelRoute != "opencodex" && SettingsProviderAccountInclusion.signsInHere(driver: provider.driver, installed: provider.installed, canAuthenticate: provider.canAuthenticate) && !usesHome && !canManage) {
            VStack(alignment: .leading, spacing: 8) {
                if provider.modelRoute == "opencodex" || !SettingsProviderAccountInclusion.signsInHere(driver: provider.driver, installed: provider.installed, canAuthenticate: provider.canAuthenticate) {
                    Text(SettingsProviderAccountsSelection.displayName(driver: provider.driver, instanceID: provider.instanceID, displayName: provider.displayName, modelRoute: provider.modelRoute)).font(.headline)
                }
                if let summary { Text(summary).font(.subheadline).foregroundStyle(palette.foregroundMuted.color) }
                if canManage {
                    Button(usesHome ? "Stop using OpenCodex Home" : "Use OpenCodex Home", systemImage: usesHome ? "xmark" : "globe") {
                        model.captureForChange()
                        chosenPatch = ["modelRoute": .string(usesHome ? "default" : "opencodex")]
                        if !usesHome && codex { chosenPatch["opencodexAuth"] = .string(homeAuth) }
                        if codex { routeConfirmation = true }
                        else { Task { await changeRoute() } }
                    }.disabled(!canWrite)
                    if environment.supportsProviderInstancePreconditions && !usesHome {
                        Text("Uses Home's accounts and shared quota.").font(.footnote).foregroundStyle(palette.foregroundMuted.color)
                    }
                    if !environment.supportsProviderInstancePreconditions && instance != nil {
                        Text("Update GOAT on this machine to change Home authentication.").font(.footnote).foregroundStyle(palette.foregroundMuted.color)
                    }
                }
                if SettingsProviderHomeRoutePlan.showHubDevices(usesHome: usesHome, needsSetup: needsSetup, canOpen: canOpen(.settingsHubNodes)) {
                    Button { onOpen(SettingsRouteRequest(.settingsHubNodes)) } label: {
                        Label { VStack(alignment: .leading) {
                            Text("Open Hub devices")
                            Text("Open Hub devices on your Home and add \(environment.label). GOAT installs OpenCodex there, links it, and verifies one request through Home.")
                                .font(.footnote).foregroundStyle(palette.foregroundMuted.color)
                        } } icon: { Image(systemName: "desktopcomputer") }
                    }
                }
                if codex && usesHome && canManage && instance != nil {
                    Button {
                        model.captureForChange(); authChoice = true
                    } label: {
                        Label { VStack(alignment: .leading) {
                            Text("Home authentication")
                            Text(environment.supportsProviderInstancePreconditions ? (homeAuth == "none" ? "None" : "OpenAI") : "Update GOAT on this machine to change Home authentication.")
                                .font(.footnote).foregroundStyle(palette.foregroundMuted.color)
                        } } icon: { Image(systemName: "person.crop.circle") }
                    }.disabled(!canWrite)
                }
                if usesHome {
                    Button("Check status", systemImage: "arrow.clockwise") { Task { await model.refresh() } }
                        .disabled(model.pending || !environment.canRefreshProviders)
                }
                if let error = model.errorMessage { Text(error).foregroundStyle(palette.danger.color) }
                if let notice = model.notice { Text(notice).font(.subheadline).foregroundStyle(palette.foregroundMuted.color) }
            }
            .buttonStyle(.settingsRowAction)
            .onChange(of: environment) { _, updated in model.updateEnvironment(updated) }
            .alert(usesHome ? "Stop using OpenCodex Home" : "Use OpenCodex Home", isPresented: $routeConfirmation) {
                Button("Cancel", role: .cancel) {}
                Button(usesHome ? "Stop using OpenCodex Home" : "Use OpenCodex Home") { Task { await changeRoute() } }
            } message: {
                if usesHome {
                    Text("This instance goes back to its provider's own settings and may need its own sign-in on \(environment.label). OpenCodex stays linked to Home; remove the device in Home's Hub devices to end the link.")
                } else if homeAuth == "none" {
                    Text("Codex on \(environment.label) will send model requests through OpenCodex Home and use its accounts and shared quota, without a sign-in on this machine. If Home is unavailable, this instance stops working instead of switching accounts.")
                } else {
                    Text("Codex on \(environment.label) will send model requests through OpenCodex Home and use its accounts and shared quota. If Home is unavailable, this instance stops working instead of switching accounts.")
                }
            }
            .confirmationDialog("Home authentication", isPresented: $authChoice, titleVisibility: .visible) {
                Button("None") { Task { await model.change(["opencodexAuth": .string("none")]) } }
                if !managed { Button("OpenAI") { Task { await model.change(["opencodexAuth": .string("openai")]) } } }
                Button("Cancel", role: .cancel) {}
            } message: {
                Text(managed ? "Managed Codex uses Home without a sign-in. OpenAI authentication for Home needs an instance that uses your Codex CLI." : "None uses Home without a sign-in on this machine. OpenAI keeps this instance's own sign-in.")
            }
        }
    }
    private func changeRoute() async { await model.change(chosenPatch) }

}
