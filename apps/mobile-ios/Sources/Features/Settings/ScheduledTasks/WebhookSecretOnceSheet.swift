import SwiftUI
#if canImport(UIKit)
import UIKit
#endif

/// Once-only signing secret sheet (RN `WebhookSecretOnceSheet.tsx:10-37`).
/// The secret lives only in the caller's ephemeral state; Copy keeps the sheet open and Done/close discards it.
public struct WebhookSecretOnceSheet: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let secret: String
    let onCopy: () -> Void
    let onClose: () -> Void


    public init(secret: String, onCopy: @escaping () -> Void, onClose: @escaping () -> Void) {
        self.secret = secret
        self.onCopy = onCopy
        self.onClose = onClose
    }

    public var body: some View {
        NavigationStack {
            List {
                Section {
                    Text(GoatL10n.string(.scheduledTasksWebhookSecretOnceWarning))
                        .font(.subheadline)
                        .foregroundStyle(palette.foregroundMuted.color)
                    Text(secret)
                        .font(.body.monospaced())
                        .foregroundStyle(palette.foreground.color)
                        .textSelection(.enabled)
                }

                Section {
                    Button {
                        #if canImport(UIKit)
                        UIImpactFeedbackGenerator(style: .light).impactOccurred()
                        #endif
                        onCopy()
                    } label: {
                        HStack {
                            Spacer()
                            Label(GoatL10n.string(.scheduledTasksCopySecret), systemImage: "doc.on.doc")
                            Spacer()
                        }
                    }

                    Button {
                        onClose()
                    } label: {
                        HStack {
                            Spacer()
                            Text(GoatL10n.sourceText("Done", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
                                .fontWeight(.semibold)
                            Spacer()
                        }
                    }
                }
            }
            #if os(iOS)
            .listStyle(.insetGrouped)
            .navigationBarTitleDisplayMode(.inline)
            #endif
            .navigationTitle(GoatL10n.string(.scheduledTasksWebhookSigningSecretTitle))
            .tint(palette.primary.color)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(GoatL10n.sourceText("Done", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))) { onClose() }
                }
            }
        }
        // The secret is never shown again, so only Done closes the sheet.
        .interactiveDismissDisabled()
        .onDisappear { onClose() }
    }
}

/// Read-only webhook schedule details and signing-secret rotation controls on GOAT 2 hosts
/// (RN `WebhookScheduleDetails`, `SettingsScheduledTasksRouteScreen.tsx:1051-1199`).
struct SettingsScheduledTaskWebhookDetailsRows: View {
    private static let placeholders = "{{body.a.b}}, {{headers.name}}, {{query.name}}, {{body}}, {{request}}"
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Bindable var model: SettingsScheduledTaskEditorModel

    var body: some View {
        Text(GoatL10n.sourceText("The prompt can use \(Self.placeholders). The filled-in prompt is all the agent sees.", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
            .font(.footnote)
            .foregroundStyle(palette.foregroundMuted.color)

        if let address = model.webhookAddressDisplay {
            Button {
                model.copyWebhookAddress()
            } label: {
                VStack(alignment: .leading, spacing: 4) {
                    Text(address.label)
                        .font(.body)
                        .foregroundStyle(palette.foreground.color)
                    Text(address.address)
                        .font(.footnote)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .lineLimit(2)
                }
                .frame(maxWidth: .infinity, alignment: .leading)
            }
            .buttonStyle(.settingsRowAction)
            .disabled(!address.copyable)
            .accessibilityLabel(GoatL10n.sourceText("Copy webhook URL", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
        }

        if model.showsRotateSigningSecret {
            Button(role: .destructive) {
                model.requestRotateSigningSecret()
            } label: {
                HStack {
                    if model.isRotatingSecret {
                        ProgressView()
                            .padding(.trailing, 6)
                    }
                    Text(model.rotateSigningSecretLabel)
                }
            }
            .disabled(!model.canRotateSigningSecret)
        }

        if model.secretAlreadyRevealed {
            Text(model.secretAlreadyRevealedNote)
                .font(.footnote)
                .foregroundStyle(palette.foregroundMuted.color)
        }

        if model.isWebhookSignatureConfigured {
            Text(GoatL10n.sourceText("Signature check configured on desktop/web.", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
                .font(.footnote)
                .foregroundStyle(palette.foregroundMuted.color)
        }
    }
}
