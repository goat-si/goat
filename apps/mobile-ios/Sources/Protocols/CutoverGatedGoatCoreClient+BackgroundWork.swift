import Foundation

extension CutoverGatedGoatCoreClient {
    public func subscribeThreadBackgroundWork(environmentID: String, threadID: String) -> AsyncThrowingStream<ThreadBackgroundWork, any Error> {
        AsyncThrowingStream(bufferingPolicy: .bufferingNewest(1)) { continuation in
            let task = Task {
                do {
                    try await ensureCutoverAllowed(operation: "subscribing to background work")
                    for try await value in underlying.subscribeThreadBackgroundWork(environmentID: environmentID, threadID: threadID) {
                        continuation.yield(value)
                    }
                    continuation.finish()
                } catch { continuation.finish(throwing: error) }
            }
            continuation.onTermination = { _ in task.cancel() }
        }
    }

    public func interruptThreadTurn(environmentID: String, threadID: String) async throws {
        try await ensureCutoverAllowed(operation: "stopping background work")
        try await underlying.interruptThreadTurn(environmentID: environmentID, threadID: threadID)
    }
}
