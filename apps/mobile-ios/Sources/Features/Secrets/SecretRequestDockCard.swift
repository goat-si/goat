import SwiftUI

/// Stage one: who asks, where the value goes, and one tap for a saved item. At most 180 pt tall at the default text size.
struct SecretRequestDockCard: View {
    @Environment(\.goatPalette) private var palette
    let card: ThreadSecretRequestCard
    let route: SecretRouteState
    let machine: String
    let isBusy: Bool
    let onChoice: (VaultChoiceItem) -> Void
    let onReview: () -> Void
    let onDecline: () -> Void
    /// Nil when no live browser of this thread can be opened.
    let onTakeOver: (() -> Void)?

    static let maxHeight: CGFloat = 180
    private static let visibleChoices = 2

    var body: some View {
        VStack(alignment: .leading, spacing: 7) {
            Text(card.label)
                .goatScaledFont(size: 16, weight: .semibold)
                .lineLimit(1)
                .foregroundStyle(palette.foreground.color)
                .accessibilityAddTraits(.isHeader)
            VStack(alignment: .leading, spacing: 2) {
                Text([card.siteOrigin, machine].compactMap { $0 }.joined(separator: " · "))
                    .goatScaledFont(size: 12, design: .monospaced)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .lineLimit(1)
                    .truncationMode(.middle)
                SecretRouteRow(state: route, machine: machine, showsDetail: false, onRetry: {}, onTrustHub: {})
            }
            // A saved item is a reference, and a machine takes none that came through another one.
            if !route.isSealed, let choices = card.vault?.choices, !choices.isEmpty { choiceRow(choices) }
            HStack(spacing: 8) {
                SecretPillButton(title: SecretVaultL10n.pick("입력", "Enter"), isPrimary: true, isDisabled: isBusy || !card.canRespond, action: onReview)
                if let onTakeOver {
                    SecretPillButton(title: SecretVaultL10n.pick("직접 조작", "Take over"), isDisabled: isBusy, action: onTakeOver)
                }
                SecretPillButton(title: SecretVaultL10n.pick("거절", "Decline"), isDisabled: isBusy || !card.canRespond, action: onDecline)
            }
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 9)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(RoundedRectangle(cornerRadius: 20, style: .continuous).fill(ThreadRNFeedStyle.cardAlt(for: palette).color))
        .overlay(RoundedRectangle(cornerRadius: 20, style: .continuous).strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.hairlineWidth))
    }

    private func choiceRow(_ choices: [VaultChoiceItem]) -> some View {
        HStack(spacing: 8) {
            ForEach(choices.prefix(Self.visibleChoices)) { choice in
                Button { onChoice(choice) } label: {
                    HStack(spacing: 6) {
                        Image(systemName: "key").font(.system(size: 12, weight: .medium)).accessibilityHidden(true)
                        Text(choice.username ?? choice.name).goatScaledFont(size: 14, weight: .medium).lineLimit(1).truncationMode(.middle)
                    }
                    .foregroundStyle(palette.foreground.color)
                    .padding(.horizontal, 12)
                    .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget)
                    .background(Capsule().fill(palette.recessedTray.color))
                }
                .buttonStyle(.plain)
                .disabled(isBusy || !card.canRespond || route.locksInput)
                .accessibilityLabel(SecretVaultL10n.pick("저장된 \(SecretVaultL10n.by(choice.name)) 응답", "Answer with saved \(choice.name)"))
            }
            if choices.count > Self.visibleChoices {
                Button(action: onReview) {
                    Text("+\(choices.count - Self.visibleChoices)")
                        .goatScaledFont(size: 14, weight: .medium)
                        .monospacedDigit()
                        .foregroundStyle(palette.foreground.color)
                        .frame(minWidth: GoatTokens.Layout.minTouchTarget, minHeight: GoatTokens.Layout.minTouchTarget)
                }
                .buttonStyle(.plain)
                .accessibilityLabel(SecretVaultL10n.pick("저장된 항목 더 보기", "More saved items"))
            }
        }
        .opacity(route.locksInput ? 0.5 : 1)
    }
}

/// The dock card with its sheet. One per request, so nothing typed for one request can reach another.
struct SecretRequestDock: View {
    @Environment(GoatNavigator.self) private var navigator: GoatNavigator?
    @Bindable var viewModel: ThreadDetailViewModel
    let card: ThreadSecretRequestCard
    @State private var flow: SecretRequestFlow
    @State private var isSheetPresented = false

    init(viewModel: ThreadDetailViewModel, card: ThreadSecretRequestCard) {
        self.viewModel = viewModel
        self.card = card
        _flow = State(initialValue: viewModel.secretFlow(for: card))
    }

    private var routeKey: String { viewModel.secretRouteKey(card.decisionID) }
    private var route: SecretRouteState { SecretRouteStore.shared.state(routeKey) ?? .checking }

    var body: some View {
        SecretRequestDockCard(
            card: card.with(vault: SecretRouteStore.shared.details(routeKey, of: card.vault)), route: route, machine: viewModel.secretMachineName(card.decisionID),
            isBusy: flow.isSending || viewModel.isDecisionBusy(card.decisionID),
            onChoice: { choice in
                let seen = route
                Task { if await !flow.send(choice, seen: seen), flow.notice != nil { isSheetPresented = true } }
            },
            onReview: { isSheetPresented = true },
            onDecline: { Task { if await !flow.decline(), flow.notice != nil { isSheetPresented = true } } },
            onTakeOver: takeOver
        )
        // A check that failed while the computer was away runs again once it is back.
        .task(id: "\(card.decisionID)|\(viewModel.isMachineOffline)") { await viewModel.checkSecretRoute(card) }
        .onChange(of: ComposerSecretState.shared.requestedSheet, initial: true) { _, key in
            guard key == routeKey else { return }
            ComposerSecretState.shared.requestedSheet = nil
            isSheetPresented = true
        }
        // The sheet goes with its dock, so the thread says why an open form vanished, unless the person answered it.
        .onDisappear {
            guard isSheetPresented, !viewModel.openSecretRequestIDs.contains(card.decisionID) else { return }
            SecretSaveLedger.shared.requestEnded(routeKey) { viewModel.sendErrorMessage = SecretVaultL10n.notice(.answeredElsewhere) }
        }
        .sheet(isPresented: $isSheetPresented, onDismiss: reopenFlow) {
            SecretRequestSheet(viewModel: viewModel, card: card, flow: flow, onTakeOver: takeOver, onScan: scan, onAccounts: openAccounts)
        }
    }

    /// Closing the sheet ends its flow: a call in flight may finish, but no answer follows it.
    private func reopenFlow() {
        flow.close()
        flow = viewModel.secretFlow(for: card)
    }

    /// Opens the pairing sheet, whose camera compares the code with the saved keys before anything is dialled.
    private var scan: ((String?) -> Void)? {
        guard let navigator, navigator.canOpen(.pair) else { return nil }
        return { environmentID in
            isSheetPresented = false
            navigator.navigate(.pair(GoatRouteParams(environmentID.map { ["routeFor": $0] } ?? ["intent": "add-server"])))
        }
    }

    private var openAccounts: (() -> Void)? {
        guard let navigator, navigator.canOpen(.settingsSecretProviders), let machineID = viewModel.machineID,
              let route = GoatRoute.settingsPageRoute(.settingsSecretProviders, GoatRouteParams(["environmentId": Self.accountsMachine(viewModel.threadID, machineID)]))
        else { return nil }
        return {
            isSheetPresented = false
            navigator.navigate(route)
        }
    }

    /// The machine that runs the thread, which can be behind the one it was opened on.
    static func accountsMachine(_ threadID: String, _ machineID: String) -> String {
        LiveGoatCoreClient.parseRemoteThreadPrefix(HostScopedThreadID.rawThreadID(from: threadID))?.nodeID ?? machineID
    }

    /// Handing back happens on the live browser screen itself.
    private var takeOver: (() -> Void)? {
        guard card.siteOrigin != nil, let navigator, let machineID = viewModel.machineID,
              !LiveSurfaceThreadIds.isRemoteMachineThread(viewModel.threadID) else { return nil }
        let actions = LiveSurfaceActions(thread: GoatThreadRef(environmentId: machineID, threadId: viewModel.threadID), navigator: navigator)
        guard actions.canOpenBrowserPreview else { return nil }
        return {
            isSheetPresented = false
            actions.openBrowserPreview()
        }
    }
}

/// The quiet line a finished request leaves in the timeline.
struct SecretReceiptRow: View {
    @Environment(\.goatPalette) private var palette
    let card: ThreadSecretRequestCard?
    let environmentID: String?

    var body: some View {
        if let card, let receipt = SecretRouteStore.shared.receipt(for: card, machine: machine) {
            HStack(alignment: .firstTextBaseline, spacing: 6) {
                Image(systemName: "lock").font(.system(size: 11, weight: .medium)).accessibilityHidden(true)
                Text(SecretVaultL10n.receipt(receipt)).goatScaledFont(size: 13).fixedSize(horizontal: false, vertical: true)
            }
            .foregroundStyle(palette.foregroundMuted.color)
            .padding(.vertical, 4)
            .accessibilityElement(children: .combine)
        }
    }

    private var machine: String {
        environmentID.flatMap { GoatMachineNameDirectory.shared.name(for: $0) } ?? SecretVaultL10n.pick("이 컴퓨터", "this computer")
    }
}
