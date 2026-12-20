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
        acknowledged ? formatTime(entry.createdAt) : "Pending"
    }

    public static func waitReasonText(for reason: OutboxMessageWaitReason?) -> String? {
        guard let reason else { return nil }
        switch reason {
        case .offline:
            return "Waiting for connection"
        case .uploadRetryExhausted:
            return "Attachment upload failed. Retry to send this message."
        case .planUnavailable(let machine):
            return "Plan mode isn't available for this engine on \(machine). Switch to Build, then send again."
        case .serverReason(let text):
            let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
            return trimmed.isEmpty ? nil : trimmed
        case .deliveryUncertain:
            return "Delivery uncertain"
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

/// Renders the footer status ("Pending" vs formatted `createdAt`) and typed wait reason below a queued user message.
public struct QueuedMessageStatusView: View {
    @Environment(\.goatPalette) private var palette
    public let entry: OutboxMessageEntry
    public let acknowledged: Bool
    public let onRetry: (() -> Void)?

    public init(
        entry: OutboxMessageEntry,
        acknowledged: Bool = false,
        onRetry: (() -> Void)? = nil
    ) {
        self.entry = entry
        self.acknowledged = acknowledged
        self.onRetry = onRetry
    }

    public var body: some View {
        let metaColor = ThreadRNFeedStyle.footerSecondaryInk(for: palette).color
        VStack(alignment: .trailing, spacing: 4) {
            Text(QueuedMessagePresentation.statusLabel(for: entry, acknowledged: acknowledged))
                .font(ThreadRNFeedStyle.footerTimestampFont)
                .foregroundStyle(metaColor)
                .goatTabularDigits()
                .lineLimit(1)

            if !acknowledged {
                QueuedMessageWaitReasonView(entry: entry, onRetry: onRetry)
            }
        }
    }
}

/// The wait reason under a queued message and, for a failed upload, Retry (RN PendingMessageWaitReason.tsx:62-139).
/// The feed's message footer already shows "Pending", so the queued bubble adds only this.
public struct QueuedMessageWaitReasonView: View {
    @Environment(\.goatPalette) private var palette
    public let entry: OutboxMessageEntry
    public let onRetry: (() -> Void)?

    public init(entry: OutboxMessageEntry, onRetry: (() -> Void)? = nil) {
        self.entry = entry
        self.onRetry = onRetry
    }

    public var body: some View {
        let metaColor = ThreadRNFeedStyle.footerSecondaryInk(for: palette).color
        VStack(alignment: .trailing, spacing: 4) {
            if let reasonText = QueuedMessagePresentation.waitReasonText(for: entry.waitReason) {
                Text(reasonText)
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(metaColor)
                    .multilineTextAlignment(.trailing)

                if QueuedMessagePresentation.offersRetry(for: entry.waitReason), let onRetry {
                    Button("Retry", action: onRetry)
                        .font(GoatTokens.Typography.caption.weight(.medium))
                        .foregroundStyle(palette.foreground.color)
                        .frame(minWidth: GoatTokens.Layout.minTouchTarget, minHeight: GoatTokens.Layout.minTouchTarget)
                        .buttonStyle(.plain)
                }
            }
        }
    }
}
