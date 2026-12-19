import Foundation

/// Owns the task that consumes one terminal's output. Cancellation terminates
/// the AsyncStream iterator and tells the producer to release the subscription.
@MainActor
final class TerminalOutputSubscription {
    private var task: Task<Void, Never>?

    func start(
        makeStream: @escaping @Sendable () async throws -> AsyncThrowingStream<Data, any Error>,
        receive: @escaping @MainActor (Data) -> Void,
        fail: @escaping @MainActor (String) -> Void
    ) {
        cancel()
        task = Task {
            do {
                let stream = try await makeStream()
                for try await data in stream {
                    guard !Task.isCancelled else { break }
                    receive(data)
                }
            } catch {
                if !Task.isCancelled { fail(error.localizedDescription) }
            }
        }
    }

    func cancel() {
        task?.cancel()
        task = nil
    }
}
