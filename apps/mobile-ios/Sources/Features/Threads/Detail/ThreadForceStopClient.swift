import Foundation

// MARK: - Force Stop Client Contract (`orchestration_change` op: `force_stop`)

public struct ThreadForceStopResponse: Sendable, Equatable {
    public let status: String
    public let outcome: String?
    public let sharedWithThreadIDs: [String]

    public init(status: String, outcome: String? = nil, sharedWithThreadIDs: [String] = []) {
        self.status = status
        self.outcome = outcome
        self.sharedWithThreadIDs = sharedWithThreadIDs
    }
}

public protocol ThreadForceStopClient: Sendable {
    var supportsThreadForceStop: Bool { get }
    func forceStopThread(threadID: String, runID: String?) async throws -> ThreadForceStopResponse
}

public enum ThreadForceStopClientResolver {
    public static func resolve(_ client: any GoatCoreClientProtocol) -> (any ThreadForceStopClient)? {
        if let direct = client as? any ThreadForceStopClient, direct.supportsThreadForceStop {
            return direct
        }
        if let forwarding = client as? any GoatCoreClientForwarding,
           let ready = forwarding.readyForwardingTarget,
           let resolved = resolve(ready) {
            return resolved
        }
        return nil
    }
}

extension LiveGoatCoreClient: ThreadForceStopClient {
    public var supportsThreadForceStop: Bool { true }

    public func forceStopThread(threadID: String, runID: String?) async throws -> ThreadForceStopResponse {
        let target = try resolveReadPageTarget(threadID: threadID, machineID: nil)
        guard target.remoteMachineWire == nil else {
            throw GoatCoreError.rpcFailure(message: GoatL10n.sourceText("Force stop is only supported on the local paired host."))
        }
        let envID = target.transportEnvironmentID
        var inputPayload: [String: Any] = ["threadId": target.wireThreadID]
        if let runID = runID?.trimmingCharacters(in: .whitespacesAndNewlines), !runID.isEmpty {
            inputPayload["runId"] = runID
        }
        let params: [String: Any] = [
            "request": [
                "op": "force_stop",
                "input": inputPayload,
            ],
        ]
        let raw = try await performCanonicalRPC(
            environmentID: envID,
            method: "orchestration_change",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params),
            clientRequestID: UUID().uuidString
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let valueObj = (root["value"] as? [String: Any]) ?? root
        let forceStopObj = (valueObj["forceStop"] as? [String: Any]) ?? valueObj
        let status = (forceStopObj["status"] as? String) ?? "stopped"
        let outcome = forceStopObj["outcome"] as? String
        let shared = (forceStopObj["sharedWithThreadIds"] as? [String]) ?? []
        return ThreadForceStopResponse(status: status, outcome: outcome, sharedWithThreadIDs: shared)
    }
}

extension CutoverGatedGoatCoreClient: ThreadForceStopClient {
    public var supportsThreadForceStop: Bool { true }

    public func forceStopThread(threadID: String, runID: String?) async throws -> ThreadForceStopResponse {
        try await gated("force stopping thread") { underlying in
            guard let forceClient = underlying as? any ThreadForceStopClient else {
                throw GoatCoreError.coreBindingNotAttached(operation: "forceStopThread")
            }
            return try await forceClient.forceStopThread(threadID: threadID, runID: runID)
        }
    }
}

extension DeferredLiveGoatCoreClient: ThreadForceStopClient {
    var supportsThreadForceStop: Bool {
        guard let ready = resolvedClientIfReady() else { return true }
        return (ready as? any ThreadForceStopClient)?.supportsThreadForceStop ?? false
    }

    func forceStopThread(threadID: String, runID: String?) async throws -> ThreadForceStopResponse {
        guard let forceClient = resolveForPenPairing() as? any ThreadForceStopClient else {
            throw GoatCoreError.coreBindingNotAttached(operation: "forceStopThread")
        }
        return try await forceClient.forceStopThread(threadID: threadID, runID: runID)
    }
}
