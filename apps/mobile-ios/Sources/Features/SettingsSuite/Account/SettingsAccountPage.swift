import SwiftUI

/// Account (SettingsAccountRouteScreen.tsx:150-554). Production passes a nil service and the hub hides this route.
public struct SettingsAccountPage: View {
    @Environment(\.goatPalette) private var palette
    @Bindable private var model: SettingsAccountViewModel

    public init(model: SettingsAccountViewModel) {
        self.model = model
    }

    public var body: some View {
        List {
            if model.phase == .noMachine {
                Section {
                    SettingsAccountEmptyRow(title: model.emptyTitle, detail: model.emptyDetail, action: model.emptyAction,
                                            pair: model.openPairing)
                    .listRowBackground(palette.groupedCard.color)
                }
            }
            if let status = model.statusLabel {
                Section {
                    Text(status).font(.body).foregroundStyle(palette.foregroundMuted.color)
                        .listRowBackground(palette.groupedCard.color)
                } header: {
                    Text("Account")
                }
            }
            if let error = model.errorMessage {
                Section {
                    SettingsAccountErrorRow(error: error, retryTitle: model.retryTitle, retryDisabled: model.refreshDisabled) {
                        Task { await model.retry() }
                    }
                    .listRowBackground(palette.groupedCard.color)
                }
            }
            if model.showsProfile {
                Section {
                    VStack(alignment: .leading, spacing: 8) {
                        Text(model.profileName).font(.body.weight(.semibold)).foregroundStyle(palette.foreground.color)
                        if let email = model.profileEmail, !email.isEmpty {
                            Text(email).font(.subheadline).foregroundStyle(palette.foregroundMuted.color)
                        }
                        labeled("Account ID", model.displayedAccountID)
                        HStack {
                            Button(action: model.toggleAccountID) {
                                Image(systemName: model.revealedAccountID ? "eye.slash" : "eye")
                            }
                            .accessibilityLabel(model.accountIDToggleLabel)
                            Button(action: model.copyAccountID) {
                                Image(systemName: model.copiedAccountID ? "checkmark" : "doc.on.doc")
                            }
                            .accessibilityLabel("Copy account ID")
                        }
                        labeled("Provider", model.providerLabel)
                        if let tier = model.tierLabel { labeled("Early access & relay", tier) }
                        labeled("Mesh binding", model.meshBindingLabel)
                        labeled("Paired machine", model.machineLabel)
                    }
                    .buttonStyle(.plain)
                    .foregroundStyle(palette.iconMuted.color)
                    .listRowBackground(palette.groupedCard.color)
                }
                Section {
                    Button { model.requestSignOut() } label: {
                        VStack(alignment: .leading, spacing: 2) {
                            Text(model.sessionSignOutLabel).font(.body).foregroundStyle(palette.foreground.color)
                            Text(SettingsAccountCopy.signOutValue).font(.caption).foregroundStyle(palette.foregroundMuted.color)
                        }
                    }
                    .buttonStyle(.plain)
                    .disabled(model.refreshDisabled)
                    .listRowBackground(palette.groupedCard.color)
                    Button { Task { await model.refresh() } } label: {
                        Text(SettingsAccountCopy.refresh).font(.body).foregroundStyle(palette.foreground.color)
                    }
                    .buttonStyle(.plain)
                    .disabled(model.refreshDisabled)
                    .listRowBackground(palette.groupedCard.color)
                } header: {
                    Text("Session")
                }
            }
            if let web = model.webSessions {
                Section {
                    Group {
                    Text(web.intro).font(.caption).foregroundStyle(palette.foregroundMuted.color)
                    if let empty = web.empty { Text(empty).font(.caption).foregroundStyle(palette.foregroundMuted.color) }
                    if let error = web.error { Text(error).font(.caption).foregroundStyle(palette.danger.color) }
                    if let notice = web.notice { Text(notice).font(.caption).foregroundStyle(palette.foreground.color) }
                    if let pending = web.pendingNotice { Text(pending).font(.caption).foregroundStyle(palette.foregroundMuted.color) }
                    if web.showsRevokeAll {
                        Button(web.revokeAllLabel) { Task { await model.revokeAllWebSessions() } }
                            .foregroundStyle(palette.danger.color)
                    }
                    ForEach(web.rows) { row in
                        SettingsWebSessionRowView(row: row) { Task { await model.revokeWebSession(row.id) } }
                    }
                    }
                    .listRowBackground(palette.groupedCard.color)
                } header: {
                    Text("Active web sessions")
                }
            }
            if let mesh = model.meshDevices {
                Section {
                    Group {
                    Text(mesh.intro).font(.caption).foregroundStyle(palette.foregroundMuted.color)
                    if let empty = mesh.empty { Text(empty).font(.caption).foregroundStyle(palette.foregroundMuted.color) }
                    if let error = mesh.error { Text(error).font(.caption).foregroundStyle(palette.danger.color) }
                    if let notice = mesh.notice { Text(notice).font(.caption).foregroundStyle(palette.foreground.color) }
                    ForEach(mesh.rows) { row in
                        SettingsMeshDeviceRowView(row: row) { model.requestRevokeMesh(row.id) }
                    }
                    }
                    .listRowBackground(palette.groupedCard.color)
                } header: {
                    Text("Paired devices")
                }
            }
            if model.showsNotSignedIn {
                Section {
                    VStack(alignment: .leading, spacing: 6) {
                        Text(model.notSignedInTitle).font(.body.weight(.semibold)).foregroundStyle(palette.foreground.color)
                        Text(SettingsAccountCopy.notSignedInDetail).font(.subheadline).foregroundStyle(palette.foregroundMuted.color)
                        if model.showsDeletionHold {
                            Text(SettingsAccountCopy.deletionHoldDetail).font(.caption).foregroundStyle(palette.foregroundMuted.color)
                        }
                    }
                    .listRowBackground(palette.groupedCard.color)
                }
            }
            if model.showsDanger {
                Section {
                    if model.showsUnbind {
                        Button { model.requestUnbind() } label: {
                            Text(model.unbindLabel).font(.body).foregroundStyle(palette.danger.color)
                        }
                        .buttonStyle(.plain)
                        .disabled(model.refreshDisabled)
                        .listRowBackground(palette.groupedCard.color)
                    }
                    if model.showsDelete {
                        Button(action: model.openDelete) {
                            VStack(alignment: .leading, spacing: 2) {
                                Text("Delete account").font(.body.weight(.semibold)).foregroundStyle(palette.danger.color)
                                Text("Permanently delete your GOAT Cloud account, relay access, and bindings.")
                                    .font(.caption).foregroundStyle(palette.foregroundMuted.color)
                            }
                        }
                        .buttonStyle(.plain)
                        .disabled(model.refreshDisabled)
                        .accessibilityLabel("Delete account")
                        .listRowBackground(palette.groupedCard.color)
                    }
                } header: {
                    Text("Danger zone")
                }
            }
        }
        #if os(iOS)
        .listStyle(.insetGrouped)
        .navigationBarTitleDisplayMode(.inline)
        #endif
        .scrollContentBackground(.hidden)
        .background(palette.screen.color)
        .navigationTitle(SettingsRouteName.settingsAccount.title)
        .alert(model.signOutPrompt?.title ?? "", isPresented: signOutPresented) {
            Button(model.signOutPrompt?.cancelTitle ?? "Cancel", role: .cancel) { model.cancelSignOut() }
            Button(model.signOutPrompt?.confirmTitle ?? "Sign out", role: .destructive) { Task { await model.confirmSignOut() } }
        } message: {
            Text(model.signOutPrompt?.message ?? "")
        }
        .alert(model.unbindPrompt?.title ?? "", isPresented: unbindPresented) {
            Button(model.unbindPrompt?.cancelTitle ?? "Cancel", role: .cancel) { model.cancelUnbind() }
            Button(model.unbindPrompt?.confirmTitle ?? "Unbind mesh", role: .destructive) { Task { await model.confirmUnbind() } }
        } message: {
            Text(model.unbindPrompt?.message ?? "")
        }
        .alert(model.meshDevices?.confirm?.title ?? "", isPresented: meshPresented) {
            Button(model.meshDevices?.confirm?.cancelTitle ?? "Cancel", role: .cancel) { model.cancelMeshRevoke() }
            Button(model.meshDevices?.confirm?.confirmTitle ?? "Revoke", role: .destructive) { Task { await model.confirmMeshRevoke() } }
        } message: {
            Text(model.meshDevices?.confirm?.message ?? "")
        }
        .task { await model.load() }
    }

    private func labeled(_ title: String, _ value: String) -> some View {
        HStack {
            Text(title).font(.caption).foregroundStyle(palette.foregroundMuted.color)
            Spacer()
            Text(value).font(.caption.weight(.medium)).foregroundStyle(palette.foreground.color).lineLimit(1)
        }
    }

    private var signOutPresented: Binding<Bool> {
        Binding(get: { model.signOutPrompt != nil }, set: { if !$0 { model.cancelSignOut() } })
    }
    private var unbindPresented: Binding<Bool> {
        Binding(get: { model.unbindPrompt != nil }, set: { if !$0 { model.cancelUnbind() } })
    }
    private var meshPresented: Binding<Bool> {
        Binding(get: { model.meshDevices?.confirm != nil }, set: { if !$0 { model.cancelMeshRevoke() } })
    }
}

// RN: ActiveWebSessionsSection.tsx:335-341. One signed-in web session with its Revoke button.
struct SettingsWebSessionRowView: View {
    @Environment(\.goatPalette) private var palette
    let row: SettingsWebSessionRow
    let revoke: () -> Void
    var body: some View {
        HStack {
            VStack(alignment: .leading, spacing: 2) {
                Text(row.origin).font(.caption.weight(.semibold)).foregroundStyle(palette.foreground.color).lineLimit(1)
                Text(row.detail).font(.caption).foregroundStyle(palette.foregroundMuted.color)
                Text(row.timeLabel).font(.caption).foregroundStyle(palette.foregroundMuted.color)
            }
            Spacer()
            Button(row.revokeLabel, action: revoke)
                .font(.caption)
                .foregroundStyle(palette.danger.color)
                .accessibilityLabel(row.revokeAccessibility)
        }
        // Only the Revoke button revokes; a tap on the session text does nothing, as in RN.
        .buttonStyle(.settingsRowAction)
    }
}

// RN: MeshDevicesRevokeSection.tsx:202-212. One mesh device with its Revoke button.
struct SettingsMeshDeviceRowView: View {
    @Environment(\.goatPalette) private var palette
    let row: SettingsMeshDeviceRow
    let revoke: () -> Void
    var body: some View {
        HStack {
            VStack(alignment: .leading, spacing: 2) {
                Text(row.name).font(.caption.weight(.medium)).foregroundStyle(palette.foreground.color)
                Text(row.detail).font(.caption).foregroundStyle(palette.foregroundMuted.color)
            }
            Spacer()
            Button(row.revokeLabel, action: revoke)
                .font(.caption)
                .foregroundStyle(palette.danger.color)
                .accessibilityLabel("Revoke \(row.name)")
        }
        // Only the Revoke button starts the revoke confirmation, as in RN.
        .buttonStyle(.settingsRowAction)
    }
}

/// No paired machine: the pairing prompt (RN SettingsAccountRouteScreen.tsx no-machine state).
struct SettingsAccountEmptyRow: View {
    @Environment(\.goatPalette) private var palette
    let title: String
    let detail: String
    let action: String
    let pair: () -> Void
    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(title).font(.body.weight(.semibold)).foregroundStyle(palette.foreground.color)
            Text(detail).font(.subheadline).foregroundStyle(palette.foregroundMuted.color)
            Button(action, action: pair).font(.body)
        }
        // Text shares the row with the button: only the button acts (pass-12, RN runs only the pressed control).
        .buttonStyle(.settingsRowAction)
    }
}

/// The account status load error with its retry button.
struct SettingsAccountErrorRow: View {
    @Environment(\.goatPalette) private var palette
    let error: String
    let retryTitle: String
    let retryDisabled: Bool
    let retry: () -> Void
    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(error).font(.body).foregroundStyle(palette.danger.color)
            Button(retryTitle, action: retry)
                .disabled(retryDisabled)
        }
        // Text shares the row with the button: only the button acts (pass-12, RN runs only the pressed control).
        .buttonStyle(.settingsRowAction)
    }
}
