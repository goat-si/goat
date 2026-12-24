import Foundation

/// Workspace changes from the moment this is created. NotificationCenter's own sequence starts only when a task first
/// reads it, and a change before that is lost. It stops with this object, so a reader keeps it alive. One pending change is enough: every change reads the whole list again.
final class GoatBotWorkspaceChanges: @unchecked Sendable {
    let stream: AsyncStream<Void>
    private let token: any NSObjectProtocol

    init() {
        let (stream, continuation) = AsyncStream<Void>.makeStream(bufferingPolicy: .bufferingNewest(1))
        self.stream = stream
        token = NotificationCenter.default.addObserver(forName: .goatLiveWorkspaceDidChange, object: nil, queue: nil) { _ in
            continuation.yield()
        }
    }

    deinit { NotificationCenter.default.removeObserver(token) }
}
