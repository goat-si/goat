import Foundation
import SwiftUI

/// View-layer wording for queued/pending outbox entries (RN `renderMessageEntry.tsx:551,584-586`,
/// `PendingMessageWaitReason.tsx:62-139`).
public enum QueuedMessagePresentation {
    public static func statusLabel(
        for entry: OutboxMessageEntry,
        acknowledged: Bool = false,
        formatTime: (Date) -> String = Self.defaultTimeFormatter
    ) -> String {
        acknowledged ? formatTime(entry.createdAt) : ThreadDetailCopy.pending()
    }

    public static func waitReasonText(for reason: OutboxMessageWaitReason?, machine: String? = nil, locale: Locale? = nil) -> String? {
        guard let reason else { return nil }
        switch reason {
        case .offline:
            return ThreadDetailCopy.waitingForConnection(locale)
        case .uploadRetryExhausted:
            return ThreadDetailCopy.uploadFailed(locale)
        case .planUnavailable(let machine):
            return ThreadDetailCopy.planUnavailable(on: machine, locale)
        case .serverReason(let text):
            let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
            return trimmed.isEmpty ? nil : trimmed
        case .deliveryUncertain:
            return ThreadDetailCopy.unconfirmed(by: machine, locale)
        case .conflict(let message):
            let trimmed = message.trimmingCharacters(in: .whitespacesAndNewlines)
            return trimmed.isEmpty ? nil : trimmed
        }
    }

    public static func offersRetry(for reason: OutboxMessageWaitReason?) -> Bool {
        reason == .uploadRetryExhausted
    }

    public static func defaultTimeFormatter(_ date: Date) -> String {
        let formatter = DateFormatter()
        formatter.dateStyle = .none
        formatter.timeStyle = .short
        return formatter.string(from: date)
    }
}

private struct ThreadMachineNameKey: EnvironmentKey { static let defaultValue: String? = nil }

extension EnvironmentValues {
    /// The computer that runs the thread on screen.
    var threadMachineName: String? {
        get { self[ThreadMachineNameKey.self] }
        set { self[ThreadMachineNameKey.self] = newValue }
    }
}

/// The wait reason under a queued message and, for a failed upload, Retry (RN PendingMessageWaitReason.tsx:62-139).
/// The feed's message footer already shows "Pending", so the queued bubble adds only this.
public struct QueuedMessageWaitReasonView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var environmentLocale
    @Environment(\.threadMachineName) private var machineName
    public let entry: OutboxMessageEntry
    public let onRetry: (() -> Void)?

    public init(entry: OutboxMessageEntry, onRetry: (() -> Void)? = nil) {
        self.entry = entry
        self.onRetry = onRetry
    }

    public var body: some View {
        let metaColor = ThreadRNFeedStyle.footerSecondaryInk(for: palette).color
        let locale = GoatL10n.effectiveTypographyLocale(environmentLocale: environmentLocale)
        VStack(alignment: .trailing, spacing: 4) {
            if let reasonText = QueuedMessagePresentation.waitReasonText(for: entry.waitReason, machine: machineName, locale: locale) {
                Text(reasonText)
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(metaColor)
                    .multilineTextAlignment(.trailing)

                if entry.waitReason == .deliveryUncertain { UncertainDeliveryActionsView(onResend: onRetry) }
                if QueuedMessagePresentation.offersRetry(for: entry.waitReason), let onRetry {
                    Button(GoatL10n.string(.actionRetry, locale: locale), action: onRetry)
                        .font(GoatTokens.Typography.caption.weight(.medium))
                        .foregroundStyle(palette.foreground.color)
                        .frame(minWidth: GoatTokens.Layout.minTouchTarget, minHeight: GoatTokens.Layout.minTouchTarget)
                        .buttonStyle(.plain)
                }
            }
        }
    }
}
