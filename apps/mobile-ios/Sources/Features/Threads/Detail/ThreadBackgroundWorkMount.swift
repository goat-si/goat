import SwiftUI

/// RN `BackgroundWorkStopRequest` and `isBackgroundWorkStopPending` (`threadExecution.ts:773-790`): a sent stop keeps
/// "Stopping..." while any task it named is still listed, for at most 10 s after the call returns.
struct ThreadBackgroundStopRequest: Equatable {
    static let retryAfter: TimeInterval = 10
    var id = UUID()
    /// Tasks and agents.
    var taskIDs: [String]
    /// nil while the stop call is in flight.
    var retryAt: Date?

    func isPending(running: Set<String>, now: Date) -> Bool {
        guard let retryAt else { return true }
        return now < retryAt && taskIDs.contains(where: running.contains)
    }
}

/// The stops sent per thread (RN keeps `statusRequests` in the parent, `ThreadDetailScreen.tsx:640-645,681-686`).
@MainActor @Observable
public final class ThreadBackgroundStopStore {
    public static let shared = ThreadBackgroundStopStore()
    private(set) var requests: [GoatThreadRef: ThreadBackgroundStopRequest] = [:]

    public init() {}

    func request(for thread: GoatThreadRef) -> ThreadBackgroundStopRequest? { requests[thread] }
    func set(_ request: ThreadBackgroundStopRequest?, for thread: GoatThreadRef) { requests[thread] = request }
}

extension ThreadFloatingControlLogic {
    /// RN gates the background status on a ready thread, not on its message count (`ThreadDetailScreen.tsx:887-895`).
    static func isBackgroundReady(_ state: ThreadDetailLoadState) -> Bool {
        if case .loaded = state { return true }
        return false
    }
}

extension ThreadFloatingControlModel {
    func followBackgroundWork(environmentID: String, threadID: String, client: any GoatCoreClientProtocol) async {
        do {
            for try await work in client.subscribeThreadBackgroundWork(environmentID: environmentID, threadID: threadID) {
                guard !Task.isCancelled else { return }
                backgroundWork = work
            }
        } catch is CancellationError {
            return
        } catch {
            guard !Task.isCancelled else { return }
            backgroundWork = nil
        }
    }
}
