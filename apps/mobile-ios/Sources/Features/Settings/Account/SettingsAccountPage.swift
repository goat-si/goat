import SwiftUI

/// Account (SettingsAccountRouteScreen.tsx:150-554, SettingsAccount--default-anonymous.png).
public struct SettingsAccountPage: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Bindable private var model: SettingsAccountViewModel

    public init(model: SettingsAccountViewModel) {
        self.model = model
    }

    private var effectiveLocale: Locale {
        GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
    }

    public var body: some View {
        List {
            if model.phase == .noMachine {
                Section {
                    SettingsAccountEmptyRow(
                        title: model.emptyTitle,
                        detail: model.emptyDetail,
                        action: model.emptyAction,
                        pair: model.openPairing
                    )
                    .listRowBackground(palette.card.color)
                }
            }
            if let status = model.statusLabel {
                Section {
                    VStack(alignment: .leading, spacing: 10) {
                        Text(status)
                            .font(.subheadline)
                            .foregroundStyle(palette.foregroundMuted.color)
                        ForEach(0..<3, id: \.self) { index in
                            RoundedRectangle(cornerRadius: 6, style: .continuous)
                                .fill(palette.screen.color)
                                .frame(width: index == 0 ? 160 : (index == 1 ? 220 : 120), height: 12)
                        }
                    }
                    .padding(.vertical, 4)
                    .listRowBackground(palette.card.color)
                } header: {
                    sectionHeader(GoatL10n.string(.settingsAccount, locale: effectiveLocale))
                }
            }
            if let error = model.errorMessage {
                Section {
                    SettingsAccountErrorRow(
                        error: error,
                        retryTitle: model.retryTitle,
                        retryDisabled: model.refreshDisabled
                    ) {
                        Task { await model.retry() }
                    }
                    .listRowBackground(palette.card.color)
                }
            }
            if let actionError = model.actionError {
                Section {
                    HStack(alignment: .top, spacing: 8) {
                        Image(systemName: "exclamationmark.triangle")
                            .foregroundStyle(palette.danger.color)
                        Text(actionError)
                            .font(.subheadline)
                            .foregroundStyle(palette.danger.color)
                            .textSelection(.enabled)
                    }
                    .listRowBackground(palette.card.color)
                }
            }
            if model.showsPendingDeletion {
                Section {
                    VStack(alignment: .leading, spacing: 10) {
                        HStack(spacing: 8) {
                            Image(systemName: "exclamationmark.triangle")
                                .foregroundStyle(palette.danger.color)
                            Text("Account deletion pending")
                                .font(.body.weight(.semibold))
                                .foregroundStyle(palette.danger.color)
                        }
                        Text("Your previous cloud account deletion did not finish. Complete it below to finish removing cloud access.")
                            .font(.subheadline)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .fixedSize(horizontal: false, vertical: true)
                        if let identity = model.pendingDeletionIdentity {
                            Text(identity)
                                .font(.caption.monospaced())
                                .foregroundStyle(palette.foreground.color)
                        }
                        if model.canOpenDelete {
                            Button {
                                model.openDelete()
                            } label: {
                                Text("Retry completing deletion")
                                    .font(.subheadline.weight(.semibold))
                                    .foregroundStyle(palette.primaryForeground.color)
                                    .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget)
                                    .background(palette.danger.color)
                                    .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                            }
                            .buttonStyle(.settingsRowAction)
                        }
                    }
                    .padding(.vertical, 4)
                    .listRowBackground(palette.card.color)
                }
            }
            if let deleted = model.deletedNotice {
                Section {
                    VStack(alignment: .leading, spacing: 8) {
                        Text("Account deleted")
                            .font(.body.weight(.semibold))
                            .foregroundStyle(palette.foreground.color)
                        Text(deleted.meshStillBound
                             ? "Your cloud account was deleted, but this mesh is still locally bound. Use Finish unbinding mesh below."
                             : "Your GOAT Cloud account and relay entitlement have been deleted.")
                            .font(.subheadline)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .fixedSize(horizontal: false, vertical: true)
                        ForEach(Array(deleted.partialWarnings.enumerated()), id: \.offset) { _, warning in
                            let detailText = warning.detail ?? warning.status
                            Text("• \(warning.step): \(detailText)")
                                .font(.caption)
                                .foregroundStyle(palette.warning.color)
                        }
                    }
                    .padding(.vertical, 4)
                    .listRowBackground(palette.card.color)
                }
            }
            if model.showsProfile {
                Section {
                    VStack(alignment: .leading, spacing: 12) {
                        HStack(spacing: 12) {
                            Circle()
                                .fill(palette.primary.color)
                                .frame(width: 44, height: 44)
                                .overlay {
                                    Text(model.profileInitial)
                                        .font(.headline.weight(.semibold))
                                        .foregroundStyle(palette.primaryForeground.color)
                                }
                                .accessibilityHidden(true)
                            VStack(alignment: .leading, spacing: 2) {
                                Text(model.profileName)
                                    .font(.body.weight(.semibold))
                                    .foregroundStyle(palette.foreground.color)
                                if let email = model.profileEmail, !email.isEmpty {
                                    Text(email)
                                        .font(.subheadline)
                                        .foregroundStyle(palette.foregroundMuted.color)
                                }
                            }
                        }

                        Divider().overlay(palette.hairlineColor)

                        HStack(alignment: .center, spacing: 8) {
                            VStack(alignment: .leading, spacing: 2) {
                                Text("Account ID")
                                    .font(.caption)
                                    .foregroundStyle(palette.foregroundMuted.color)
                                Text(model.displayedAccountID)
                                    .font(.caption.monospaced().weight(.medium))
                                    .foregroundStyle(palette.foreground.color)
                                    .lineLimit(1)
                            }
                            Spacer(minLength: 4)
                            Button(action: model.toggleAccountID) {
                                Image(systemName: model.revealedAccountID ? "eye.slash" : "eye")
                                    .foregroundStyle(palette.iconMuted.color)
                                    .frame(width: 44, height: 44)
                                    .contentShape(Rectangle())
                            }
                            .accessibilityLabel(model.accountIDToggleLabel)
                            Button(action: model.copyAccountID) {
                                Image(systemName: model.copiedAccountID ? "checkmark" : "doc.on.doc")
                                    .foregroundStyle(palette.iconMuted.color)
                                    .frame(width: 44, height: 44)
                                    .contentShape(Rectangle())
                            }
                            .accessibilityLabel("Copy account ID")
                        }
                        .buttonStyle(.settingsRowAction)

                        labeled("Provider", model.providerLabel)
                        if let tier = model.tierLabel { labeled("Early access & relay", tier) }
                        labeled("Mesh binding", model.meshBindingLabel)
                        labeled("Paired machine", model.machineLabel)
                    }
                    .padding(.vertical, 4)
                    .listRowBackground(palette.card.color)
                }
                Section {
                    Button { model.requestSignOut() } label: {
                        HStack(spacing: 12) {
                            Image(systemName: "rectangle.portrait.and.arrow.right")
                                .font(.body)
                                .foregroundStyle(palette.icon.color)
                                .frame(width: 24)
                            VStack(alignment: .leading, spacing: 2) {
                                Text(model.sessionSignOutLabel).font(.body).foregroundStyle(palette.foreground.color)
                                Text(SettingsAccountCopy.signOutValue).font(.caption).foregroundStyle(palette.foregroundMuted.color)
                            }
                            Spacer()
                            Image(systemName: "chevron.right")
                                .font(.footnote.weight(.semibold))
                                .foregroundStyle(palette.iconMuted.color)
                        }
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .disabled(model.refreshDisabled)
                    .listRowBackground(palette.card.color)

                    Button { Task { await model.refresh() } } label: {
                        HStack(spacing: 12) {
                            Image(systemName: "arrow.clockwise")
                                .font(.body)
                                .foregroundStyle(palette.icon.color)
                                .frame(width: 24)
                            Text(SettingsAccountCopy.refresh).font(.body).foregroundStyle(palette.foreground.color)
                            Spacer()
                            Image(systemName: "chevron.right")
                                .font(.footnote.weight(.semibold))
                                .foregroundStyle(palette.iconMuted.color)
                        }
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .disabled(model.refreshDisabled)
                    .listRowBackground(palette.card.color)
                } header: {
                    sectionHeader("Session")
                }
            }
            if let web = model.webSessions {
                Section {
                    Group {
                        Text(web.intro).font(.caption).foregroundStyle(palette.foregroundMuted.color)
                        if let empty = web.empty { Text(empty).font(.caption).foregroundStyle(palette.foregroundMuted.color) }
                        if let error = web.error {
                            HStack {
                                Text(error).font(.caption).foregroundStyle(palette.danger.color)
                                Spacer()
                                Button("Retry") { Task { await model.retryWebSessions() } }
                                    .font(.caption.weight(.medium))
                                    .foregroundStyle(palette.foreground.color)
                            }
                            .buttonStyle(.settingsRowAction)
                        }
                        if let liveAlert = web.liveAlert {
                            VStack(alignment: .leading, spacing: 6) {
                                HStack(spacing: 6) {
                                    Image(systemName: "exclamationmark.triangle")
                                        .foregroundStyle(palette.danger.color)
                                    Text("New temporary web session started")
                                        .font(.caption.weight(.semibold))
                                        .foregroundStyle(palette.danger.color)
                                }
                                Text(liveAlert.origin)
                                    .font(.caption.monospaced())
                                    .foregroundStyle(palette.foreground.color)
                                if let detail = liveAlert.detail, !detail.isEmpty {
                                    Text(detail)
                                        .font(.caption)
                                        .foregroundStyle(palette.foregroundMuted.color)
                                }
                                Button("Revoke now") {
                                    Task { await model.revokeWebSession(liveAlert.sessionID) }
                                }
                                .font(.caption.weight(.semibold))
                                .foregroundStyle(palette.danger.color)
                                .buttonStyle(.settingsRowAction)
                            }
                            .padding(.vertical, 4)
                        }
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
                    .listRowBackground(palette.card.color)
                } header: {
                    sectionHeader("Active web sessions")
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
                    .listRowBackground(palette.card.color)
                } header: {
                    sectionHeader("Paired devices")
                }
            }
            // Anonymous "Not signed in" card matching SettingsAccount--default-anonymous.png
            if model.showsNotSignedIn {
                Section {
                    VStack(alignment: .leading, spacing: 8) {
                        Text(model.notSignedInTitle)
                            .font(.body.weight(.semibold))
                            .foregroundStyle(palette.foreground.color)
                        Text(SettingsAccountCopy.notSignedInDetail)
                            .font(.subheadline)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .fixedSize(horizontal: false, vertical: true)
                        if model.showsDeletionHold {
                            Text(SettingsAccountCopy.deletionHoldDetail)
                                .font(.caption)
                                .foregroundStyle(palette.foregroundMuted.color)
                                .fixedSize(horizontal: false, vertical: true)
                        }
                    }
                    .padding(16)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(palette.screen.color)
                    .clipShape(RoundedRectangle(cornerRadius: 16, style: .continuous))
                    .overlay(
                        RoundedRectangle(cornerRadius: 16, style: .continuous)
                            .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                    )
                    .listRowInsets(EdgeInsets(top: 8, leading: 0, bottom: 8, trailing: 0))
                    .listRowBackground(Color.clear)
                }
            }
            if model.showsDanger {
                Section {
                    if model.showsUnbind {
                        Button { model.requestUnbind() } label: {
                            HStack(spacing: 12) {
                                Image(systemName: "link")
                                    .font(.body)
                                    .foregroundStyle(palette.icon.color)
                                    .frame(width: 24)
                                VStack(alignment: .leading, spacing: 2) {
                                    Text(model.unbindLabel).font(.body).foregroundStyle(palette.foreground.color)
                                    Text(model.unbindSubtitle)
                                        .font(.caption)
                                        .foregroundStyle(palette.foregroundMuted.color)
                                        .fixedSize(horizontal: false, vertical: true)
                                }
                                Spacer()
                                Image(systemName: "chevron.right")
                                    .font(.footnote.weight(.semibold))
                                    .foregroundStyle(palette.iconMuted.color)
                            }
                            .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                        .disabled(model.refreshDisabled)
                        .listRowBackground(palette.card.color)
                    }
                    if model.showsDelete {
                        Button(action: model.openDelete) {
                            HStack(spacing: 12) {
                                Image(systemName: "trash")
                                    .font(.body)
                                    .foregroundStyle(palette.danger.color)
                                    .frame(width: 24)
                                VStack(alignment: .leading, spacing: 2) {
                                    Text("Delete account").font(.body.weight(.semibold)).foregroundStyle(palette.danger.color)
                                    Text("Permanently delete your GOAT Cloud account, relay access, and bindings.")
                                        .font(.caption)
                                        .foregroundStyle(palette.foregroundMuted.color)
                                        .fixedSize(horizontal: false, vertical: true)
                                }
                                Spacer()
                                Image(systemName: "chevron.right")
                                    .font(.footnote.weight(.semibold))
                                    .foregroundStyle(palette.iconMuted.color)
                            }
                            .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                        .disabled(model.refreshDisabled)
                        .accessibilityLabel("Delete account")
                        .listRowBackground(palette.card.color)
                    }
                } header: {
                    sectionHeader("Danger zone")
                }
            }
        }
        #if os(iOS)
        .listStyle(.insetGrouped)
        .navigationBarTitleDisplayMode(.inline)
        #endif
        .scrollContentBackground(.hidden)
        .background(palette.screen.color)
        .navigationTitle(SettingsRouteName.settingsAccount.localizedTitle(locale: effectiveLocale))
        .alert(model.signOutPrompt?.title ?? "", isPresented: signOutPresented) {
            Button(localizedAlertTitle(model.signOutPrompt?.cancelTitle, fallback: .actionCancel), role: .cancel) { model.cancelSignOut() }
            Button(localizedAlertTitle(model.signOutPrompt?.confirmTitle, fallback: .settingsSignOut), role: .destructive) { Task { await model.confirmSignOut() } }
        } message: {
            Text(model.signOutPrompt?.message ?? "")
        }
        .alert(model.unbindPrompt?.title ?? "", isPresented: unbindPresented) {
            Button(localizedAlertTitle(model.unbindPrompt?.cancelTitle, fallback: .actionCancel), role: .cancel) { model.cancelUnbind() }
            Button(model.unbindPrompt?.confirmTitle ?? "Unbind mesh", role: .destructive) { Task { await model.confirmUnbind() } }
        } message: {
            Text(model.unbindPrompt?.message ?? "")
        }
        .alert(model.meshDevices?.confirm?.title ?? "", isPresented: meshPresented) {
            Button(localizedAlertTitle(model.meshDevices?.confirm?.cancelTitle, fallback: .actionCancel), role: .cancel) { model.cancelMeshRevoke() }
            Button(model.meshDevices?.confirm?.confirmTitle ?? "Revoke", role: .destructive) { Task { await model.confirmMeshRevoke() } }
        } message: {
            Text(model.meshDevices?.confirm?.message ?? "")
        }
        .task { await model.load() }
    }

    private func localizedAlertTitle(_ raw: String?, fallback: GoatL10nKey) -> String {
        guard let raw, !raw.isEmpty, raw != fallback.defaultValue else {
            return GoatL10n.string(fallback, locale: effectiveLocale)
        }
        return raw
    }

    private func sectionHeader(_ text: String) -> some View {
        Text(text)
            .font(.footnote.weight(.medium))
            .foregroundStyle(palette.foregroundMuted.color)
            .textCase(nil)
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
                Text(row.origin)
                    .font(.caption.monospaced().weight(.semibold))
                    .foregroundStyle(palette.foreground.color)
                    .lineLimit(1)
                Text(row.detail).font(.caption).foregroundStyle(palette.foregroundMuted.color)
                Text(row.timeLabel)
                    .font(.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .monospacedDigit()
            }
            Spacer()
            Button(action: revoke) {
                Text(row.revokeLabel)
                    .font(.caption.weight(.medium))
                    .foregroundStyle(palette.danger.color)
                    .padding(.horizontal, 12)
                    .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                    .background(palette.screen.color)
                    .clipShape(Capsule())
                    .overlay(Capsule().strokeBorder(palette.border.color, lineWidth: 1))
            }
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
            Button(action: revoke) {
                Text(row.revokeLabel)
                    .font(.caption.weight(.medium))
                    .foregroundStyle(palette.danger.color)
                    .padding(.horizontal, 12)
                    .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                    .background(palette.screen.color)
                    .clipShape(Capsule())
                    .overlay(Capsule().strokeBorder(palette.border.color, lineWidth: 1))
            }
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
        VStack(alignment: .leading, spacing: 10) {
            Image(systemName: "desktopcomputer")
                .font(.title3)
                .foregroundStyle(palette.iconMuted.color)
                .accessibilityHidden(true)
            Text(title).font(.body.weight(.semibold)).foregroundStyle(palette.foreground.color)
            Text(detail).font(.subheadline).foregroundStyle(palette.foregroundMuted.color)
            Button(action: pair) {
                SettingsPrimaryPillLabel(title: action, compact: true)
            }
        }
        .padding(.vertical, 4)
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
        VStack(alignment: .leading, spacing: 10) {
            HStack(alignment: .top, spacing: 8) {
                Image(systemName: "exclamationmark.triangle")
                    .foregroundStyle(palette.danger.color)
                Text(error)
                    .font(.subheadline)
                    .foregroundStyle(palette.danger.color)
                    .textSelection(.enabled)
            }
            Button(action: retry) {
                SettingsOutlinedPillLabel(title: retryTitle, compact: true)
            }
            .disabled(retryDisabled)
        }
        .padding(.vertical, 4)
        // Text shares the row with the button: only the button acts (pass-12, RN runs only the pressed control).
        .buttonStyle(.settingsRowAction)
    }
}
