import Foundation

/// Extended live-preview RPC seam for `resume_computer_use` (`U-P2-2`) and `live_view_close_tab` (`U-P0-4`).
public protocol GoatCoreRemoteBrowserExtendedCalling: Sendable {
    func liveViewResumeComputerUse(
        environmentID: String?,
        surface: RemoteBrowserSurface,
        threadID: String?
    ) async throws

    func liveViewCloseTab(
        environmentID: String?,
        threadID: String,
        tabID: String
    ) async throws
}

extension LiveGoatCoreClient: GoatCoreRemoteBrowserExtendedCalling {
    public func liveViewResumeComputerUse(
        environmentID: String?,
        surface: RemoteBrowserSurface,
        threadID: String?
    ) async throws {
        _ = surface
        let (transportEnvID, remoteMachineWire): (String, [String: Any]?)
        if let threadID, !threadID.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            let target = try resolveLivePreviewTarget(explicitEnvironmentID: environmentID, threadID: threadID)
            (transportEnvID, remoteMachineWire) = (target.transportEnvironmentID, target.remoteMachine?.wireObject)
        } else {
            let resolved = try resolveLivePreviewEnvironmentOnly(explicit: environmentID)
            (transportEnvID, remoteMachineWire) = (resolved.transportEnvironmentID, resolved.remoteMachine?.wireObject)
        }
        var params: [String: Any] = [:]
        if let remoteMachineWire { params["machine"] = remoteMachineWire }
        do {
            let raw = try await performCanonicalRPCWithStructuredError(
                environmentID: transportEnvID,
                method: "resume_computer_use",
                paramsJSON: params.isEmpty ? "{}" : LiveGoatCoreClientProjections.encodeJSON(params),
                clientRequestID: UUID().uuidString
            )
            let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
            let stateObj = (root["computerUseState"] as? [String: Any]) ?? root
            let stillStopped = (stateObj["emergencyStopped"] as? Bool) ?? (stateObj["stopped"] as? Bool) ?? false
            frames.livePreview.setComputerUseEmergencyStopped(stillStopped, for: transportEnvID)
        } catch {
            // If `resume_computer_use` is rejected locally by the Hub-relay allowlist for a remote machine,
            // surface a clear refusal rather than misreporting the machine as disconnected.
            if remoteMachineWire != nil, case GoatCoreError.environmentOffline = error {
                throw RemoteBrowserServiceError.refused(
                    reason: "local_ui_only",
                    message: "Remote computer-use resume requires a direct host connection or desktop."
                )
            }
            throw Self.mapLiveViewError(error)
        }
    }

    public func liveViewCloseTab(
        environmentID: String?,
        threadID: String,
        tabID: String
    ) async throws {
        let trimmedTab = tabID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedTab.isEmpty else {
            throw RemoteBrowserServiceError.failed("Tab ID cannot be empty.")
        }
        let target = try resolveLivePreviewTarget(explicitEnvironmentID: environmentID, threadID: threadID)
        var params: [String: Any] = [
            "threadId": target.rawThreadID,
            "tabId": trimmedTab,
        ]
        if let machineWire = target.remoteMachine?.wireObject {
            params["machine"] = machineWire
        }
        do {
            _ = try await performCanonicalRPCWithStructuredError(
                environmentID: target.transportEnvironmentID,
                method: "live_view_close_tab",
                paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params),
                clientRequestID: UUID().uuidString
            )
        } catch {
            throw Self.mapLiveViewError(error)
        }
    }
}

extension CutoverGatedGoatCoreClient: GoatCoreRemoteBrowserExtendedCalling {
    public func liveViewResumeComputerUse(
        environmentID: String?,
        surface: RemoteBrowserSurface,
        threadID: String?
    ) async throws {
        try await gated("resuming computer use") { underlying in
            guard let caller = underlying as? any GoatCoreRemoteBrowserExtendedCalling else {
                throw RemoteBrowserServiceError.refused(
                    reason: "not_available",
                    message: "Resume computer use is not available on this connection."
                )
            }
            try await caller.liveViewResumeComputerUse(
                environmentID: environmentID,
                surface: surface,
                threadID: threadID
            )
        }
    }

    public func liveViewCloseTab(
        environmentID: String?,
        threadID: String,
        tabID: String
    ) async throws {
        try await gated("closing browser tab") { underlying in
            guard let caller = underlying as? any GoatCoreRemoteBrowserExtendedCalling else {
                throw RemoteBrowserServiceError.refused(
                    reason: "not_available",
                    message: "Close tab is not available on this connection."
                )
            }
            try await caller.liveViewCloseTab(
                environmentID: environmentID,
                threadID: threadID,
                tabID: tabID
            )
        }
    }
}

extension DeferredLiveGoatCoreClient: GoatCoreRemoteBrowserExtendedCalling {
    public func liveViewResumeComputerUse(
        environmentID: String?,
        surface: RemoteBrowserSurface,
        threadID: String?
    ) async throws {
        guard let caller = resolveForPenPairing() as? any GoatCoreRemoteBrowserExtendedCalling else {
            throw RemoteBrowserServiceError.refused(
                reason: "not_available",
                message: "Resume computer use is not available before pairing."
            )
        }
        try await caller.liveViewResumeComputerUse(
            environmentID: environmentID,
            surface: surface,
            threadID: threadID
        )
    }

    public func liveViewCloseTab(
        environmentID: String?,
        threadID: String,
        tabID: String
    ) async throws {
        guard let caller = resolveForPenPairing() as? any GoatCoreRemoteBrowserExtendedCalling else {
            throw RemoteBrowserServiceError.refused(
                reason: "not_available",
                message: "Close tab is not available before pairing."
            )
        }
        try await caller.liveViewCloseTab(
            environmentID: environmentID,
            threadID: threadID,
            tabID: tabID
        )
    }
}

/// Bridges `LiveRemoteBrowserService` to `GoatCoreRemoteBrowserExtendedCalling` without editing
/// `GoatCoreClientProtocol+LivePreview.swift` (outside this lane's zero-overlap file boundary).
/// Covered end-to-end by `Build21WorktreesQueueGitBrowserTests` for both `LiveGoatCoreClient`
/// and `CutoverGatedGoatCoreClient`.
extension LiveRemoteBrowserService {
    private func resolveExtendedCaller() -> (caller: any GoatCoreRemoteBrowserExtendedCalling, environmentID: String?)? {
        var foundCaller: (any GoatCoreRemoteBrowserExtendedCalling)?
        var foundEnvID: String?
        for child in Mirror(reflecting: self).children {
            switch child.label {
            case "client":
                foundCaller = child.value as? any GoatCoreRemoteBrowserExtendedCalling
            case "environmentID":
                if let optionalString = child.value as? String? {
                    foundEnvID = optionalString
                }
            default:
                break
            }
        }
        guard let foundCaller else { return nil }
        return (foundCaller, foundEnvID)
    }

    public func resumeBrowserControl(surface: RemoteBrowserSurface, threadId: String) async throws {
        guard let resolved = resolveExtendedCaller() else {
            throw RemoteBrowserServiceError.refused(
                reason: "not_available",
                message: "Resume computer use is not available on this host."
            )
        }
        try await resolved.caller.liveViewResumeComputerUse(
            environmentID: resolved.environmentID,
            surface: surface,
            threadID: threadId
        )
    }

    public func closeTab(threadId: String, tabId: String) async throws {
        guard let resolved = resolveExtendedCaller() else {
            throw RemoteBrowserServiceError.refused(
                reason: "not_available",
                message: "Closing browser tabs is not available on this host."
            )
        }
        try await resolved.caller.liveViewCloseTab(
            environmentID: resolved.environmentID,
            threadID: threadId,
            tabID: tabId
        )
    }
}
