import Foundation

/// Lazy post-cutover client proxy owned by `GoatAppBootstrap`.
/// Defers opening `conversations.sqlite` / `shell-store.sqlite` until the first operation
/// runs AFTER `CutoverGatedGoatCoreClient` confirms Keychain cutover completed.
/// Holds a `weak` reference to `GoatAppBootstrap` (falling back honestly to `UnconfiguredGoatCoreClient`).
final class DeferredLiveGoatCoreClient: GoatCoreClientForwarding, LiveReconnectLifecycleClient, @unchecked Sendable {
    private weak var bootstrap: GoatAppBootstrap?

    init(bootstrap: GoatAppBootstrap) {
        self.bootstrap = bootstrap
    }

    func handleSceneDidBecomeActive() {
        (resolvedClientIfReady() as? any LiveReconnectLifecycleClient)?.handleSceneDidBecomeActive()
    }

    private func resolve() -> any GoatCoreClientProtocol {
        bootstrap?.resolveLiveClientPostCutover() ?? UnconfiguredGoatCoreClient()
    }

    func resolveForPenPairing() -> any GoatCoreClientProtocol { resolve() }

    func resolvedClientIfReady() -> (any GoatCoreClientProtocol)? {
        bootstrap?.resolvedLiveClientIfReady()
    }

    /// Resolves `projectsManagerClient` strictly AFTER `CutoverGatedGoatCoreClient.ensureCutoverAllowed`
    /// has confirmed Keychain cutover completed. Never called from synchronous getters.
    func resolveProjectsManagerClientPostCutover() -> (any ProjectsManagerClient)? {
        resolve().projectsManagerClient
    }

    func forwardingTarget(operation: String) async throws -> any GoatCoreClientProtocol { resolve() }

    var readyForwardingTarget: (any GoatCoreClientProtocol)? { resolvedClientIfReady() }

    func reportPullRequestRoutedState(target: GoatPullRequestTarget, state: PrState, isDraft: Bool) async {
        guard let verifier = resolvedClientIfReady() as? any PullRequestRoutingVerifying else { return }
        await verifier.reportPullRequestRoutedState(target: target, state: state, isDraft: isDraft)
    }
}

extension DeferredLiveGoatCoreClient: SentAttachmentLoading {
    func loadSentAttachment(thread: GoatThreadRef, attachment: ThreadMessageAttachment) async throws -> Data {
        guard let loader = SentAttachmentAccess.loader(resolve(), for: thread) else {
            throw GoatCoreError.coreBindingNotAttached(operation: "loadSentAttachment")
        }
        return try await loader.loadSentAttachment(thread: thread, attachment: attachment)
    }
}

extension DeferredLiveGoatCoreClient: ThreadHistorySearchClient {
    var supportsHistorySearch: Bool {
        guard let ready = resolvedClientIfReady() else { return true }
        return (ready as? any ThreadHistorySearchClient)?.supportsHistorySearch ?? false
    }

    func searchThreadHistory(environmentID: String?, threadID: String, query: String, scope: HistorySearchScope) async throws -> HistorySearchResult {
        guard let client = resolve() as? any ThreadHistorySearchClient else {
            throw GoatCoreError.coreBindingNotAttached(operation: "searchThreadHistory")
        }
        return try await client.searchThreadHistory(environmentID: environmentID, threadID: threadID, query: query, scope: scope)
    }
}

extension DeferredLiveGoatCoreClient: ThreadListActionsClient {
    private func threadListClient(_ operation: String) throws -> any ThreadListActionsClient {
        guard let list = resolve() as? any ThreadListActionsClient else {
            throw GoatCoreError.coreBindingNotAttached(operation: operation)
        }
        return list
    }

    func loadThreadListLifecycle(threadIDs: [String]) async throws -> ThreadListLifecycleSnapshot {
        guard let list = resolve() as? any ThreadListActionsClient else { return .empty }
        return try await list.loadThreadListLifecycle(threadIDs: threadIDs)
    }

    func settleThread(threadID: String) async throws { try await threadListClient("settleThread").settleThread(threadID: threadID) }
    func unsettleThread(threadID: String) async throws { try await threadListClient("unsettleThread").unsettleThread(threadID: threadID) }
    func snoozeThread(threadID: String, until: Date) async throws { try await threadListClient("snoozeThread").snoozeThread(threadID: threadID, until: until) }
    func unsnoozeThread(threadID: String) async throws { try await threadListClient("unsnoozeThread").unsnoozeThread(threadID: threadID) }
    func renameThread(threadID: String, title: String) async throws { try await threadListClient("renameThread").renameThread(threadID: threadID, title: title) }
    func deleteThread(threadID: String) async throws { try await threadListClient("deleteThread").deleteThread(threadID: threadID) }
    func markThreadUnread(threadID: String) async throws { try await threadListClient("markThreadUnread").markThreadUnread(threadID: threadID) }
    func markThreadRead(threadID: String, visitedAt: Date?) async throws { try await threadListClient("markThreadRead").markThreadRead(threadID: threadID, visitedAt: visitedAt) }
    func markThreadsRead(threadIDs: [String], visitedAt: Date?) async -> [String: any Error] {
        do {
            return try await threadListClient("markThreadsRead").markThreadsRead(threadIDs: threadIDs, visitedAt: visitedAt)
        } catch {
            return Dictionary(threadIDs.map { ($0, error) }, uniquingKeysWith: { first, _ in first })
        }
    }
    func moveThread(threadID: String, direction: ThreadListMoveDirection) async throws { try await threadListClient("moveThread").moveThread(threadID: threadID, direction: direction) }
    func setThreadAutoSettle(threadID: String, enabled: Bool) async throws { try await threadListClient("setThreadAutoSettle").setThreadAutoSettle(threadID: threadID, enabled: enabled) }
    func turnThreadIntoProject(threadID: String) async throws { try await threadListClient("turnThreadIntoProject").turnThreadIntoProject(threadID: threadID) }
    func regenerateThreadTitle(threadID: String) async throws { try await threadListClient("regenerateThreadTitle").regenerateThreadTitle(threadID: threadID) }
}
