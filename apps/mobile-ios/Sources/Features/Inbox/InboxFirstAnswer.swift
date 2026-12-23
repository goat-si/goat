import SwiftUI

/// Whether Inbox can say yet that nothing waits. The saved first screen of a launch has no items, and an empty list means
/// nothing until the computers sent theirs (RN InboxTabScreen.tsx:700-719).
protocol InboxFirstAnswerReading: Sendable {
    func isAwaitingFirstInbox() -> Bool
    /// The question may be closed without an answer (Web InboxRequestCards.tsx:736).
    func canDismissQuestion(itemID: String) -> Bool
}

extension LiveGoatCoreClient: InboxFirstAnswerReading {
    /// A computer that is away does not count, and neither does one behind another computer, whose requests come with that one's.
    func isAwaitingFirstInbox() -> Bool {
        if hasPendingHydrationRetry { return true }
        let disabled = machineStore.currentOverrides().disabledEnvironmentIDs
        let (isUndialed, reachable) = lock.withLock { () -> (Bool, [String]) in
            let usable = machineOrder.filter { pairedMachines[$0] != nil && !revokedEnvIDs.contains($0) && !disabled.contains($0) }
            // Every machine reads offline until the app dials the first one.
            let isDialed = usable.contains { (socketGenerationByEnv[$0] ?? 0) > 0 || socketIDByEnv[$0] != nil }
            return (!usable.isEmpty && !isDialed, usable.filter {
                // A computer that is away reads as connecting at every later dial too.
                socketIDByEnv[$0] != nil || (connectionStatusByEnv[$0] == .connecting && (socketGenerationByEnv[$0] ?? 0) <= 1)
            })
        }
        return isUndialed || reachable.contains { !frames.threadList.facts.hasInbox(environmentID: $0) }
    }

    func canDismissQuestion(itemID: String) -> Bool { frames.threadList.facts.isDismissible(inboxItemID: itemID) }
}

extension CutoverGatedGoatCoreClient: InboxFirstAnswerReading {
    private var inboxReader: (any InboxFirstAnswerReading)? { readyForwardingTarget as? any InboxFirstAnswerReading }
    func isAwaitingFirstInbox() -> Bool { inboxReader?.isAwaitingFirstInbox() ?? false }
    func canDismissQuestion(itemID: String) -> Bool { inboxReader?.canDismissQuestion(itemID: itemID) ?? false }
}

extension DeferredLiveGoatCoreClient: InboxFirstAnswerReading {
    /// Before the live client is up, no computer has answered.
    func isAwaitingFirstInbox() -> Bool {
        guard let ready = resolvedClientIfReady() else { return true }
        return (ready as? any InboxFirstAnswerReading)?.isAwaitingFirstInbox() ?? false
    }

    func canDismissQuestion(itemID: String) -> Bool {
        (resolvedClientIfReady() as? any InboxFirstAnswerReading)?.canDismissQuestion(itemID: itemID) ?? false
    }
}

@MainActor @Observable
final class InboxFirstAnswerModel {
    private(set) var isWaiting = false
    /// A computer that never sends its inbox must not keep the placeholder up.
    @ObservationIgnored var longest: Duration = .seconds(30)
    @ObservationIgnored private var limit: Task<Void, Never>?
    @ObservationIgnored private var hasGivenUp = false

    func update(awaiting: Bool) {
        guard awaiting, !hasGivenUp else {
            limit?.cancel()
            limit = nil
            if !awaiting { hasGivenUp = false }
            if isWaiting { isWaiting = false }
            return
        }
        if !isWaiting { isWaiting = true }
        guard limit == nil else { return }
        limit = Task { [weak self, longest] in
            try? await Task.sleep(for: longest)
            guard !Task.isCancelled else { return }
            self?.hasGivenUp = true
            self?.update(awaiting: true)
        }
    }
}

struct InboxFirstAnswerObserver: ViewModifier {
    let model: InboxFirstAnswerModel
    let workspace: WorkspaceViewModel

    func body(content: Content) -> some View {
        content
            .onAppear(perform: refresh)
            .onChange(of: workspace.machines) { refresh() }
            .onReceive(NotificationCenter.default.publisher(for: .goatLiveWorkspaceDidChange).receive(on: DispatchQueue.main)) { _ in refresh() }
    }

    private func refresh() {
        model.update(awaiting: !workspace.machines.isEmpty && (workspace.client as? any InboxFirstAnswerReading)?.isAwaitingFirstInbox() == true)
    }
}
