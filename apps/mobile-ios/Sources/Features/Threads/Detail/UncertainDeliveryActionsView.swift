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
        let isKorean = GoatL10n.isKoreanLocale(GoatL10n.effectiveTypographyLocale(environmentLocale: locale))
        HStack(spacing: 18) {
            if let check { button(isKorean ? "확인" : "Check", action: check) }
            if let onResend { button(isKorean ? "다시 보내기" : "Resend", action: onResend) }
            if let discard { button(isKorean ? "삭제" : "Discard", isDestructive: true, action: discard) }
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
            sendErrorMessage = GoatL10n.isKoreanLocale() ? "호스트에 연결되면 다시 확인하세요." : "Check again once the host is connected."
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
            sendErrorMessage = GoatL10n.isKoreanLocale() ? "호스트가 이 메시지를 받았는지 확인하지 못했습니다." : "Could not confirm whether the host has this message."
        case false?:
            sendErrorMessage = GoatL10n.isKoreanLocale() ? "호스트가 이 메시지를 받지 못했습니다. 다시 보낼 수 있습니다." : "The host did not receive this message. You can resend it."
        }
    }
}
