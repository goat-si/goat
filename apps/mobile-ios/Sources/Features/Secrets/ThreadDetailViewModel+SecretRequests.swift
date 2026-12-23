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

    var secretMachineName: String {
        if case .loaded(let detail) = loadState { return detail.summary.machineName }
        return SecretVaultL10n.pick("이 컴퓨터", "this computer")
    }

    @discardableResult
    func checkSecretRoute(_ card: ThreadSecretRequestCard) async -> SecretRouteState {
        let vault = client as? any SecretVaultActionsClient
        let threadID = actionThreadID
        // The request as it is now. An update may have arrived since the sheet opened.
        let details = ThreadPendingRequests.secretRequests(in: messages).first { $0.decisionID == card.decisionID }?.vault ?? card.vault
        return await SecretRouteStore.shared.check(secretRouteKey(card.decisionID), details: details) {
            try await vault?.openSecretIntake(threadID: threadID, requestID: card.decisionID)
        }
    }

    func secretActions(for card: ThreadSecretRequestCard) -> SecretRequestActions {
        let requestID = card.decisionID, threadID = actionThreadID

        let vault = client as? any SecretVaultActionsClient
        return SecretRequestActions(
            checkRoute: { await self.checkSecretRoute(card) },
            answer: { submission in
                try await self.answeringSecret(requestID, label: submission.declined ? "Declined" : "Saved") {
                    if let parity = self.client as? any ThreadDetailParityActionsClient {
                        try await parity.answerThreadSecretRequest(
                            threadID: threadID, requestID: requestID, submission: submission, expectedKind: card.requestKind
                        )
                    } else {
                        try await self.client.answerSecretRequest(decisionID: requestID, submission: submission)
                    }
                }
                SecretRouteStore.shared.recordAnswer(requestID, choice: nil, fileTtlSeconds: self.fileTtl(card))
            },
            answerChoice: { choice in
                try await self.answeringSecret(requestID, label: "Saved") {
                    guard let vault else { throw GoatCoreError.coreBindingNotAttached(operation: "secret vault") }
                    try await vault.answerThreadSecretRequest(threadID: threadID, requestID: requestID, choice: choice)
                }
                SecretRouteStore.shared.recordAnswer(requestID, choice: choice.name, fileTtlSeconds: self.fileTtl(card))
            },
            create: { name, marker, value in
                await vault?.createVaultSecret(threadID: threadID, name: name, marker: marker, value: value) ?? .refused
            },
            find: { try await vault?.findVaultSecret(threadID: threadID, marker: $0) },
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
        SecretRequestDraftStore.shared.clear(scope: draftKey, requestID: requestID)
        patchSecretRequestResolution(decisionID: requestID, label: label)
        await refreshSilently()
    }

    func fileTtl(_ card: ThreadSecretRequestCard) -> Int? {
        if case .reported(let intake)? = SecretRouteStore.shared.state(secretRouteKey(card.decisionID)), let ttl = intake.fileTtlSeconds { return ttl }
        return card.vault?.fileTtlSeconds
    }
}
