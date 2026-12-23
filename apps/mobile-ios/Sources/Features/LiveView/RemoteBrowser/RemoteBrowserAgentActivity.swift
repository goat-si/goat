import Foundation

/// What the agent does with browsers, screens and devices in one thread now.
public struct RemoteBrowserAgentActivity: Equatable, Sendable {
    /// A step that uses the browser, the screen or a device is running.
    public var stepRunning: Bool
    /// Someone stopped all agent control on the computer. Nil when the computer does not say, as behind a hub.
    public var emergencyStopped: Bool?

    public init(stepRunning: Bool = false, emergencyStopped: Bool? = nil) {
        self.stepRunning = stepRunning
        self.emergencyStopped = emergencyStopped
    }
}

/// Steps of one run follow each other with short pauses. Stop stays through them instead of coming and going.
struct RemoteBrowserStepLinger {
    static let pausesBridged = 3
    private var idleReads = pausesBridged

    mutating func isRunning(_ running: Bool) -> Bool {
        idleReads = running ? 0 : min(idleReads + 1, Self.pausesBridged)
        return idleReads < Self.pausesBridged
    }
}

extension LiveRemoteBrowserService {
    public func agentActivity(threadId: String) -> AsyncStream<RemoteBrowserAgentActivity> {
        AsyncStream(bufferingPolicy: .bufferingNewest(1)) { continuation in
            let task = Task { [client, environmentID] in
                var linger = RemoteBrowserStepLinger()
                var last: RemoteBrowserAgentActivity?
                while !Task.isCancelled {
                    if let core = client as? any GoatCoreClientProtocol, let live = await LiveGoatCoreClient.resolveLiveClient(from: core) {
                        let step = live.runningToolItems(threadID: threadId, machineID: environmentID)
                            .contains { $0.completedSeq == nil && ThreadComputerUseActivity.usesComputer($0.item) }
                        let next = RemoteBrowserAgentActivity(
                            stepRunning: linger.isRunning(step),
                            emergencyStopped: live.computerUseStopState(threadID: threadId, machineID: environmentID).hostStopped
                        )
                        if next != last { continuation.yield(next) }
                        last = next
                    }
                    do { try await Task.sleep(for: .seconds(1)) } catch { break }
                }
                continuation.finish()
            }
            continuation.onTermination = { _ in task.cancel() }
        }
    }
}
