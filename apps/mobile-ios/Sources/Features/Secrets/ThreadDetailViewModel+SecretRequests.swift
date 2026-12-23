import Foundation

extension ThreadSecretRequestCard {
    var fieldKind: SecretFieldKind {
        if let kind = vault?.fieldKind { return kind }
        return switch requestKind {
        case .login: .login
        case .card: .card
        case .value: .value
        }
    }
}

/// Secret requests of this thread. The view model stands for one thread on one machine, so an answer cannot reach another.
@MainActor
extension ThreadDetailViewModel {
    func secretRouteKey(_ requestID: String) -> String { "\(draftKey)|\(requestID)" }

    var openSecretRequestIDs: Set<String> { Set(ThreadPendingRequests.secretRequests(in: messages).map(\.decisionID)) }

    func secretMachineName(_ requestID: String) -> String {
        if let paired = SecretRouteStore.shared.machineName(secretRouteKey(requestID)) { return paired }
        // Until a check succeeds, the only name is the label the host gave itself.
        let isUnchecked = [nil, .checking, .failed].contains(SecretRouteStore.shared.state(secretRouteKey(requestID)))
        if !isUnchecked, case .loaded(let detail) = loadState { return detail.summary.machineName }
        return SecretVaultL10n.pick("이 컴퓨터", "this computer")
    }

    @discardableResult
    func checkSecretRoute(_ card: ThreadSecretRequestCard) async -> SecretRouteCheck {
        let vault = client as? any SecretVaultActionsClient
        let threadID = actionThreadID
        // The request as it is now. An update may have arrived since the sheet opened.
        let details = ThreadPendingRequests.secretRequests(in: messages).first { $0.decisionID == card.decisionID }?.vault ?? card.vault
        var pin: SecretRoutePin?
        let state = await SecretRouteStore.shared.check(secretRouteKey(card.decisionID), details: details) {
            let check = try await vault?.openSecretIntake(threadID: threadID, requestID: card.decisionID)
            pin = check?.pin
            SecretRouteStore.shared.setMachineName(check?.machineName, for: self.secretRouteKey(card.decisionID))
            return check?.reply
        }
        return SecretRouteCheck(state: state, pin: pin)
    }

    func secretActions(for card: ThreadSecretRequestCard) -> SecretRequestActions {
        let requestID = card.decisionID, threadID = actionThreadID

        let vault = client as? any SecretVaultActionsClient
        return SecretRequestActions(
            checkRoute: { await self.checkSecretRoute(card) },
            answer: { submission, pin in
                let isProtected = self.isSecretRouteProtected(requestID)
                try await self.answeringSecret(requestID, label: submission.declined ? "Declined" : "Saved") {
                    if let vault {
                        try await vault.answerThreadSecretRequest(
                            threadID: threadID, requestID: requestID, submission: submission, expectedKind: card.requestKind, pin: pin
                        )
                    } else if let parity = self.client as? any ThreadDetailParityActionsClient {
                        try await parity.answerThreadSecretRequest(
                            threadID: threadID, requestID: requestID, submission: submission, expectedKind: card.requestKind
                        )
                    } else {
                        try await self.client.answerSecretRequest(decisionID: requestID, submission: submission)
                    }
                }
                SecretRouteStore.shared.recordAnswer(requestID, choice: nil, fileTtlSeconds: self.fileTtl(card), isProtected: isProtected,
                                                    machine: self.secretMachineName(requestID))
            },
            answerChoice: { choice, pin in
                try await self.answeringSecret(requestID, label: "Saved") {
                    guard let vault else { throw GoatCoreError.coreBindingNotAttached(operation: "secret vault") }
                    try await vault.answerThreadSecretRequest(threadID: threadID, requestID: requestID, choice: choice, pin: pin)
                }
                SecretRouteStore.shared.recordAnswer(requestID, choice: choice.name, fileTtlSeconds: self.fileTtl(card), machine: self.secretMachineName(requestID))
            },
            create: { name, marker, value, pin in
                await vault?.createVaultSecret(threadID: threadID, name: name, marker: marker, value: value, pin: pin) ?? .refused
            },
            find: { try await vault?.findVaultSecret(threadID: threadID, marker: $0, pin: $1) },
            isStillOpen: { self.openSecretRequestIDs.contains(requestID) }
        )
    }

    /// Marks the card busy, sends, and shows the result at once. An error is passed on without its text, which could quote input.
    private func answeringSecret(_ requestID: String, label: String, _ send: () async throws -> Void) async throws {
        let scope = loadTaskKey
        inFlightDecisionIDs.insert(requestID)
        ThreadDecisionInFlightBridge.shared.begin(requestID, scopeKey: scope)
        defer {
            inFlightDecisionIDs.remove(requestID)
            ThreadDecisionInFlightBridge.shared.end(requestID, scopeKey: scope)
        }
        do {
            try await send()
        } catch {
            await refreshSilently()
            throw error
        }
        // A composer key serves one request.
        if let used = SecretRequestDraftStore.shared.form(scope: draftKey, requestID: requestID).readyID, label == "Saved" {
            secretStore.remove(used, from: draftKey)
        }
        SecretRequestDraftStore.shared.clear(scope: draftKey, requestID: requestID)
        patchSecretRequestResolution(decisionID: requestID, label: label)
        await refreshSilently()
    }

    func secretFlow(for card: ThreadSecretRequestCard) -> SecretRequestFlow {
        SecretRequestFlow(actions: secretActions(for: card), key: secretRouteKey(card.decisionID), ledger: .shared)
    }

    private func isSecretRouteProtected(_ requestID: String) -> Bool {
        SecretRouteStore.shared.state(secretRouteKey(requestID))?.isProtected ?? false
    }

    func fileTtl(_ card: ThreadSecretRequestCard) -> Int? {
        if case .reported(let intake)? = SecretRouteStore.shared.state(secretRouteKey(card.decisionID)), let ttl = intake.fileTtlSeconds { return ttl }
        return card.vault?.fileTtlSeconds
    }
}
