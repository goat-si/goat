import SwiftUI

/// A live visual's script error, as RN reads it from the bridge (`LiveVisualWebView.tsx:192-201`): the message trimmed and
/// cut to 500 characters, or "Render error" when it is empty.
public enum LiveHtmlRuntimeError {
    public static let fallbackMessage = "Render error"
    public static let maxMessageLength = 500

    public static func message(fromBridgeBody body: [String: Any]) -> String {
        let raw = (body["message"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        return raw.isEmpty ? fallbackMessage : String(raw.prefix(maxMessageLength))
    }
}

/// What a crashed web content process leads to (RN `handleProcessTerminated`, `LiveVisualWebView.tsx:1491-1510`):
/// the visual reloads up to three times; after that the card shows the error banner.
public struct LiveHtmlCrashRecovery: Equatable, Sendable {
    public static let maxRecoveries = 3
    public static let repeatedTerminationMessage = "Visual process terminated repeatedly."

    public enum Action: Equatable, Sendable {
        case reload
        case showError(String)
    }

    public private(set) var crashCount = 0

    public init() {}

    public mutating func processTerminated() -> Action {
        crashCount += 1
        return crashCount > Self.maxRecoveries ? .showError(Self.repeatedTerminationMessage) : .reload
    }
}

/// RN's visual error banner under the card (`LiveVisualWebView.tsx:1831-1858`): "Visual error: …" on two lines at most,
/// Fix only when the caller can fix it, and Dismiss, which hides the banner and keeps the visual.
struct LiveHtmlErrorBanner: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let message: String
    let onFix: ((String) -> Void)?
    let onDismiss: () -> Void

    static func actionLabels(canFix: Bool) -> [String] { canFix ? ["Fix", "Dismiss"] : ["Dismiss"] }

    var body: some View {
        let locale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        let shownMessage: String = switch message {
        case LiveHtmlRuntimeError.fallbackMessage: GoatL10n.sourceText("Render error", locale: locale)
        case LiveHtmlCrashRecovery.repeatedTerminationMessage: GoatL10n.sourceText("Visual process terminated repeatedly.", locale: locale)
        default: message
        }
        HStack(spacing: 8) {
            Text(GoatL10n.sourceText("Visual error: \(shownMessage)", locale: locale))
                .font(.caption)
                .foregroundStyle(palette.danger.color)
                .lineLimit(2)
                .frame(maxWidth: .infinity, alignment: .leading)
            HStack(spacing: 6) {
                if let onFix {
                    Button { onFix(message) } label: {
                        Text(GoatL10n.sourceText("Fix", locale: locale))
                            .font(.caption.weight(.medium))
                            .foregroundStyle(palette.primaryForeground.color)
                            .padding(.horizontal, 12)
                            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                            .background(RoundedRectangle(cornerRadius: 8, style: .continuous).fill(palette.primary.color))
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel(GoatL10n.sourceText("Fix visual error", locale: locale))
                }
                Button(action: onDismiss) {
                    Text(GoatL10n.sourceText("Dismiss", locale: locale))
                        .font(.caption)
                        .foregroundStyle(palette.foreground.color)
                        .padding(.horizontal, 10)
                        .frame(minWidth: GoatTokens.Layout.minTouchTarget, minHeight: GoatTokens.Layout.minTouchTarget)
                        .background(RoundedRectangle(cornerRadius: 8, style: .continuous).fill(palette.card.color))
                        .overlay(RoundedRectangle(cornerRadius: 8, style: .continuous).strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth))
                }
                .buttonStyle(.plain)
                .accessibilityLabel(GoatL10n.sourceText("Dismiss visual error", locale: locale))
            }
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 8)
        .background(RoundedRectangle(cornerRadius: 12, style: .continuous).fill(palette.danger.color.opacity(0.10)))
        .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(palette.danger.color.opacity(0.35), lineWidth: GoatTokens.Layout.borderWidth))
        .accessibilityElement(children: .contain)
        .accessibilityAddTraits(.isStaticText)
    }
}
