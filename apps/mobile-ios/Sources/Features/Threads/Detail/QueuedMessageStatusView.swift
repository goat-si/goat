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

/// What holds back the messages a thread still has to send.
struct ThreadOutboxLine: Equatable, Sendable {
    var isMachineOffline = false
    /// The outbox sends a thread's messages in order. These stand behind one that failed or was never confirmed.
    var behindEarlier: Set<String> = []

    init(isMachineOffline: Bool = false, entries: [OutboxMessageEntry] = []) {
        self.isMachineOffline = isMachineOffline
        var isHeld = false
        for entry in entries where entry.isOnPhone {
            if isHeld { behindEarlier.insert(entry.id) }
            if [.failed, .unconfirmed].contains(entry.standing) { isHeld = true }
        }
    }
}

extension OutboxMessageEntry {
    /// Other entries wait in the host's own queue.
    var isOnPhone: Bool { id.hasPrefix("outbox-") }

    var standing: MobileOutboxFacts.Standing {
        switch waitReason {
        case .deliveryUncertain: return .unconfirmed
        case .uploadRetryExhausted, .planUnavailable, .conflict: return .failed
        case .offline, .serverReason, nil: break
        }
        return switch status {
        case .queued: .waiting
        case .sending: .inFlight
        case .failed: .failed
        }
    }

    func facts(in line: ThreadOutboxLine, machine: String?) -> MobileOutboxFacts {
        MobileOutboxFacts(
            standing: standing, isOnPhone: isOnPhone || waitReason == .offline, isMachineOffline: line.isMachineOffline || waitReason == .offline,
            isBehindEarlier: line.behindEarlier.contains(id), machine: machine
        )
    }
}

extension ThreadMessageItem {
    /// Nil for a message the host has.
    func outboxFacts(in line: ThreadOutboxLine, machine: String?) -> MobileOutboxFacts? {
        switch localTime {
        case .queued(let entry): entry.facts(in: line, machine: machine)
        case .sending where role == .user: MobileOutboxFacts(standing: .inFlight)
        case .sending, .now, nil: nil
        }
    }

    /// The footer shows when a waiting message was written. The line under it says what it waits for.
    func footerLabel(isQuiet: Bool) -> String {
        switch localTime {
        case .queued(let entry): return QueuedMessagePresentation.defaultTimeFormatter(entry.createdAt)
        case .sending where isQuiet && role == .user: return createdAt.map(QueuedMessagePresentation.defaultTimeFormatter) ?? ""
        case .sending, .now, nil: return ThreadMessageTimestamp.label(for: self)
        }
    }
}

@MainActor
extension ThreadDetailViewModel {
    var outboxLine: ThreadOutboxLine {
        guard !outboxEntries.isEmpty else { return ThreadOutboxLine() }
        return ThreadOutboxLine(isMachineOffline: isMachineOffline || [.offline, .reconnecting].contains(linkState), entries: outboxEntries)
    }
}

private struct ThreadOutboxLineKey: EnvironmentKey { static let defaultValue = ThreadOutboxLine() }

private struct ThreadMachineNameKey: EnvironmentKey { static let defaultValue: String? = nil }

extension EnvironmentValues {
    var threadOutboxLine: ThreadOutboxLine {
        get { self[ThreadOutboxLineKey.self] }
        set { self[ThreadOutboxLineKey.self] = newValue }
    }

    /// The computer that runs the thread on screen.
    var threadMachineName: String? {
        get { self[ThreadMachineNameKey.self] }
        set { self[ThreadMachineNameKey.self] = newValue }
    }
}

/// Lowers the bubble of a message that still waits.
struct ThreadOutboxDimming: ViewModifier {
    @Environment(\.threadOutboxLine) private var line
    let message: ThreadMessageItem

    func body(content: Content) -> some View {
        content.modifier(MobileOutboxDimming(facts: message.outboxFacts(in: line, machine: nil), start: message.createdAt ?? .distantPast))
    }
}

/// What a queued message waits for, or why it did not go, with what the person can do (RN PendingMessageWaitReason.tsx:62-139).
public struct QueuedMessageWaitReasonView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var environmentLocale
    @Environment(\.threadMachineName) private var machineName
    @Environment(\.threadOutboxLine) private var line
    @Environment(\.threadMessageEditQueuedAction) private var edit
    public let entry: OutboxMessageEntry
    public let onRetry: (() -> Void)?

    public init(entry: OutboxMessageEntry, onRetry: (() -> Void)? = nil) {
        self.entry = entry
        self.onRetry = onRetry
    }

    public var body: some View {
        let locale = GoatL10n.effectiveTypographyLocale(environmentLocale: environmentLocale)
        MobileOutboxQuietWindow(since: entry.createdAt) { isQuiet in
            let status = MobileOutboxStatusPresentation(entry.facts(in: line, machine: machineName), isQuiet: isQuiet, locale: locale)
            if status.state != .quiet { reason(status, locale) }
        }
    }

    /// The reason in the outbox's words, unless the caption says the same.
    private func detail(_ status: MobileOutboxStatusPresentation, _ locale: Locale) -> String? {
        guard entry.waitReason != .offline else { return nil }
        if let text = QueuedMessagePresentation.waitReasonText(for: entry.waitReason, machine: machineName, locale: locale) { return text }
        if case .failed(let message) = entry.status, !message.isEmpty { return message }
        return nil
    }

    private func reason(_ status: MobileOutboxStatusPresentation, _ locale: Locale) -> some View {
        let metaColor = ThreadRNFeedStyle.footerSecondaryInk(for: palette).color
        return VStack(alignment: .trailing, spacing: 4) {
            MobileOutboxCaptionLabel(status: status)
            if let detail = detail(status, locale) {
                Text(detail)
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(metaColor)
                    .multilineTextAlignment(.trailing)
            }
            if status.state == .unconfirmed { UncertainDeliveryActionsView(onResend: onRetry) }
            if status.state == .failed {
                HStack(spacing: 18) {
                    if offersRetry, let onRetry { button(GoatL10n.string(.actionRetry, locale: locale), action: onRetry) }
                    if let edit { button(BotL10n.edit(locale), action: edit) }
                }
            }
        }
    }

    /// The same words would be refused again for these two, so only Edit helps.
    private var offersRetry: Bool {
        switch entry.waitReason {
        case .planUnavailable, .conflict: false
        case .offline, .uploadRetryExhausted, .serverReason, .deliveryUncertain, nil: true
        }
    }

    private func button(_ title: String, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Text(title)
                .font(GoatTokens.Typography.caption.weight(.semibold))
                .foregroundStyle(palette.foreground.color)
                .frame(minWidth: GoatTokens.Layout.minTouchTarget, minHeight: GoatTokens.Layout.minTouchTarget)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
    }
}
