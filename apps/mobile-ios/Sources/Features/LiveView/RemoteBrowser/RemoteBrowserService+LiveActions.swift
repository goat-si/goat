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

    func liveViewOpenTab(
        environmentID: String?,
        threadID: String,
        url: String
    ) async throws -> RemoteBrowserControlState?
}

extension LiveGoatCoreClient: GoatCoreRemoteBrowserExtendedCalling {
    public func liveViewOpenTab(environmentID: String?, threadID: String, url: String) async throws -> RemoteBrowserControlState? {
        try await performLiveViewNavigate(environmentID: environmentID, threadID: threadID, tabID: nil, url: url, openNewTab: true)
    }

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
            frames.livePreview.noteTabClosed(
                environmentID: target.transportEnvironmentID, rawThreadID: target.rawThreadID,
                remoteNodeID: target.remoteMachine?.nodeID, tabID: trimmedTab
            )
        } catch {
            throw Self.mapLiveViewError(error)
        }
    }
}

extension CutoverGatedGoatCoreClient: GoatCoreRemoteBrowserExtendedCalling {
    public func liveViewOpenTab(environmentID: String?, threadID: String, url: String) async throws -> RemoteBrowserControlState? {
        try await gated("opening browser tab") { underlying in
            guard let caller = underlying as? any GoatCoreRemoteBrowserExtendedCalling else {
                throw RemoteBrowserServiceError.refused(reason: "not_available", message: RemoteBrowserL10n.string(.newTabUnavailable))
            }
            return try await caller.liveViewOpenTab(environmentID: environmentID, threadID: threadID, url: url)
        }
    }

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
                    message: RemoteBrowserL10n.string(.closeTabUnavailable)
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
    public func liveViewOpenTab(environmentID: String?, threadID: String, url: String) async throws -> RemoteBrowserControlState? {
        guard let caller = resolveForPenPairing() as? any GoatCoreRemoteBrowserExtendedCalling else {
            throw RemoteBrowserServiceError.refused(reason: "not_available", message: RemoteBrowserL10n.string(.newTabUnavailable))
        }
        return try await caller.liveViewOpenTab(environmentID: environmentID, threadID: threadID, url: url)
    }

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
                message: RemoteBrowserL10n.string(.closeTabUnavailable)
            )
        }
        try await caller.liveViewCloseTab(
            environmentID: environmentID,
            threadID: threadID,
            tabID: tabID
        )
    }
}

/// Bridges `LiveRemoteBrowserService` to `GoatCoreRemoteBrowserExtendedCalling`.
/// Covered end-to-end by `Build21WorktreesQueueGitBrowserTests` for both `LiveGoatCoreClient`
/// and `CutoverGatedGoatCoreClient`.
extension LiveRemoteBrowserService {
    private func resolveExtendedCaller() -> (caller: any GoatCoreRemoteBrowserExtendedCalling, environmentID: String?)? {
        (client as? any GoatCoreRemoteBrowserExtendedCalling).map { ($0, environmentID) }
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

    public func openTab(threadId: String, url: String) async throws -> RemoteBrowserControlState? {
        guard let resolved = resolveExtendedCaller() else {
            throw RemoteBrowserServiceError.refused(reason: "not_available", message: RemoteBrowserL10n.string(.newTabUnavailable))
        }
        return try await resolved.caller.liveViewOpenTab(environmentID: resolved.environmentID, threadID: threadId, url: url)
    }

    public func closeTab(threadId: String, tabId: String) async throws {
        guard let resolved = resolveExtendedCaller() else {
            throw RemoteBrowserServiceError.refused(
                reason: "not_available",
                message: RemoteBrowserL10n.string(.closeTabUnavailable)
            )
        }
        try await resolved.caller.liveViewCloseTab(
            environmentID: resolved.environmentID,
            threadID: threadId,
            tabID: tabId
        )
    }
}
