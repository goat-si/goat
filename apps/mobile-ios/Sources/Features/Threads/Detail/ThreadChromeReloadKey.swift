import Foundation
import SwiftUI

/// What the thread's header controls depend on. After a cold start from a link or a notification the thread can show before
/// its card, its project and its connection arrive, and Files, Terminal and Git need them.
struct ThreadChromeReadiness: Hashable, Sendable {
    var isConnected = false
    var workspaceRoot: String?
    var projectID: String?
    var branch: String?
    /// Counts loads to try again after one failed.
    var retry = 0

    /// The same facts whatever the number of retries.
    func matches(_ other: Self) -> Bool {
        var other = other
        other.retry = retry
        return self == other
    }
}

extension LiveGoatCoreClient {
    /// Read from what the host already sent, so it is cheap enough to look at on every live change.
    func threadChromeReadiness(threadID: String) -> ThreadChromeReadiness {
        guard let route = try? resolveDevSurfaceThreadRoute(scopedOrRawThreadID: threadID) else { return .init() }
        let card = frames.threadCardMetadata(
            environmentID: route.transportEnvID, rawThreadID: route.rawThreadID, remoteMachineNodeID: route.remoteMachine?.nodeID
        )
        let project = card?.projectID.flatMap { id in
            frames.catalog.liveProjects(environmentID: route.logicalEnvID).first { $0.id == id }
        }
        return ThreadChromeReadiness(
            isConnected: lock.withLock { socketIDByEnv[route.transportEnvID] != nil },
            workspaceRoot: card?.workspaceRoot ?? project?.workspaceRoot, projectID: card?.projectID, branch: card?.currentBranch
        )
    }
}

/// Follows workspace changes for one thread's header. A change names no machine and arrives several times a second with many
/// machines connected, so what the header depends on is read off the main actor and the header hears only of a difference.
@MainActor
final class ThreadChromeWorkspaceSync {
    private let retryInterval: Duration
    private var isReading = false
    private var needsRead = false
    private var lastRetry: ContinuousClock.Instant?
    private var pendingRetry: Task<Void, Never>?

    init(retryInterval: Duration = .seconds(5)) { self.retryInterval = retryInterval }

    /// Changes that arrive while one is read are folded into one more read.
    func workspaceChanged(chrome: ThreadChromeViewModel, client: any GoatCoreClientProtocol) async {
        if isReading {
            needsRead = true
            return
        }
        isReading = true
        defer { isReading = false }
        repeat {
            needsRead = false
            guard let live = ThreadDetailViewModel.readyLiveClient(client) else { return }
            let next = await Self.readiness(of: chrome.threadID, client: live)
            if !chrome.readiness.matches(next) {
                chrome.syncReadiness()
            } else if chrome.lastLoadError != nil {
                retry(chrome)
            }
        } while needsRead
    }

    /// A thread event names its thread. Only the open thread's events count, under the same retry limit.
    func threadChanged(_ userInfo: [AnyHashable: Any]?, chrome: ThreadChromeViewModel, viewModel: ThreadDetailViewModel) async {
        guard userInfo?["deltaText"] == nil, viewModel.matchesLiveThreadNotification(userInfo) else { return }
        await workspaceChanged(chrome: chrome, client: viewModel.client)
    }

    func stop() {
        pendingRetry?.cancel()
        pendingRetry = nil
    }

    private nonisolated static func readiness(of threadID: String, client: LiveGoatCoreClient) async -> ThreadChromeReadiness {
        client.threadChromeReadiness(threadID: threadID)
    }

    /// Loads a failed header again, at most once per interval. A change inside the interval is answered at its end, because it
    /// may be the last one.
    private func retry(_ chrome: ThreadChromeViewModel) {
        guard pendingRetry == nil else { return }
        let now = ContinuousClock.now
        guard let lastRetry, now < lastRetry + retryInterval else {
            lastRetry = now
            chrome.syncReadiness()
            return
        }
        let end = lastRetry + retryInterval
        pendingRetry = Task { [weak self, weak chrome] in
            try? await Task.sleep(until: end, clock: .continuous)
            guard !Task.isCancelled, let self else { return }
            self.pendingRetry = nil
            guard let chrome, chrome.lastLoadError != nil else { return }
            self.lastRetry = .now
            chrome.syncReadiness()
        }
    }
}

/// Loads the thread's header and loads it again when something it depends on arrives or changes.
struct ThreadChromeLoader: ViewModifier {
    let chrome: ThreadChromeViewModel
    let viewModel: ThreadDetailViewModel
    let thread: GoatThreadRef
    @State private var workspaceSync = ThreadChromeWorkspaceSync()

    func body(content: Content) -> some View {
        content
            .onAppear { chrome.syncReadiness() }
            .onDisappear { workspaceSync.stop() }
            .task(id: ThreadChromeReloadKey(threadID: viewModel.threadID, thread: thread, store: .shared, readiness: chrome.readiness)) {
                await chrome.load()
            }
            .onChange(of: viewModel.isDetailLoaded) { _, _ in chrome.syncReadiness() }
            .onReceive(NotificationCenter.default.publisher(for: .goatLiveWorkspaceDidChange).receive(on: DispatchQueue.main)) { _ in
                Task { await workspaceSync.workspaceChanged(chrome: chrome, client: viewModel.client) }
            }
            .onReceive(NotificationCenter.default.publisher(for: .goatLiveThreadDidChange).receive(on: DispatchQueue.main)) { note in
                Task { await workspaceSync.threadChanged(note.userInfo, chrome: chrome, viewModel: viewModel) }
            }
            // The loaded thread keeps the folder it was read with; read it again once the folder is known.
            .onChange(of: chrome.readiness.workspaceRoot) { _, root in
                guard root != nil, let detail = viewModel.feedDetail, detail.workspaceRoot == nil else { return }
                viewModel.requestLiveRefresh(debounceMs: 150)
            }
    }
}

/// The identity of a thread chrome load: the thread, its Git status revision (#6716) read under the key the
/// header's and Git sheets' actions record (P13G-03), and what the header controls depend on. A Git action that changes the
/// branch reloads the chrome, so the header's quick action follows the new status (RN reads the live Git status,
/// `ThreadGitControls.tsx:52-109`).
struct ThreadChromeReloadKey: Hashable {
    var threadID: String
    var gitStatusRevision: UInt64
    var readiness: ThreadChromeReadiness

    @MainActor
    init(threadID: String, thread: GoatThreadRef, store: ThreadGitActionFeedbackStore, readiness: ThreadChromeReadiness = .init()) {
        self.threadID = threadID
        self.gitStatusRevision = store.statusRevision(for: thread)
        self.readiness = readiness
    }
}
