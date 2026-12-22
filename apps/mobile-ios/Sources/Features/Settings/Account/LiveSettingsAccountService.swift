import Foundation

/// Owner-paired requests use the selected computer's Noise identity and the grant of its current socket.
@MainActor
final class LiveSettingsAccountService: SettingsAccountServing {
    private let client: any GoatCoreClientProtocol
    private let pollInterval: Duration
    private var sessions: [String: String] = [:]
    private var devices: [String: (socket: String, ids: Set<String>)] = [:]

    static func make(_ client: any GoatCoreClientProtocol) -> LiveSettingsAccountService? {
        guard client is CutoverGatedGoatCoreClient || client is LiveGoatCoreClient else { return nil }
        return LiveSettingsAccountService(client)
    }

    init(_ client: any GoatCoreClientProtocol, pollInterval: Duration = .seconds(1)) {
        self.client = client
        self.pollInterval = pollInterval
    }

    private func authorized(_ id: String, refresh: Bool = false) async throws -> (LiveGoatCoreClient, String) {
        let live = try await mobileLiveClient(client)
        _ = try live.requireConnectedBotSettingsEnvironment(id)
        let socket = try live.requireAttachedSocket(for: id)
        guard live.frames.botSettings.snapshot(for: id).canManageAccount,
              refresh || sessions[id] == socket else {
            throw GoatCoreError.rpcFailure(message: "Refresh Account on an owner-paired computer.")
        }
        return (live, socket)
    }

    private func request(_ id: String, _ path: String, body: [String: Any]? = nil, expectedSocket: String? = nil) async throws -> (Int, [String: Any]) {
        let (live, socket) = try await authorized(id, refresh: path == "status")
        guard expectedSocket == nil || expectedSocket == socket else { throw CancellationError() }
        let request = try live.makePenHttpRequest(environmentID: id, method: body == nil ? "GET" : "POST",
            path: "/api/account/" + path, headers: ["Content-Type": "application/json", "Accept": "application/json"],
            bodyText: body.map { LiveGoatCoreClientProjections.encodeJSON($0) })
        try Task.checkCancellation()
        guard try live.requireAttachedSocket(for: id) == socket else { throw CancellationError() }
        let response: PenHttpUploadResponse
        do { response = try await live.bridge.penHttpRequest(request: request) }
        catch is CancellationError { throw CancellationError() }
        catch { throw GoatCoreError.rpcFailure(message: SettingsAccountCopy.reachComputer) }
        try Task.checkCancellation()
        guard try live.requireAttachedSocket(for: id) == socket,
              live.frames.botSettings.snapshot(for: id).canManageAccount else { throw CancellationError() }
        let object = LiveGoatCoreClientProjections.parseJSONObject(response.body)
        if path == "delete", response.status == 504 || Self.isDeletionReport(object) {
            return (response.status, object ?? [:])
        }
        guard (200..<300).contains(response.status), let object else {
            throw GoatCoreError.rpcFailure(message: Self.accountErrorMessage(status: response.status, path: path, body: object))
        }
        if path == "status" {
            if sessions[id] != socket { devices[id] = nil }
            sessions[id] = socket
        }
        return (response.status, object)
    }

    /// A deletion that did not finish answers 502, 503 or 504 with what it did so far
    /// (account_manage_http.rs:482-571). A refusal before it started carries only `error` and `message`.
    static func isDeletionReport(_ body: [String: Any]?) -> Bool {
        guard let body else { return false }
        return body["inFlight"] as? Bool == true || body["error"] as? String == "account_deletion_in_progress"
            || body["steps"] is [Any] || body["deletionPending"] is Bool || body["status"] is [String: Any]
    }

    func loadStatus(machineID: String) async throws -> SettingsAccountStatus {
        let (_, body) = try await request(machineID, "status")
        return try SettingsAccountPenResponse.status(body)
    }

    func logout(machineID: String) async throws -> SettingsAccountStatus {
        let (_, body) = try await request(machineID, "logout", body: [:])
        return try SettingsAccountPenResponse.status(body)
    }

    func unbind(machineID: String) async throws -> SettingsAccountStatus {
        let (_, body) = try await request(machineID, "unbind", body: ["confirm": true])
        return try SettingsAccountPenResponse.status(body)
    }

    func deleteAccount(machineID: String, phrase: String, email: String?) async throws -> SettingsAccountDeleteOutcome {
        guard phrase == SettingsAccountCopy.deletePhrase else { throw GoatCoreError.rpcFailure(message: SettingsAccountCopy.couldNotFinish) }
        var input: [String: Any] = ["confirm": true, "confirmPhrase": phrase, "disconnectRelay": true]
        if let email { input["confirmEmail"] = email.trimmingCharacters(in: .whitespacesAndNewlines) }
        let (code, body) = try await request(machineID, "delete", body: input)
        var result = try SettingsAccountPenResponse.delete(statusCode: code, body: body)
        if result.inFlight && !result.deleted {
            // Poll status only. A lost response is never permission to repeat the delete.
            for _ in 0..<4 {
                try await Task.sleep(for: pollInterval)
                // A status read that fails here must not discard the steps already received.
                guard let status = try? await loadStatus(machineID: machineID) else {
                    try Task.checkCancellation()
                    continue
                }
                result.status = status
                if !status.pendingDeletionSteps.isEmpty { result.steps = status.pendingDeletionSteps }
                if !status.deletionPending { break }
            }
        }
        return result
    }

    func loadWebSessions(machineID: String) async throws -> SettingsWebSessionsState {
        let (_, body) = try await request(machineID, "web-sessions")
        guard let rows = body["sessions"] as? [[String: Any]], body["storageBroken"] as? Bool != true else {
            throw GoatCoreError.rpcFailure(message: "Could not load active web sessions.")
        }
        let sessions = rows.compactMap { row -> SettingsWebSession? in
            guard let id = row["sessionId"] as? String, !id.isEmpty, let origin = row["origin"] as? String else { return nil }
            return SettingsWebSession(id: id, origin: origin, browserLabel: row["browserLabel"] as? String,
                ipRegion: row["ipRegion"] as? String, connected: row["connected"] as? Bool == true,
                expiresAt: (row["expiresAt"] as? String).flatMap { try? Date($0, strategy: .iso8601) })
        }
        return SettingsWebSessionsState(sessions: sessions, pendingRevoke: body["pendingRevokeAll"] as? Bool == true ||
            (body["pendingRevocations"] as? [String])?.isEmpty == false)
    }

    private func revoke(_ id: String, body: [String: Any]) async throws -> SettingsWebSessionRevokeResult {
        let (_, result) = try await request(id, "web-sessions/revoke", body: body)
        return SettingsWebSessionRevokeResult(pending: result["status"] as? String != "revoked")
    }

    func revokeWebSession(machineID: String, sessionID: String) async throws -> SettingsWebSessionRevokeResult {
        try await revoke(machineID, body: ["sessionId": sessionID])
    }

    func revokeAllWebSessions(machineID: String) async throws -> SettingsWebSessionRevokeResult {
        try await revoke(machineID, body: ["all": true])
    }

    func loadMeshDevices(machineID: String) async throws -> [SettingsMeshDevice] {
        let (live, socket) = try await authorized(machineID)
        let phones = try await live.accountPhones(machineID, socket: socket)
        let selfNodeID = live.lock.withLock { live.pairedMachines[machineID]?.nodeID }
        var seenNodes: Set<String> = []
        var computerRows: [SettingsMeshDevice] = []
        let catalogPeers = live.frames.catalog.liveFleetPeers().filter { $0.transportEnvironmentID == machineID }
        for peer in catalogPeers {
            let nodeID = peer.nodeID.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !nodeID.isEmpty, nodeID != selfNodeID, seenNodes.insert(nodeID).inserted else { continue }
            computerRows.append(SettingsMeshDevice(
                id: "node:" + nodeID,
                name: peer.label,
                kind: .computer,
                connected: peer.isOnline
            ))
        }
        let fleetPeers = live.frames.botSettings.snapshot(for: machineID).fleetPeers
        for peer in fleetPeers {
            let nodeID = peer.nodeID.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !nodeID.isEmpty, nodeID != selfNodeID, seenNodes.insert(nodeID).inserted else { continue }
            computerRows.append(SettingsMeshDevice(
                id: "node:" + nodeID,
                name: peer.name,
                kind: .computer,
                connected: peer.isOnline
            ))
        }
        let rows = computerRows + phones
        devices[machineID] = (socket, Set(rows.map(\.id)))
        return rows
    }

    func revokeMeshDevice(machineID: String, deviceID: String) async throws {
        let (_, socket) = try await authorized(machineID)
        guard let listed = devices[machineID], listed.socket == socket, listed.ids.contains(deviceID) else {
            throw CancellationError()
        }
        let phone = deviceID.hasPrefix("phone:")
        let body: [String: Any] = phone
            ? ["phoneId": String(deviceID.dropFirst(6))]
            : ["nodeId": String(deviceID.dropFirst(5)), "compromised": true]
        let (_, result) = try await request(machineID, "devices/revoke", body: body, expectedSocket: socket)
        guard result["revoked"] as? Bool == true else { throw GoatCoreError.rpcFailure(message: "Could not revoke device.") }
        devices[machineID]?.ids.remove(deviceID)
    }

    static func accountErrorMessage(status: Int, path: String, body: [String: Any]?) -> String {
        func nonEmpty(_ raw: String?) -> String? {
            guard let trimmed = raw?.trimmingCharacters(in: .whitespacesAndNewlines), !trimmed.isEmpty else {
                return nil
            }
            return trimmed
        }

        let nestedError = body?["error"] as? [String: Any]
        let errorCode = nonEmpty(body?["error"] as? String) ?? nonEmpty(nestedError?["code"] as? String)
        let serverMessage = nonEmpty(nestedError?["message"] as? String) ?? nonEmpty(body?["message"] as? String)

        if errorCode == "REMOTE_SELF_LOCKOUT_BLOCKED" {
            switch path {
            case "logout":
                return "Sign out must be done directly on your GOAT desktop app. Paired phones cannot sign out a remote computer to prevent self-lockout."
            case "unbind":
                return "Unbinding must be done directly on your GOAT desktop app. Paired phones cannot unbind a remote computer to prevent self-lockout."
            default:
                return serverMessage
                    ?? "This account change must be done directly on your GOAT desktop app to prevent remote self-lockout."
            }
        }
        if let serverMessage {
            return serverMessage
        }
        if let errorCode {
            return errorCode
        }
        return "Account request failed (\(status))."
    }
}
