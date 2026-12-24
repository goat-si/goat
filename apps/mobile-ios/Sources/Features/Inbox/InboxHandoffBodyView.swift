import SwiftUI
import UniformTypeIdentifiers
#if canImport(UIKit)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif

/// RN `HumanHandoffCard` opened state (`HumanHandoffCard.tsx:346-428`): displays `HandoffHuman`
/// instructions after `Review request` (`handoff_take_over`) and lets the person confirm completion
/// (`resolve_request` with `outcome: "accept"`).
struct InboxHandoffOpenedDetailsView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.openURL) private var openURL
    let human: InboxHandoffHuman
    let handoff: InboxHandoffRequest?
    let isDisabled: Bool
    let isBusy: Bool
    let onOpenURLFailed: (String) -> Void
    let onComplete: () -> Void

    @State private var copiedField: String?
    @State private var isUserCodeRevealed = false

    static func completionButtonTitle(for handoff: InboxHandoffRequest?) -> String {
        let kind = (handoff?.kindLabel ?? "").trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        if kind == "approval" {
            return GoatL10n.sourceText("Approve")
        }
        return GoatL10n.sourceText("I've completed this step")
    }

    /// Accepts only `http`/`https` URLs with a non-empty host (matching RN sign-in link guard).
    static func validatedSignInURL(from raw: String) -> URL? {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let url = URL(string: trimmed),
              let scheme = url.scheme?.lowercased(),
              scheme == "http" || scheme == "https",
              let host = url.host,
              !host.isEmpty else {
            return nil
        }
        return url
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text(human.location)
                .goatScaledFont(size: 14)
                .foregroundStyle(palette.foreground.color)
                .fixedSize(horizontal: false, vertical: true)

            if let fingerprint = human.fingerprint {
                VStack(alignment: .leading, spacing: 4) {
                    Text(GoatL10n.sourceText("If your server provider shows a host key, check that it matches."))
                        .goatScaledFont(size: 13)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .fixedSize(horizontal: false, vertical: true)
                    Text(fingerprint)
                        .goatScaledFont(size: 13, design: .monospaced)
                        .foregroundStyle(palette.foreground.color)
                        .textSelection(.enabled)
                        .padding(10)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .background(palette.screen.color)
                        .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                }
            }

            if let rawURL = human.url {
                InboxSubmitPill(title: GoatL10n.sourceText("Open sign-in page"), isEnabled: !isDisabled) {
                    guard let url = Self.validatedSignInURL(from: rawURL) else {
                        onOpenURLFailed(GoatL10n.sourceText("Could not open the sign-in page."))
                        return
                    }
                    #if os(iOS)
                    openURL(url) { accepted in
                        if !accepted {
                            onOpenURLFailed(GoatL10n.sourceText("Could not open the sign-in page."))
                        }
                    }
                    #else
                    openURL(url)
                    #endif
                }
            }

            if let userCode = human.userCode {
                protectedUserCodeCard(value: userCode)
            }

            if let command = human.command {
                VStack(alignment: .leading, spacing: 6) {
                    Text(GoatL10n.sourceText("Run this in your own terminal on the computer that runs GOAT. If the server asks for a password, enter it there; GOAT never sees it."))
                        .goatScaledFont(size: 13)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .fixedSize(horizontal: false, vertical: true)
                    copyableMonospaceCard(
                        fieldKey: "command",
                        label: GoatL10n.sourceText("Command"),
                        value: command,
                        isSensitive: true
                    )
                }
            }

            Text(GoatL10n.sourceText("Only you see these details. The agent never does."))
                .goatScaledFont(size: 12)
                .foregroundStyle(palette.foregroundMuted.color)
                .fixedSize(horizontal: false, vertical: true)

            InboxSubmitPill(
                title: isBusy ? InboxRequestCopy.waiting(GoatL10n.activeLocale) : Self.completionButtonTitle(for: handoff),
                isEnabled: !isDisabled,
                action: onComplete
            )
        }
    }

    /// RN `ProtectedSecretValue` parity (`HumanHandoffCard.tsx:373-380`): masked by default,
    /// concealed from passive assistive trees while hidden, and copied locally with 60s expiry.
    private func protectedUserCodeCard(value: String) -> some View {
        HStack(spacing: 8) {
            VStack(alignment: .leading, spacing: 2) {
                Text(GoatL10n.sourceText("Verification code"))
                    .goatScaledFont(size: 12, weight: .medium)
                    .foregroundStyle(palette.foregroundMuted.color)
                if isUserCodeRevealed {
                    Text(value)
                        .goatScaledFont(size: 14, design: .monospaced)
                        .foregroundStyle(palette.foreground.color)
                        .privacySensitive()
                        .textSelection(.enabled)
                        .accessibilityLabel(GoatL10n.sourceText("Verification code"))
                        .accessibilityValue(value)
                } else {
                    Text("••••••••")
                        .goatScaledFont(size: 14, design: .monospaced)
                        .foregroundStyle(palette.foreground.color)
                        .accessibilityLabel(GoatL10n.sourceText("Verification code"))
                        .accessibilityValue(GoatL10n.sourceText("Hidden"))
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)

            Button {
                isUserCodeRevealed.toggle()
            } label: {
                Text(isUserCodeRevealed ? GoatL10n.sourceText("Hide") : GoatL10n.sourceText("Reveal"))
                    .goatScaledFont(size: 12, weight: .semibold)
                    .foregroundStyle(palette.foreground.color)
                    .padding(.horizontal, 12)
                    .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                    .background(RNWorkspaceSurfaces.rnGroupedCard(for: palette), in: Capsule())
            }
            .buttonStyle(.plain)
            .disabled(isDisabled)
            .accessibilityLabel(isUserCodeRevealed ? GoatL10n.sourceText("Hide verification code") : GoatL10n.sourceText("Reveal verification code"))

            Button {
                Self.copyToPasteboard(value, isSensitive: true)
                copiedField = "code"
            } label: {
                Text(copiedField == "code" ? GoatL10n.sourceText("Copied") : GoatL10n.sourceText("Copy"))
                    .goatScaledFont(size: 12, weight: .semibold)
                    .foregroundStyle(palette.foreground.color)
                    .padding(.horizontal, 12)
                    .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                    .background(RNWorkspaceSurfaces.rnGroupedCard(for: palette), in: Capsule())
            }
            .buttonStyle(.plain)
            .disabled(isDisabled)
            .accessibilityLabel(GoatL10n.sourceText("Copy verification code"))
        }
        .padding(12)
        .background(palette.screen.color)
        .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
        .overlay {
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .stroke(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
        }
    }

    private func copyableMonospaceCard(
        fieldKey: String,
        label: String,
        value: String,
        isSensitive: Bool
    ) -> some View {
        HStack(spacing: 10) {
            VStack(alignment: .leading, spacing: 2) {
                Text(label)
                    .goatScaledFont(size: 12, weight: .medium)
                    .foregroundStyle(palette.foregroundMuted.color)
                Text(value)
                    .goatScaledFont(size: 14, design: .monospaced)
                    .foregroundStyle(palette.foreground.color)
                    .textSelection(.enabled)
            }
            .frame(maxWidth: .infinity, alignment: .leading)

            Button {
                Self.copyToPasteboard(value, isSensitive: isSensitive)
                copiedField = fieldKey
            } label: {
                Text(copiedField == fieldKey ? GoatL10n.sourceText("Copied") : GoatL10n.sourceText("Copy"))
                    .goatScaledFont(size: 12, weight: .semibold)
                    .foregroundStyle(palette.foreground.color)
                    .padding(.horizontal, 12)
                    .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                    .background(RNWorkspaceSurfaces.rnGroupedCard(for: palette), in: Capsule())
            }
            .buttonStyle(.plain)
            .disabled(isDisabled)
            .accessibilityLabel(GoatL10n.sourceText("Copy command"))
        }
        .padding(12)
        .background(palette.screen.color)
        .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
        .overlay {
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .stroke(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
        }
    }

    private static func copyToPasteboard(_ text: String, isSensitive: Bool) {
        #if canImport(UIKit)
        if isSensitive {
            UIPasteboard.general.setItems(
                [[UTType.plainText.identifier: text]],
                options: [
                    .localOnly: true,
                    .expirationDate: Date().addingTimeInterval(60),
                ]
            )
        } else {
            UIPasteboard.general.string = text
        }
        #elseif canImport(AppKit)
        let pb = NSPasteboard.general
        pb.clearContents()
        pb.setString(text, forType: .string)
        if isSensitive {
            pb.setData(Data(), forType: NSPasteboard.PasteboardType("org.nspasteboard.TransientType"))
            pb.setData(Data(), forType: NSPasteboard.PasteboardType("org.nspasteboard.ConcealedType"))
        }
        #endif
    }
}
