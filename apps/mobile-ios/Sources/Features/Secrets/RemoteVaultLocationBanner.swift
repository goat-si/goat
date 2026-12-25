import SwiftUI

/// Says that an item for this request is saved on another machine, and offers to run the step there or to send it once.
struct RemoteVaultLocationBanner: View {
    let client: any GoatCoreClientProtocol
    let threadID: String
    let card: ThreadSecretRequestCard
    let machine: String
    @State private var items: [RemoteVaultItem] = []

    var body: some View {
        RemoteVaultLocationPanel(items: items, machine: machine, maySend: RemoteVaultItem.maySend(kind: card.fieldKind)) { action in
            guard let vault = client as? any RemoteVaultClient else { return .failed }
            do {
                try await vault.useRemoteVault(threadID: threadID, requestID: card.decisionID, action: action)
                return nil
            } catch {
                return RemoteVaultFailure(error)
            }
        }
        .task(id: card.decisionID) {
            guard let vault = client as? any RemoteVaultClient, let origin = card.siteOrigin, card.canRespond,
                  RemoteVaultItem.mayHelp(kind: card.fieldKind, delivery: card.delivery, origin: origin) else { return }
            items = (try? await vault.locateRemoteVaultItems(threadID: threadID, requestID: card.decisionID, origin: origin)) ?? []
        }
    }
}

/// The banner itself, without a connection.
struct RemoteVaultLocationPanel: View {
    @Environment(\.goatPalette) private var palette
    let items: [RemoteVaultItem]
    let machine: String
    let maySend: Bool
    /// Nil when it worked.
    let perform: (RemoteVaultAction) async -> RemoteVaultFailure?
    @State private var isBusy = false
    @State private var isHidden = false
    @State private var isDone = false
    @State private var notice: String?

    init(items: [RemoteVaultItem], machine: String, maySend: Bool, notice: String? = nil,
         perform: @escaping (RemoteVaultAction) async -> RemoteVaultFailure?) {
        self.items = items
        self.machine = machine
        self.maySend = maySend
        self.perform = perform
        _notice = State(initialValue: notice)
    }

    var body: some View {
        if !isHidden, !items.isEmpty {
            VStack(alignment: .leading, spacing: 14) {
                if !isDone { ForEach(items) { row($0) } }
                if let notice {
                    Text(notice)
                        .goatScaledFont(size: 13)
                        .foregroundStyle(palette.foreground.color)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(16)
            .background(RoundedRectangle(cornerRadius: 18, style: .continuous).fill(palette.card.color))
            .overlay(RoundedRectangle(cornerRadius: 18, style: .continuous).strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.hairlineWidth))
            .accessibilityElement(children: .contain)
        }
    }

    private func row(_ item: RemoteVaultItem) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            VStack(alignment: .leading, spacing: 3) {
                Text(SecretVaultL10n.remoteVaultSaved(host: item.hostName, machine: machine))
                    .goatScaledFont(size: 14, weight: .medium)
                    .foregroundStyle(palette.foreground.color)
                    .fixedSize(horizontal: false, vertical: true)
                Text(item.label)
                    .goatScaledFont(size: 13)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .lineLimit(1)
                    .truncationMode(.middle)
            }
            VStack(spacing: 8) {
                SecretPillButton(title: SecretVaultL10n.pick("\(item.hostName)에서 실행", "Run on \(item.hostName)"), isDisabled: isBusy, fillsWidth: true) {
                    run(.runThere(item))
                }
                if maySend {
                    SecretPillButton(title: SecretVaultL10n.pick("\(item.hostName)에서 1회 전달", "Send once from \(item.hostName)"), isDisabled: isBusy, fillsWidth: true) {
                        run(.sendOnce(item))
                    }
                }
                SecretTextButton(title: SecretVaultL10n.pick("직접 입력", "Enter it here")) { isHidden = true }
            }
        }
    }

    private func run(_ action: RemoteVaultAction) {
        guard !isBusy else { return }
        isBusy = true
        notice = nil
        Task {
            let failure = await perform(action)
            isBusy = false
            isDone = failure == nil
            let text = failure.map { SecretVaultL10n.remoteVault($0, host: action.item.hostName, machine: machine) }
                ?? SecretVaultL10n.remoteVaultDone(action, machine: machine)
            notice = text
            AccessibilityNotification.Announcement(text).post()
        }
    }
}
