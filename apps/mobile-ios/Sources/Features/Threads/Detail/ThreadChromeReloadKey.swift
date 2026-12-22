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

/// Loads the thread's header and loads it again when something it depends on arrives or changes.
struct ThreadChromeLoader: ViewModifier {
    let chrome: ThreadChromeViewModel
    let viewModel: ThreadDetailViewModel
    let thread: GoatThreadRef

    func body(content: Content) -> some View {
        content
            .onAppear { chrome.syncReadiness() }
            .task(id: ThreadChromeReloadKey(threadID: viewModel.threadID, thread: thread, store: .shared, readiness: chrome.readiness)) {
                await chrome.load()
            }
            .onChange(of: viewModel.isDetailLoaded) { _, _ in chrome.syncReadiness() }
            .onReceive(NotificationCenter.default.publisher(for: .goatLiveWorkspaceDidChange).receive(on: DispatchQueue.main)) { _ in
                chrome.syncReadiness()
            }
            .onReceive(NotificationCenter.default.publisher(for: .goatLiveThreadDidChange).receive(on: DispatchQueue.main)) { note in
                guard note.userInfo?["deltaText"] == nil else { return }
                chrome.syncReadiness()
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
