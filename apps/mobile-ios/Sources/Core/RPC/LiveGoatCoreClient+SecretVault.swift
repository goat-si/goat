import Foundation

/// What happened to a vault save. `uncertain` means the host may or may not have stored it.
enum VaultSaveResult: Sendable, Equatable {
    case saved(id: String, name: String)
    case nameTaken
    case refused
    case uncertain
}

/// Vault calls for one request of a thread. They go to the thread's machine, as `answerThreadSecretRequest` does.
protocol SecretVaultActionsClient: Sendable {
    func openSecretIntake(threadID: String, requestID: String) async throws -> SecretIntakeReply
    func answerThreadSecretRequest(threadID: String, requestID: String, choice: VaultChoiceItem) async throws
    func createVaultSecret(threadID: String, name: String, marker: String, value: SecretBytes) async -> VaultSaveResult
    /// The entry that carries `marker`. It throws when the host could not list its entries.
    func findVaultSecret(threadID: String, marker: String) async throws -> (id: String, name: String)?
}

extension LiveGoatCoreClient: SecretVaultActionsClient {
    func openSecretIntake(threadID: String, requestID: String) async throws -> SecretIntakeReply {
        let target = try resolveReadPageTarget(threadID: threadID, machineID: nil)
        return try await openIntake(
            environmentID: target.transportEnvironmentID, threadID: target.wireThreadID, requestID: requestID, machine: target.remoteMachineWire
        )
    }

    private func openIntake(environmentID: String, threadID: String, requestID: String, machine: [String: Any]?) async throws -> SecretIntakeReply {
        let method = "open_secret_intake", capability = SecretIntakeCapability.shared
        // A composite key names a machine behind its hub.
        let relay = TerminalLauncherLogic.parseRemoteMachineKey(environmentID)
        let hubID = relay?.environmentId ?? environmentID
        let targetID = (machine?["nodeId"] as? String) ?? relay?.nodeId ?? environmentID
        let viaHub = machine != nil || relay != nil
        var payload: [String: Any] = ["threadId": threadID, "requestId": requestID]
        if let machine { payload["machine"] = machine }
        let params = LiveGoatCoreClientProjections.encodeJSON(payload)
        // A core that cannot route the call to another machine would report that machine as offline.
        let canRoute = !viaHub || MobileWireRoutingBridge.isPhoneAllowedRemoteMachineMethod(
            method, paramsJSON: params, gateFlags: frames.catalog.effectiveRemoteCommandGateFlags(for: hubID)
        )
        guard capability.isAdvertised(by: hubID), canRoute else {
            return capability.replyWithoutReport(
                machineIDs: [targetID] + [frames.catalog.transportEnvironmentID(forLocalNodeID: targetID)].compactMap { $0 },
                viaHub: viaHub, hub: viaHub ? GoatMachineNameDirectory.shared.name(for: hubID) : nil
            )
        }
        let raw = try await performCanonicalRPCWithStructuredError(
            environmentID: environmentID, method: method, paramsJSON: params, clientRequestID: UUID().uuidString, timeoutMs: 10_000
        )
        let intake = try Self.parseSecretIntake(raw)
        capability.remember(targetID)
        return .intake(SecretIntakeCapability.deliverable(intake))
    }

    static func parseSecretIntake(_ raw: String?) throws -> SecretIntake {
        guard let root = raw.flatMap(LiveGoatCoreClientProjections.parseJSONObject),
              let intake = (root["secretIntake"] ?? (root["value"] as? [String: Any])?["secretIntake"]) as? [String: Any],
              let details = SecretVaultDetails.parse([
                  "routeTrust": intake["routeTrust"] ?? "missing", "phoneVaultCreate": intake["phoneVaultCreate"] ?? false,
                  "fileTtlSeconds": (intake["routeTrust"] as? [String: Any])?["fileTtlSeconds"] ?? NSNull(),
              ]),
              let route = details.route
        else { throw GoatCoreError.rpcFailure(message: "The machine sent an unreadable connection report.") }
        return SecretIntake(route: route, allowsPhoneVaultSave: details.allowsPhoneVaultSave, fileTtlSeconds: details.fileTtlSeconds,
                            origin: SecretVaultDetails.canonicalOrigin(intake["origin"] as? String))
    }

    func answerThreadSecretRequest(threadID: String, requestID: String, choice: VaultChoiceItem) async throws {
        try await sendSecretCall("answer_secret_request", threadID: threadID, fields: [
            "requestId": requestID, "answer": Self.encodeVaultReferenceAnswer(choice),
        ], namesThread: true)
    }

    static func encodeVaultReferenceAnswer(_ choice: VaultChoiceItem) -> [String: Any] {
        ["type": "reference", "reference": ["provider": choice.provider, "reference": choice.id]]
    }

    func createVaultSecret(threadID: String, name: String, marker: String, value: SecretBytes) async -> VaultSaveResult {
        do {
            let raw = try await sendSecretCall("create_secret", threadID: threadID, fields: [
                "name": name, "scope": "global", "description": marker, "value": value.text,
            ])
            guard let entry = Self.secretEntries(raw).first else { return .uncertain }
            return .saved(id: entry.id, name: entry.name)
        } catch let error as LiveStructuredRPCError {
            return error.reason == "already_exists" ? .nameTaken : .refused
        } catch {
            return .uncertain
        }
    }

    func findVaultSecret(threadID: String, marker: String) async throws -> (id: String, name: String)? {
        let raw = try await sendSecretCall("list_secrets", threadID: threadID, fields: [:])
        return Self.secretEntries(raw).first { $0.description == marker }.map { ($0.id, $0.name) }
    }

    @discardableResult
    private func sendSecretCall(
        _ method: String, threadID: String, fields: [String: Any], namesThread: Bool = false
    ) async throws -> String? {
        let target = try resolveReadPageTarget(threadID: threadID, machineID: nil)
        var payload = fields
        if namesThread { payload["threadId"] = target.wireThreadID }
        if let machine = target.remoteMachineWire { payload["machine"] = machine }
        return try await performCanonicalRPCWithStructuredError(
            environmentID: target.transportEnvironmentID, method: method,
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload), clientRequestID: UUID().uuidString
        )
    }

    private static func secretEntries(_ raw: String?) -> [(id: String, name: String, description: String?)] {
        guard let root = raw.flatMap(LiveGoatCoreClientProjections.parseJSONObject) else { return [] }
        let value = (root["value"] as? [String: Any]) ?? root
        let entries = (value["secrets"] as? [[String: Any]]) ?? (value["secret"] as? [String: Any]).map { [$0] } ?? []
        return entries.compactMap { entry in
            guard let id = entry["id"] as? String, let name = entry["name"] as? String else { return nil }
            return (id, name, entry["description"] as? String)
        }
    }
}

extension CutoverGatedGoatCoreClient: SecretVaultActionsClient {
    private func vault() async throws -> any SecretVaultActionsClient {
        try await ensureCutoverAllowed(operation: "answering secret request")
        guard let vault = underlying as? any SecretVaultActionsClient else {
            throw GoatCoreError.coreBindingNotAttached(operation: "secret vault")
        }
        return vault
    }

    func openSecretIntake(threadID: String, requestID: String) async throws -> SecretIntakeReply {
        guard underlying is any SecretVaultActionsClient else { return .notReported }
        return try await vault().openSecretIntake(threadID: threadID, requestID: requestID)
    }

    func answerThreadSecretRequest(threadID: String, requestID: String, choice: VaultChoiceItem) async throws {
        try await vault().answerThreadSecretRequest(threadID: threadID, requestID: requestID, choice: choice)
    }

    func createVaultSecret(threadID: String, name: String, marker: String, value: SecretBytes) async -> VaultSaveResult {
        guard let vault = try? await vault() else { return .refused }
        return await vault.createVaultSecret(threadID: threadID, name: name, marker: marker, value: value)
    }

    func findVaultSecret(threadID: String, marker: String) async throws -> (id: String, name: String)? {
        try await vault().findVaultSecret(threadID: threadID, marker: marker)
    }
}

extension DeferredLiveGoatCoreClient: SecretVaultActionsClient {
    private func vault() throws -> any SecretVaultActionsClient {
        guard let vault = resolveForPenPairing() as? any SecretVaultActionsClient else {
            throw GoatCoreError.coreBindingNotAttached(operation: "secret vault")
        }
        return vault
    }

    func openSecretIntake(threadID: String, requestID: String) async throws -> SecretIntakeReply {
        guard let vault = resolveForPenPairing() as? any SecretVaultActionsClient else { return .notReported }
        return try await vault.openSecretIntake(threadID: threadID, requestID: requestID)
    }

    func answerThreadSecretRequest(threadID: String, requestID: String, choice: VaultChoiceItem) async throws {
        try await vault().answerThreadSecretRequest(threadID: threadID, requestID: requestID, choice: choice)
    }

    func createVaultSecret(threadID: String, name: String, marker: String, value: SecretBytes) async -> VaultSaveResult {
        guard let vault = try? vault() else { return .refused }
        return await vault.createVaultSecret(threadID: threadID, name: name, marker: marker, value: value)
    }

    func findVaultSecret(threadID: String, marker: String) async throws -> (id: String, name: String)? {
        try await vault().findVaultSecret(threadID: threadID, marker: marker)
    }
}
