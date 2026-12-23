import SwiftUI

private struct ThreadMessageCheckDeliveryActionKey: EnvironmentKey {
    static let defaultValue: (@MainActor @Sendable () -> Void)? = nil
}

extension EnvironmentValues {
    /// Asks the host whether a message whose delivery is uncertain arrived.
    var threadMessageCheckDeliveryAction: (@MainActor @Sendable () -> Void)? {
        get { self[ThreadMessageCheckDeliveryActionKey.self] }
        set { self[ThreadMessageCheckDeliveryActionKey.self] = newValue }
    }
}

/// Check, Resend and Discard under a message the phone sent without hearing back.
struct UncertainDeliveryActionsView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Environment(\.threadMessageCheckDeliveryAction) private var check
    @Environment(\.threadMessageCancelQueuedAction) private var discard
    let onResend: (() -> Void)?

    var body: some View {
        let locale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        HStack(spacing: 18) {
            if let check { button(ThreadDetailCopy.check(locale), action: check) }
            if let onResend { button(ThreadDetailCopy.resend(locale), action: onResend) }
            if let discard { button(ThreadDetailCopy.discard(locale), isDestructive: true, action: discard) }
        }
    }

    private func button(_ title: String, isDestructive: Bool = false, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Text(title)
                .font(GoatTokens.Typography.caption.weight(.semibold))
                .foregroundStyle(isDestructive ? palette.danger.color : palette.foreground.color)
                .frame(minWidth: GoatTokens.Layout.minTouchTarget, minHeight: GoatTokens.Layout.minTouchTarget)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
    }
}

@MainActor
extension ThreadDetailViewModel {
    func checkDeliveryAction(for message: ThreadMessageItem) -> (@MainActor @Sendable () -> Void)? {
        guard case .queued(let entry) = message.localTime, entry.waitReason == .deliveryUncertain,
              !inFlightOutboxIDs.contains(entry.id) else { return nil }
        let id = entry.id
        return { [weak self] in Task { await self?.checkOutboxDelivery(id: id) } }
    }

    /// Reads the thread again. A message the host has leaves the phone's queue. One it does not have stays, and the person can
    /// resend it: the host accepts the same request id only once.
    func checkOutboxDelivery(id: String) async {
        guard !inFlightOutboxIDs.contains(id) else { return }
        await refreshFromPull()
        guard outboxEntries.contains(where: { $0.id == id }) else { return }
        guard !isMachineOffline, let live = Self.readyLiveClient(client) else {
            sendErrorMessage = ThreadDetailCopy.checkFailed(openMachineName)
            return
        }
        // An edit gives the message a new request ID, so the outbox knows it and the entry's name does not.
        guard let record = try? live.persistedOutboxRecord(entryID: id, preferredEnvironmentID: machineID) else {
            await refreshSilently(afterSave: false)
            return
        }
        let arrived = try? await live.hostHasInput(
            threadID: threadID, machineID: machineID, clientRequestID: record.clientRequestID, writtenAtMs: record.createdAtMs
        )
        switch arrived {
        case true?: await cancelOutboxEntry(id: id)
        case nil:
            sendErrorMessage = ThreadDetailCopy.checkFailed(openMachineName)
        case false?:
            sendErrorMessage = ThreadDetailCopy.notFound()
        }
    }
}
