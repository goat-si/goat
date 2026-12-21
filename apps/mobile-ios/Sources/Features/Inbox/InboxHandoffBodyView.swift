import SwiftUI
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

    static func completionButtonTitle(for handoff: InboxHandoffRequest?) -> String {
        let kind = (handoff?.kindLabel ?? "").trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        if kind == "approval" {
            return "Approve"
        }
        return "I've completed this step"
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text(human.location)
                .font(.system(size: 14))
                .foregroundStyle(palette.foreground.color)
                .fixedSize(horizontal: false, vertical: true)

            if let fingerprint = human.fingerprint {
                VStack(alignment: .leading, spacing: 4) {
                    Text("If your server provider shows a host key, check that it matches.")
                        .font(.system(size: 13))
                        .foregroundStyle(palette.foregroundMuted.color)
                        .fixedSize(horizontal: false, vertical: true)
                    Text(fingerprint)
                        .font(.system(size: 13, design: .monospaced))
                        .foregroundStyle(palette.foreground.color)
                        .textSelection(.enabled)
                        .padding(10)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .background(palette.screen.color)
                        .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                }
            }

            if let rawURL = human.url {
                InboxSubmitPill(title: "Open sign-in page", isEnabled: !isDisabled) {
                    guard let url = URL(string: rawURL),
                          let scheme = url.scheme?.lowercased(),
                          scheme == "http" || scheme == "https" else {
                        onOpenURLFailed("Could not open the sign-in page.")
                        return
                    }
                    openURL(url)
                }
            }

            if let userCode = human.userCode {
                copyableMonospaceCard(
                    fieldKey: "code",
                    label: "Verification code",
                    value: userCode
                )
            }

            if let command = human.command {
                VStack(alignment: .leading, spacing: 6) {
                    Text("Run this in your own terminal on the computer that runs GOAT. If the server asks for a password, enter it there; GOAT never sees it.")
                        .font(.system(size: 13))
                        .foregroundStyle(palette.foregroundMuted.color)
                        .fixedSize(horizontal: false, vertical: true)
                    copyableMonospaceCard(
                        fieldKey: "command",
                        label: "Command",
                        value: command
                    )
                }
            }

            Text("Only you see these details. The agent never does.")
                .font(.system(size: 12))
                .foregroundStyle(palette.foregroundMuted.color)
                .fixedSize(horizontal: false, vertical: true)

            InboxSubmitPill(
                title: isBusy ? "Waiting for thread update…" : Self.completionButtonTitle(for: handoff),
                isEnabled: !isDisabled,
                action: onComplete
            )
        }
    }

    private func copyableMonospaceCard(fieldKey: String, label: String, value: String) -> some View {
        HStack(spacing: 10) {
            VStack(alignment: .leading, spacing: 2) {
                Text(label)
                    .font(.system(size: 12, weight: .medium))
                    .foregroundStyle(palette.foregroundMuted.color)
                Text(value)
                    .font(.system(size: 14, design: .monospaced))
                    .foregroundStyle(palette.foreground.color)
                    .textSelection(.enabled)
            }
            .frame(maxWidth: .infinity, alignment: .leading)

            Button {
                Self.copyToPasteboard(value)
                copiedField = fieldKey
            } label: {
                Text(copiedField == fieldKey ? "Copied" : "Copy")
                    .font(.system(size: 12, weight: .semibold))
                    .foregroundStyle(palette.foreground.color)
                    .padding(.horizontal, 12)
                    .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                    .background(RNWorkspaceSurfaces.rnGroupedCard(for: palette), in: Capsule())
            }
            .buttonStyle(.plain)
            .disabled(isDisabled)
            .accessibilityLabel("Copy \(label.lowercased())")
        }
        .padding(12)
        .background(palette.screen.color)
        .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
        .overlay {
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .stroke(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
        }
    }

    private static func copyToPasteboard(_ text: String) {
        #if canImport(UIKit)
        UIPasteboard.general.string = text
        #elseif canImport(AppKit)
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(text, forType: .string)
        #endif
    }
}
