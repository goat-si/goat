import SwiftUI

/// Delete account (SettingsAccountDeleteRouteScreen.tsx:212-394).
/// Submit stays disabled until the acknowledgement, the email, and DELETE ACCOUNT all match (U4-21).
public struct SettingsAccountDeletePage: View {
    @Environment(\.goatPalette) private var palette
    @Bindable private var model: SettingsAccountDeleteViewModel

    public init(model: SettingsAccountDeleteViewModel) {
        self.model = model
    }

    public var body: some View {
        List {
            Section {
                Text(model.title == SettingsAccountCopy.completeTitle
                     ? "Your previous cloud account deletion did not finish. Confirm below to retry completing it."
                     : "Deleting your GOAT Cloud account is permanent and cannot be undone.")
                    .font(.subheadline)
                    .foregroundStyle(palette.foregroundMuted.color)
                Text("Permanently deleted").font(.body.weight(.semibold)).foregroundStyle(palette.foreground.color)
                Text("• GOAT Cloud account and linked sign-in identity").font(.subheadline).foregroundStyle(palette.foregroundMuted.color)
                Text("• Early Access and managed E2EE relay entitlement").font(.subheadline).foregroundStyle(palette.foregroundMuted.color)
                Text("• Remote push tokens and mesh account binding").font(.subheadline).foregroundStyle(palette.foregroundMuted.color)
                Text("• Offline computers may keep local sessions until they reconnect or you sign out locally.")
                    .font(.subheadline).foregroundStyle(palette.foregroundMuted.color)
                Text("Stays on your computer").font(.body.weight(.semibold)).foregroundStyle(palette.foreground.color)
                Text("• Local projects and git repositories").font(.subheadline).foregroundStyle(palette.foregroundMuted.color)
                Text("• Local thread history in ~/.goat2 (unless you delete local files separately)")
                    .font(.subheadline).foregroundStyle(palette.foregroundMuted.color)
                if let runs = model.activeRunsNote {
                    Text(runs).font(.subheadline).foregroundStyle(palette.foreground.color)
                    Text("Active runs will keep working locally, but cloud relay and remote sync will disconnect immediately.")
                        .font(.caption).foregroundStyle(palette.foregroundMuted.color)
                }
            } header: {
                Text("Before you delete")
            }
            Section {
                Toggle(isOn: $model.acknowledged) {
                    Text("I understand that deleting my GOAT Cloud account is permanent and cannot be undone.")
                        .font(.subheadline)
                        .foregroundStyle(palette.foreground.color)
                }
                .tint(palette.primary.color)
                .accessibilityLabel("Confirm permanent account deletion")
                if model.requiresEmail {
                    TextField("Type your account email \(model.expectedEmail)", text: $model.typedEmail)
                        .textContentType(.emailAddress)
                        .autocorrectionDisabled()
                        #if os(iOS)
                        .textInputAutocapitalization(.never)
                        .keyboardType(.emailAddress)
                        #endif
                        .accessibilityLabel("Account email confirmation")
                }
                TextField("Type DELETE ACCOUNT to confirm", text: $model.typedPhrase)
                    .autocorrectionDisabled()
                    #if os(iOS)
                    .textInputAutocapitalization(.never)
                    #endif
                    .accessibilityLabel("Type DELETE ACCOUNT")
                if let error = model.error {
                    Text(error).font(.subheadline).foregroundStyle(palette.danger.color)
                }
                Button(action: { Task { await model.submit() } }) {
                    Text(model.busy ? "Deleting account…" : (model.title == SettingsAccountCopy.completeTitle ? "Retry completing deletion" : "Permanently delete account"))
                        .font(.body.weight(.semibold))
                        .foregroundStyle(palette.danger.color)
                }
                .disabled(!model.canSubmit)
            }
        }
        #if os(iOS)
        .listStyle(.insetGrouped)
        .navigationBarTitleDisplayMode(.inline)
        #endif
        .scrollContentBackground(.hidden)
        .background(palette.screen.color)
        .navigationTitle(model.title)
    }
}
