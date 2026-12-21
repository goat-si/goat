import Foundation

/// Canonical Priority Inbox RPC helpers for remote `machine` forwarding, secret-request answers
/// (`answer_secret_request`), and human handoff takeover/resolution (`handoff_take_over` / `resolve_request`).
extension LiveGoatCoreClient {
    struct InboxRPCTarget {
        let environmentID: String
        let rawThreadID: String
        let requestID: String
        let meta: InboxResolutionMeta?
        let remoteMachineWire: [String: Any]?
    }

    func resolveInboxRPCTarget(decisionID: String) throws -> InboxRPCTarget {
        let meta = frames.inboxResolutionMeta(for: decisionID)
        let connectedEnvs = Set(connectedEnvironmentIDs())
        let origin = InboxRelayOriginRegistry.preferredLiveOrigin(
            for: decisionID,
            on: frames,
            connectedTransports: connectedEnvs.isEmpty ? nil : connectedEnvs
        )
        let liveItem = frames.liveInboxItems().first(where: { $0.id == decisionID })

        let effectiveRequestID = (meta?.requestID.trimmingCharacters(in: .whitespacesAndNewlines)).flatMap { $0.isEmpty ? nil : $0 }
            ?? (origin?.requestID.trimmingCharacters(in: .whitespacesAndNewlines)).flatMap { $0.isEmpty ? nil : $0 }

        // P0-4 / RN `decisionMethod.ts:563-569`: refuse ALL non-operable items (synthesized `:remote-`,
        // `truncated`, `clamped`, `codex-hooks`, or missing authoritative `requestId` on remote items).
        let isNonOperable = (liveItem?.canOperate == false)
            || (origin?.canOperate == false)
            || (origin?.isSynthesizedRemote == true)
            || (decisionID.contains(":remote-") && effectiveRequestID == nil)
        if isNonOperable {
            throw GoatCoreError.rpcFailure(
                message: "Open this thread on its host to respond to this request."
            )
        }

        // P0-4: If `inboxMetaByID` was wiped by a colliding hub refresh/disconnect, fall back cleanly
        // to the surviving live `origin` instead of failing unconditionally.
        let resolvedPair: (environmentID: String, threadID: String)
        if let pair = try? resolveDecisionTarget(decisionID: decisionID) {
            resolvedPair = pair
        } else if let origin, !origin.rawThreadID.isEmpty {
            resolvedPair = (origin.transportEnvironmentID, origin.rawThreadID)
        } else {
            resolvedPair = try resolveDecisionTarget(decisionID: decisionID)
        }
        var envID = resolvedPair.environmentID
        let rawThreadID: String = {
            if let originThread = origin?.rawThreadID.trimmingCharacters(in: .whitespacesAndNewlines),
               !originThread.isEmpty {
                return originThread
            }
            return resolvedPair.threadID
        }()
        let requestID = effectiveRequestID ?? decisionID

        // `#6417` owning-host routing: when the canonical owning host is directly connected,
        // dispatch directly to the owning host without a Hub relay `machine` wrapper.
        let canonicalOwnerID: String? = {
            if let owner = origin?.canonicalOwnerID.trimmingCharacters(in: .whitespacesAndNewlines), !owner.isEmpty {
                if let mapped = lock.withLock({ pairedMachines.values.first(where: { $0.nodeID == owner })?.environmentID }) {
                    return mapped
                }
                return owner
            }
            if let remoteNode = meta?.remoteMachineNodeID?.trimmingCharacters(in: .whitespacesAndNewlines),
               !remoteNode.isEmpty {
                return frames.catalog.transportEnvironmentID(forLocalNodeID: remoteNode)
                    ?? lock.withLock({ pairedMachines.values.first(where: { $0.nodeID == remoteNode })?.environmentID })
            }
            return nil
        }()
        if let ownerEnv = canonicalOwnerID,
           lock.withLock({ socketIDByEnv[ownerEnv] != nil }) {
            return InboxRPCTarget(
                environmentID: ownerEnv,
                rawThreadID: rawThreadID,
                requestID: requestID,
                meta: meta,
                remoteMachineWire: nil
            )
        }

        if let originTransport = origin?.transportEnvironmentID.trimmingCharacters(in: .whitespacesAndNewlines),
           !originTransport.isEmpty,
           lock.withLock({ socketIDByEnv[originTransport] != nil }) {
            envID = originTransport
        }

        var remoteMachineWire = meta?.remoteMachineWire
        if remoteMachineWire == nil,
           let fromHost = origin?.fromHost?.trimmingCharacters(in: .whitespacesAndNewlines),
           !fromHost.isEmpty,
           fromHost != envID {
            let remoteName = origin?.remoteMachineName?.trimmingCharacters(in: .whitespacesAndNewlines)
            remoteMachineWire = [
                "nodeId": fromHost,
                "name": (remoteName?.isEmpty == false ? remoteName! : fromHost),
            ]
        }
        if remoteMachineWire == nil {
            let scoped = HostScopedThreadID.format(environmentID: envID, threadID: rawThreadID)
            if let rec = frames.threadList.lifecycleRecord(forScopedID: scoped),
               let remoteNode = rec.remoteMachineNodeID,
               !remoteNode.isEmpty {
                let remoteName = (rec.remoteMachineName?.trimmingCharacters(in: .whitespacesAndNewlines))
                    .flatMap { $0.isEmpty ? nil : $0 } ?? remoteNode
                remoteMachineWire = ["nodeId": remoteNode, "name": remoteName]
            }
        }
        return InboxRPCTarget(
            environmentID: envID,
            rawThreadID: rawThreadID,
            requestID: requestID,
            meta: meta,
            remoteMachineWire: remoteMachineWire
        )
    }

    public func answerSecretRequest(decisionID: String, submission: InboxSecretSubmission) async throws {
        let target = try resolveInboxRPCTarget(decisionID: decisionID)
        let answerWire = try Self.encodeSecretRequestAnswer(
            submission: submission,
            expectedKind: target.meta?.secretRequestKind
        )
        var payload: [String: Any] = [
            "threadId": target.rawThreadID,
            "requestId": target.requestID,
            "answer": answerWire,
        ]
        if let machine = target.remoteMachineWire {
            payload["machine"] = machine
        }
        _ = try await performCanonicalRPC(
            environmentID: target.environmentID,
            method: "answer_secret_request",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
            clientRequestID: UUID().uuidString
        )
    }

    public func openHandoff(decisionID: String) async throws -> InboxHandoffHuman {
        let target = try resolveInboxRPCTarget(decisionID: decisionID)
        var payload: [String: Any] = [
            "threadId": target.rawThreadID,
            "requestId": target.requestID,
        ]
        if let machine = target.remoteMachineWire {
            payload["machine"] = machine
        }
        let rawJSON = try await performCanonicalRPC(
            environmentID: target.environmentID,
            method: "handoff_take_over",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
            clientRequestID: UUID().uuidString
        )
        let fallbackLocation = frames
            .liveInboxItems(environmentID: target.environmentID)
            .first(where: { $0.id == decisionID || $0.id == target.meta?.itemID })?
            .handoff?.location
            ?? InboxHandoffHuman.defaultLocation
        return Self.parseHandoffHuman(rawJSON: rawJSON, fallbackLocation: fallbackLocation)
    }

    public func respondHandoff(decisionID: String, response: InboxHandoffResponse) async throws {
        let target = try resolveInboxRPCTarget(decisionID: decisionID)
        var payload: [String: Any] = [
            "threadId": target.rawThreadID,
            "requestId": target.requestID,
        ]
        if let machine = target.remoteMachineWire {
            payload["machine"] = machine
        }
        switch response {
        case .review:
            _ = try await performCanonicalRPC(
                environmentID: target.environmentID,
                method: "handoff_take_over",
                paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
                clientRequestID: UUID().uuidString
            )
        case .complete:
            // Canonical host (`crates/goat2-host-core/src/core/actor/resolve.rs:227-229`) and RN
            // (`packages/client-runtime/src/goat2/handoffMethods.ts:255-261`): completing a handoff
            // resolves the open request with `outcome: "accept"`.
            payload["outcome"] = ThreadApprovalDecision.accept.rawValue
            _ = try await performCanonicalRPC(
                environmentID: target.environmentID,
                method: "resolve_request",
                paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
                clientRequestID: UUID().uuidString
            )
        case .decline, .cancel:
            // Canonical host (`crates/goat2-host-core/src/core/actor/resolve.rs:227-229`) accepts only
            // `accept` or `cancel` for `RequestKind::Handoff` (never `decline`).
            payload["outcome"] = ThreadApprovalDecision.cancel.rawValue
            _ = try await performCanonicalRPC(
                environmentID: target.environmentID,
                method: "resolve_request",
                paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
                clientRequestID: UUID().uuidString
            )
        }
    }

    static func parseHandoffHuman(rawJSON: String?, fallbackLocation: String) -> InboxHandoffHuman {
        let root = LiveGoatCoreClientProjections.parseJSONObject(rawJSON) ?? [:]
        let takeOver = (root["handoffTakeOver"] as? [String: Any])
            ?? (root["handoff_take_over"] as? [String: Any])
            ?? (root["result"] as? [String: Any])
            ?? root
        let human = (takeOver["human"] as? [String: Any])
            ?? (root["human"] as? [String: Any])
            ?? takeOver
        let location = (human["location"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
        let resolvedLocation = (location?.isEmpty == false) ? location! : fallbackLocation
        return InboxHandoffHuman(
            location: resolvedLocation,
            fingerprint: human["fingerprint"] as? String,
            url: human["url"] as? String,
            userCode: (human["userCode"] as? String) ?? (human["user_code"] as? String),
            command: human["command"] as? String
        )
    }

    private static func encodeSecretRequestAnswer(
        submission: InboxSecretSubmission,
        expectedKind: InboxSecretRequestKind?
    ) throws -> [String: Any] {
        if submission.declined {
            return ["type": "decline"]
        }
        let kind: InboxSecretRequestKind
        if let expectedKind {
            kind = expectedKind
        } else if !submission.card.isEmpty {
            kind = .card
        } else if (submission.username?.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty == false)
            || (submission.password?.isEmpty == false) {
            kind = .login
        } else {
            kind = .value
        }

        switch kind {
        case .login:
            let username = (submission.username ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
            let password = submission.password ?? ""
            guard !username.isEmpty, !password.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
                throw GoatCoreError.rpcFailure(message: "Enter both username and password before saving.")
            }
            var out: [String: Any] = [
                "type": "save_login",
                "username": username,
                "password": password,
            ]
            if let key = submission.authenticatorKey?.trimmingCharacters(in: .whitespacesAndNewlines), !key.isEmpty {
                out["authenticatorSetupKey"] = key
            }
            return out

        case .card:
            let card = submission.card
            guard InboxViewModel.cardIsValid(card) else {
                throw GoatCoreError.rpcFailure(message: "Enter valid card details before saving.")
            }
            let normalizedNumber = (card["number"] ?? "")
                .replacingOccurrences(of: " ", with: "")
                .replacingOccurrences(of: "-", with: "")
                .trimmingCharacters(in: .whitespacesAndNewlines)
            return [
                "type": "save_card",
                "number": normalizedNumber,
                "expiryMonth": (card["expiryMonth"] ?? "").trimmingCharacters(in: .whitespacesAndNewlines),
                "expiryYear": (card["expiryYear"] ?? "").trimmingCharacters(in: .whitespacesAndNewlines),
                "cvc": (card["cvc"] ?? "").trimmingCharacters(in: .whitespacesAndNewlines),
                "name": (card["name"] ?? "").trimmingCharacters(in: .whitespacesAndNewlines),
            ]

        case .value:
            let secret = (submission.value ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
            guard !secret.isEmpty else {
                throw GoatCoreError.rpcFailure(message: "Enter a secret value before saving.")
            }
            return [
                "type": "save",
                "secret": secret,
            ]
        }
    }
}
