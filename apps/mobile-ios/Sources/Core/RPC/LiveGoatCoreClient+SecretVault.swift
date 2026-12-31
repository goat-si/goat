import Foundation

/// What happened to a vault save. `uncertain` means the host may or may not have stored it.
enum VaultSaveResult: Sendable, Equatable {
    case saved(id: String, name: String)
    case nameTaken
    case refused
    /// Nothing was sent, because the checked connection is gone.
    case routeMoved
    case uncertain
}

/// The connection that was checked is no longer the one a call would use. Nothing was sent.
struct SecretRouteMoved: Error {}

/// Vault calls for one request of a thread. They go to the thread's machine, as `answerThreadSecretRequest` does.
protocol SecretVaultActionsClient: Sendable {
    func openSecretIntake(threadID: String, requestID: String, request: SecretRequestFacts) async throws -> SecretIntakeCheck
    /// Seals, asks the person and sends one envelope. `willSend` runs right before it leaves. It throws `SealedAnswerError`,
    /// `SecretRouteMoved`, or the host's clear refusal.
    func sendSealedAnswer(
        threadID: String, requestID: String, submission: InboxSecretSubmission, expectedKind: InboxSecretRequestKind,
        ticket: SealedAnswerTicket, pin: SecretRoutePin, willSend: @escaping @MainActor @Sendable () -> Void
    ) async throws
    func answerThreadSecretRequest(
        threadID: String, requestID: String, submission: InboxSecretSubmission, expectedKind: InboxSecretRequestKind, pin: SecretRoutePin?
    ) async throws
    func answerThreadSecretRequest(threadID: String, requestID: String, choice: VaultChoiceItem, pin: SecretRoutePin?) async throws
    /// Uses a card of the machine's vault, which keeps no security code.
    func answerThreadSecretRequest(threadID: String, requestID: String, card: VaultChoiceItem, code: String, pin: SecretRoutePin) async throws
    func createVaultSecret(threadID: String, name: String, marker: String, value: SecretBytes, pin: SecretRoutePin?) async -> VaultSaveResult
    /// The entry that carries `marker`. It throws when the host could not list its entries.
    func findVaultSecret(threadID: String, marker: String, pin: SecretRoutePin?) async throws -> (id: String, name: String)?
}

extension SecretVaultActionsClient {
    func sendSealedAnswer(
        threadID: String, requestID: String, submission: InboxSecretSubmission, expectedKind: InboxSecretRequestKind,
        ticket: SealedAnswerTicket, pin: SecretRoutePin, willSend: @escaping @MainActor @Sendable () -> Void
    ) async throws { throw SealedAnswerError.notSealed }

    func answerThreadSecretRequest(threadID: String, requestID: String, card: VaultChoiceItem, code: String, pin: SecretRoutePin) async throws {
        throw GoatCoreError.coreBindingNotAttached(operation: "secret vault")
    }
}

extension LiveGoatCoreClient: SecretVaultActionsClient {
    func openSecretIntake(threadID: String, requestID: String, request: SecretRequestFacts = SecretRequestFacts()) async throws -> SecretIntakeCheck {
        let target = try resolveReadPageTarget(threadID: threadID, machineID: nil)
        let method = "open_secret_intake", capability = SecretIntakeCapability.shared
        let environmentID = target.transportEnvironmentID, machine = target.remoteMachineWire
        // A composite key names a machine behind its hub.
        let relay = TerminalLauncherLogic.parseRemoteMachineKey(environmentID)
        let hubID = relay?.environmentId ?? environmentID
        let targetID = target.remoteMachineNodeID ?? relay?.nodeId ?? environmentID
        let viaHub = machine != nil || relay != nil
        // Both names come from the pairing record. A machine behind a hub has none, and its name is only the hub's word.
        let paired = lock.withLock { pairedMachines[hubID]?.displayName }
        let hub = viaHub ? paired : nil
        // The exact record of the machine, never one that an alias or a node id leads to.
        let ownName = lock.withLock { pairedMachines[viaHub ? targetID : hubID]?.displayName }
        let pin = SecretRoutePin(environmentID: environmentID, nodeID: target.remoteMachineNodeID, socketID: secretSocketID(environmentID))
        // Without a live connection there is nothing to check, and the call could take another way.
        guard pin.socketID != nil else { throw GoatCoreError.environmentOffline(environmentID: environmentID) }
        var payload: [String: Any] = ["threadId": target.wireThreadID, "requestId": requestID]
        if let machine { payload["machine"] = machine }
        let params = LiveGoatCoreClientProjections.encodeJSON(payload)
        // A core that cannot route the call to another machine would report that machine as offline.
        let canRoute = !viaHub || MobileWireRoutingBridge.isPhoneAllowedRemoteMachineMethod(
            method, paramsJSON: params, gateFlags: frames.catalog.effectiveRemoteCommandGateFlags(for: hubID)
        )
        guard capability.isAdvertised(by: hubID), canRoute else {
            let reply = capability.replyWithoutReport(
                machineIDs: [targetID] + [frames.catalog.transportEnvironmentID(forLocalNodeID: targetID)].compactMap { $0 },
                viaHub: viaHub, hub: hub, hubID: hubID
            )
            return SecretIntakeCheck(reply: reply, pin: pin, machineName: ownName)
        }
        let raw = try await performCanonicalRPCWithStructuredError(
            environmentID: environmentID, method: method, paramsJSON: params, clientRequestID: UUID().uuidString, timeoutMs: 10_000,
            expectedSocketID: pin.socketID
        )
        var intake = try Self.parseSecretIntake(raw)
        capability.remember(targetID)
        // A card is no answer by reference. The route also stays the same when only the cards change.
        let (offered, skip) = (intake.choices, intake.skip)
        if request.kind == "card" { (intake.choices, intake.skip) = (nil, nil) }
        var check = SecretIntakeCheck(
            reply: SecretIntakeCapability.reply(intake, viaHub: viaHub, hub: hub, hubID: hubID), pin: pin, machineName: ownName,
            choices: intake.choices, skip: skip
        )
        if viaHub {
            applySealingRule(to: &check, intake: intake, targetID: targetID, hubID: hubID,
                             threadID: target.wireThreadID, requestID: requestID, request: request)
        } else if intake.route.tier == .directUnpinnedSas {
            applyDirectCheck(to: &check, intake: intake, environmentID: environmentID)
        }
        if request.kind == "card", !viaHub { check.cards = SavedCards(offered, origin: request.origin) }
        return check
    }

    func secretSocketID(_ environmentID: String) -> String? {
        let hubID = TerminalLauncherLogic.parseRemoteMachineKey(environmentID)?.environmentId
        return lock.withLock { socketIDByEnv[environmentID] ?? hubID.flatMap { socketIDByEnv[$0] } }
    }

    static func parseSecretIntake(_ raw: String?) throws -> SecretIntake {
        guard let root = raw.flatMap(LiveGoatCoreClientProjections.parseJSONObject),
              let intake = (root["secretIntake"] ?? (root["value"] as? [String: Any])?["secretIntake"]) as? [String: Any],
              let details = SecretVaultDetails.parse([
                  "routeTrust": intake["routeTrust"] ?? "missing", "phoneVaultCreate": intake["phoneVaultCreate"] ?? false,
                  "fileTtlSeconds": (intake["routeTrust"] as? [String: Any])?["fileTtlSeconds"] ?? NSNull(),
              ]),
              let route = details.route
        else { throw GoatCoreError.rpcFailure(message: GoatL10n.sourceText("The machine sent an unreadable connection report.")) }
        // Only the site is read here. Keys and the machine id stay in the raw offer, which the shared Rust code checks.
        let offer = intake["offer"] as? [String: Any]
        let meta = offer?["meta"] as? [String: Any]
        let hasChoices = intake["vaultChoices"].map { !($0 is NSNull) } ?? false, hasSkip = intake["vaultSkip"].map { !($0 is NSNull) } ?? false
        let saved = hasChoices || hasSkip
            ? SecretVaultDetails.parse(["kind": "secret", "vaultChoices": intake["vaultChoices"] ?? [], "vaultSkip": intake["vaultSkip"] ?? NSNull()])
            : nil
        return SecretIntake(
            route: route, allowsPhoneVaultSave: details.allowsPhoneVaultSave, fileTtlSeconds: details.fileTtlSeconds,
            origin: SecretVaultDetails.canonicalOrigin(meta?["canonicalOrigin"] as? String),
            offerJSON: offer.map(LiveGoatCoreClientProjections.encodeJSON),
            isSealedHop: (intake["routeTrust"] as? [String: Any])?["kind"] as? String == "hub_forwarded_sealed",
            choices: hasChoices || saved?.skip == .sandboxBypass ? saved?.choices : nil, skip: saved?.skip
        )
    }

    func answerThreadSecretRequest(
        threadID: String, requestID: String, submission: InboxSecretSubmission, expectedKind: InboxSecretRequestKind, pin: SecretRoutePin?
    ) async throws {
        try await sendSecretCall("answer_secret_request", threadID: threadID, fields: [
            "requestId": requestID, "answer": try Self.encodeThreadSecretRequestAnswer(submission: submission, expectedKind: expectedKind),
        ], namesThread: true, pin: pin)
    }

    func answerThreadSecretRequest(threadID: String, requestID: String, choice: VaultChoiceItem, pin: SecretRoutePin?) async throws {
        try await sendSecretCall("answer_secret_request", threadID: threadID, fields: [
            "requestId": requestID, "answer": Self.encodeVaultReferenceAnswer(choice),
        ], namesThread: true, pin: pin)
    }

    func answerThreadSecretRequest(threadID: String, requestID: String, card: VaultChoiceItem, code: String, pin: SecretRoutePin) async throws {
        try await sendSecretCall("answer_secret_request", threadID: threadID, fields: [
            "requestId": requestID, "answer": ["type": "use_saved_card", "vaultItemId": card.id, "cvc": code],
        ], namesThread: true, pin: pin)
    }

    static func encodeVaultReferenceAnswer(_ choice: VaultChoiceItem) -> [String: Any] {
        ["type": "reference", "reference": ["provider": choice.provider, "reference": choice.id]]
    }

    /// Reasons with which the host says that it stored nothing. Any other error leaves the outcome open.
    static let refusedSaveReasons: Set<String> = ["invalid_name", "invalid_request", "resource_exhausted", "not_available"]

    func createVaultSecret(threadID: String, name: String, marker: String, value: SecretBytes, pin: SecretRoutePin?) async -> VaultSaveResult {
        do {
            let raw = try await sendSecretCall("create_secret", threadID: threadID, fields: [
                "name": name, "scope": "global", "description": marker, "value": value.text,
            ], pin: pin)
            guard let entry = Self.secretEntries(raw).first else { return .uncertain }
            return .saved(id: entry.id, name: entry.name)
        } catch let error as LiveStructuredRPCError {
            if error.reason == "already_exists" { return .nameTaken }
            return Self.refusedSaveReasons.contains(error.reason) ? .refused : .uncertain
        } catch is SecretRouteMoved {
            return .routeMoved
        } catch {
            return .uncertain
        }
    }

    func findVaultSecret(threadID: String, marker: String, pin: SecretRoutePin?) async throws -> (id: String, name: String)? {
        let raw = try await sendSecretCall("list_secrets", threadID: threadID, fields: [:], pin: pin)
        return Self.secretEntries(raw).first { $0.description == marker }.map { ($0.id, $0.name) }
    }

    @discardableResult
    func sendSecretCall(
        _ method: String, threadID: String, fields: [String: Any], namesThread: Bool = false, pin: SecretRoutePin?
    ) async throws -> String? {
        let target = try resolveReadPageTarget(threadID: threadID, machineID: nil)
        if let pin, target.transportEnvironmentID != pin.environmentID || target.remoteMachineNodeID != pin.nodeID
            || pin.socketID == nil || secretSocketID(pin.environmentID) != pin.socketID { throw SecretRouteMoved() }
        var payload = fields
        if namesThread { payload["threadId"] = target.wireThreadID }
        if let machine = target.remoteMachineWire { payload["machine"] = machine }
        return try await performCanonicalRPCWithStructuredError(
            environmentID: target.transportEnvironmentID, method: method,
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload), clientRequestID: UUID().uuidString, expectedSocketID: pin?.socketID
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

    func openSecretIntake(threadID: String, requestID: String, request: SecretRequestFacts) async throws -> SecretIntakeCheck {
        guard underlying is any SecretVaultActionsClient else { return SecretIntakeCheck(reply: .notReported) }
        return try await vault().openSecretIntake(threadID: threadID, requestID: requestID, request: request)
    }

    func sendSealedAnswer(
        threadID: String, requestID: String, submission: InboxSecretSubmission, expectedKind: InboxSecretRequestKind,
        ticket: SealedAnswerTicket, pin: SecretRoutePin, willSend: @escaping @MainActor @Sendable () -> Void
    ) async throws {
        try await vault().sendSealedAnswer(threadID: threadID, requestID: requestID, submission: submission, expectedKind: expectedKind,
                                           ticket: ticket, pin: pin, willSend: willSend)
    }

    func answerThreadSecretRequest(
        threadID: String, requestID: String, submission: InboxSecretSubmission, expectedKind: InboxSecretRequestKind, pin: SecretRoutePin?
    ) async throws {
        try await vault().answerThreadSecretRequest(
            threadID: threadID, requestID: requestID, submission: submission, expectedKind: expectedKind, pin: pin
        )
    }

    func answerThreadSecretRequest(threadID: String, requestID: String, choice: VaultChoiceItem, pin: SecretRoutePin?) async throws {
        try await vault().answerThreadSecretRequest(threadID: threadID, requestID: requestID, choice: choice, pin: pin)
    }

    func answerThreadSecretRequest(threadID: String, requestID: String, card: VaultChoiceItem, code: String, pin: SecretRoutePin) async throws {
        try await vault().answerThreadSecretRequest(threadID: threadID, requestID: requestID, card: card, code: code, pin: pin)
    }

    func createVaultSecret(threadID: String, name: String, marker: String, value: SecretBytes, pin: SecretRoutePin?) async -> VaultSaveResult {
        guard let vault = try? await vault() else { return .refused }
        return await vault.createVaultSecret(threadID: threadID, name: name, marker: marker, value: value, pin: pin)
    }

    func findVaultSecret(threadID: String, marker: String, pin: SecretRoutePin?) async throws -> (id: String, name: String)? {
        try await vault().findVaultSecret(threadID: threadID, marker: marker, pin: pin)
    }
}

extension DeferredLiveGoatCoreClient: SecretVaultActionsClient {
    private func vault() throws -> any SecretVaultActionsClient {
        guard let vault = resolveForPenPairing() as? any SecretVaultActionsClient else {
            throw GoatCoreError.coreBindingNotAttached(operation: "secret vault")
        }
        return vault
    }

    func openSecretIntake(threadID: String, requestID: String, request: SecretRequestFacts) async throws -> SecretIntakeCheck {
        guard let vault = resolveForPenPairing() as? any SecretVaultActionsClient else { return SecretIntakeCheck(reply: .notReported) }
        return try await vault.openSecretIntake(threadID: threadID, requestID: requestID, request: request)
    }

    func sendSealedAnswer(
        threadID: String, requestID: String, submission: InboxSecretSubmission, expectedKind: InboxSecretRequestKind,
        ticket: SealedAnswerTicket, pin: SecretRoutePin, willSend: @escaping @MainActor @Sendable () -> Void
    ) async throws {
        try await vault().sendSealedAnswer(threadID: threadID, requestID: requestID, submission: submission, expectedKind: expectedKind,
                                           ticket: ticket, pin: pin, willSend: willSend)
    }

    func answerThreadSecretRequest(
        threadID: String, requestID: String, submission: InboxSecretSubmission, expectedKind: InboxSecretRequestKind, pin: SecretRoutePin?
    ) async throws {
        try await vault().answerThreadSecretRequest(
            threadID: threadID, requestID: requestID, submission: submission, expectedKind: expectedKind, pin: pin
        )
    }

    func answerThreadSecretRequest(threadID: String, requestID: String, choice: VaultChoiceItem, pin: SecretRoutePin?) async throws {
        try await vault().answerThreadSecretRequest(threadID: threadID, requestID: requestID, choice: choice, pin: pin)
    }

    func answerThreadSecretRequest(threadID: String, requestID: String, card: VaultChoiceItem, code: String, pin: SecretRoutePin) async throws {
        try await vault().answerThreadSecretRequest(threadID: threadID, requestID: requestID, card: card, code: code, pin: pin)
    }

    func createVaultSecret(threadID: String, name: String, marker: String, value: SecretBytes, pin: SecretRoutePin?) async -> VaultSaveResult {
        guard let vault = try? vault() else { return .refused }
        return await vault.createVaultSecret(threadID: threadID, name: name, marker: marker, value: value, pin: pin)
    }

    func findVaultSecret(threadID: String, marker: String, pin: SecretRoutePin?) async throws -> (id: String, name: String)? {
        try await vault().findVaultSecret(threadID: threadID, marker: marker, pin: pin)
    }
}
