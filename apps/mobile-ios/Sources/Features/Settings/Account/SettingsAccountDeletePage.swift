import SwiftUI

/// Delete account (SettingsAccountDeleteRouteScreen.tsx:212-394).
/// Submit stays disabled until the acknowledgement, the email, and DELETE ACCOUNT all match (U4-21).
public struct SettingsAccountDeletePage: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.dismiss) private var dismiss
    @Environment(\.locale) private var locale
    @Bindable private var model: SettingsAccountDeleteViewModel

    private var effectiveLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }
    private func localized(_ english: GoatL10nSourceText) -> String { GoatL10n.sourceText(english, locale: effectiveLocale) }

    public init(model: SettingsAccountDeleteViewModel) {
        self.model = model
    }

    public var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 16) {
                // Card 1: Before you delete (danger border + triangle icon)
                VStack(alignment: .leading, spacing: 8) {
                    HStack(spacing: 8) {
                        Image(systemName: "exclamationmark.triangle")
                            .foregroundStyle(palette.danger.color)
                        Text(localized("Before you delete"))
                            .font(.headline)
                            .foregroundStyle(palette.danger.color)
                    }
                    Text(model.isCompletingDeletion
                         ? localized("Your previous cloud account deletion did not finish. Confirm below to retry completing it.")
                         : localized("Deleting your GOAT Cloud account is permanent and cannot be undone."))
                        .font(.subheadline)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .fixedSize(horizontal: false, vertical: true)
                }
                .padding(16)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(palette.card.color)
                .clipShape(RoundedRectangle(cornerRadius: GoatTokens.Radius.card, style: .continuous))
                .overlay(
                    RoundedRectangle(cornerRadius: GoatTokens.Radius.card, style: .continuous)
                        .strokeBorder(palette.danger.color.opacity(0.45), lineWidth: 1)
                )

                // Card 2: Permanently deleted
                VStack(alignment: .leading, spacing: 6) {
                    Text(localized("Permanently deleted"))
                        .font(.body.weight(.semibold))
                        .foregroundStyle(palette.foreground.color)
                    Text(localized("• GOAT Cloud account and linked sign-in identity"))
                    Text(localized("• Early Access and managed E2EE relay entitlement"))
                    Text(localized("• Remote push tokens and mesh account binding"))
                    Text(localized("• Offline computers may keep local sessions until they reconnect or you sign out locally."))
                }
                .font(.subheadline)
                .foregroundStyle(palette.foregroundMuted.color)
                .settingsPanelCard(palette)

                // Card 3: Stays on your computer
                VStack(alignment: .leading, spacing: 6) {
                    Text(localized("Stays on your computer"))
                        .font(.body.weight(.semibold))
                        .foregroundStyle(palette.foreground.color)
                    Text(localized("• Local projects and git repositories"))
                    Text(localized("• Local thread history in ~/.goat2 (unless you delete local files separately)"))
                }
                .font(.subheadline)
                .foregroundStyle(palette.foregroundMuted.color)
                .settingsPanelCard(palette)

                // Card 4: Active runs warning (when present)
                if let runs = model.activeRunsNote {
                    VStack(alignment: .leading, spacing: 6) {
                        Text(runs)
                            .font(.subheadline.weight(.semibold))
                            .foregroundStyle(palette.danger.color)
                        Text(localized("Active runs will keep working locally, but cloud relay and remote sync will disconnect immediately."))
                            .font(.caption)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                    .padding(16)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(palette.card.color)
                    .clipShape(RoundedRectangle(cornerRadius: GoatTokens.Radius.card, style: .continuous))
                    .overlay(
                        RoundedRectangle(cornerRadius: GoatTokens.Radius.card, style: .continuous)
                            .strokeBorder(palette.danger.color.opacity(0.45), lineWidth: 1)
                    )
                }

                // Card 5: Confirmation form
                VStack(alignment: .leading, spacing: 14) {
                    Toggle(isOn: $model.acknowledged) {
                        Text(localized("I understand that deleting my GOAT Cloud account is permanent and cannot be undone."))
                            .font(.subheadline)
                            .foregroundStyle(palette.foreground.color)
                    }
                    .tint(palette.primary.color)
                    .disabled(model.controlsDisabled)
                    .accessibilityLabel(localized("Confirm permanent account deletion"))

                    if model.requiresEmail {
                        VStack(alignment: .leading, spacing: 6) {
                            Text(localized("Type your account email (\(model.expectedEmail))"))
                                .font(.caption.weight(.medium))
                                .foregroundStyle(palette.foregroundMuted.color)
                            TextField(model.expectedEmail, text: $model.typedEmail)
                                .textContentType(.emailAddress)
                                .autocorrectionDisabled()
                                #if os(iOS)
                                .textInputAutocapitalization(.never)
                                .keyboardType(.emailAddress)
                                #endif
                                .disabled(model.controlsDisabled)
                                .settingsBorderedInput()
                                .accessibilityLabel(localized("Account email confirmation"))
                        }
                    }

                    VStack(alignment: .leading, spacing: 6) {
                        Text(localized("Type DELETE ACCOUNT to confirm"))
                            .font(.caption.weight(.medium))
                            .foregroundStyle(palette.foregroundMuted.color)
                        TextField(SettingsAccountCopy.deletePhrase, text: $model.typedPhrase)
                            .autocorrectionDisabled()
                            #if os(iOS)
                            .textInputAutocapitalization(.characters)
                            #endif
                            .disabled(model.controlsDisabled)
                            .settingsBorderedInput()
                            .accessibilityLabel(localized("Type DELETE ACCOUNT"))
                    }

                    if !model.steps.isEmpty {
                        VStack(alignment: .leading, spacing: 6) {
                            Text(localized("Deletion steps"))
                                .font(.caption.weight(.semibold))
                                .foregroundStyle(palette.foreground.color)
                            ForEach(Array(model.steps.enumerated()), id: \.offset) { _, step in
                                HStack {
                                    Text(step.step).font(.caption).foregroundStyle(palette.foreground.color)
                                    Spacer()
                                    Text(step.status).font(.caption).foregroundStyle(palette.foregroundMuted.color)
                                }
                            }
                        }
                        .padding(12)
                        .background(palette.screen.color)
                        .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                    }

                    if let error = model.error {
                        HStack(alignment: .top, spacing: 8) {
                            Image(systemName: "exclamationmark.triangle")
                                .foregroundStyle(palette.danger.color)
                            Text(SettingsAccountErrorCopy.display(error, locale: effectiveLocale))
                                .font(.subheadline)
                                .foregroundStyle(palette.danger.color)
                                .fixedSize(horizontal: false, vertical: true)
                        }
                        .padding(12)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .background(palette.danger.color.opacity(0.08))
                        .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                    }

                    Button {
                        Task { await model.submit() }
                    } label: {
                        HStack(spacing: 8) {
                            if model.controlsDisabled {
                                ProgressView().tint(palette.primaryForeground.color)
                            }
                            Text(model.submitButtonLabel)
                                .font(.body.weight(.semibold))
                        }
                        .foregroundStyle(model.canSubmit || model.controlsDisabled ? palette.primaryForeground.color : palette.foregroundMuted.color)
                        .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget)
                        .background(model.canSubmit || model.controlsDisabled ? palette.danger.color : palette.screen.color)
                        .clipShape(RoundedRectangle(cornerRadius: 14, style: .continuous))
                    }
                    .buttonStyle(.plain)
                    .disabled(!model.canSubmit)
                }
                .settingsPanelCard(palette)
            }
            .padding(.horizontal, 20)
            .padding(.top, 16)
            .padding(.bottom, 32)
        }
        .background(palette.screen.color)
        #if os(iOS)
        .navigationBarTitleDisplayMode(.inline)
        #endif
        .navigationTitle(model.title)
        .onChange(of: model.finishedNotice) { _, notice in
            if notice != nil { dismiss() }
        }
    }
}
