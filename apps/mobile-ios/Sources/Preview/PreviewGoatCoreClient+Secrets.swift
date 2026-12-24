import Foundation

/// The demo launch adds one open sign-in request and one sent message with a lock chip, so the secret screens can be seen.
extension PreviewGoatCoreClient {
    static let secretDemoThreadID = "thr-pen-route"

    static func addingSecretDemo(
        to messages: [String: [ThreadMessageItem]], arguments: [String] = ProcessInfo.processInfo.arguments
    ) -> [String: [ThreadMessageItem]] {
        #if DEBUG
        guard arguments.contains("-goat-preview-secrets") else { return messages }
        let sent = PreviewGoatCoreFixtures.feedReferenceDate.addingTimeInterval(-3_000)
        var messages = messages
        messages[secretDemoThreadID, default: []] += [
            ThreadMessageItem(
                id: "msg-secret-sent", role: .user, authorLabel: "You", body: "Publish the nightly package.\n\n[secret:NPM_TOKEN]",
                timestampLabel: "", isStreaming: false, createdAt: sent, updatedAt: sent
            ),
            ThreadMessageItem(
                id: "msg-secret-request", role: .assistant, authorLabel: "Agent", body: "The registry asks me to sign in first.",
                timestampLabel: "", isStreaming: false, createdAt: sent.addingTimeInterval(30), updatedAt: sent.addingTimeInterval(30),
                secretRequest: ThreadSecretRequestCard(
                    decisionID: "req-secret-demo", label: "npm sign-in", reason: "Publish the nightly package.",
                    requestKind: .login, delivery: "fill", siteOrigin: "https://www.npmjs.com",
                    vault: SecretVaultDetails(
                        fieldKind: .login,
                        choices: [
                            VaultChoiceItem(id: "sec_demo_1", name: "npm team", origin: "https://www.npmjs.com", username: "release-bot"),
                            VaultChoiceItem(id: "sec_demo_2", name: "npm personal", origin: "https://www.npmjs.com", username: "jun"),
                        ],
                        skip: .accountChoice
                    )
                )
            ),
        ]
        #endif
        return messages
    }
}

extension PreviewGoatCoreClient: SecretVaultActionsClient {
    private static let intake = SecretIntakeReply.intake(SecretIntake(
        route: SecretRouteTrust(tier: .penRelaySealed), allowsPhoneVaultSave: false, fileTtlSeconds: 3_600
    ))

    func openSecretIntake(threadID: String, requestID: String, request: SecretRequestFacts) async throws -> SecretIntakeCheck { SecretIntakeCheck(reply: Self.intake) }
    func answerThreadSecretRequest(
        threadID: String, requestID: String, submission: InboxSecretSubmission, expectedKind: InboxSecretRequestKind, pin: SecretRoutePin?
    ) async throws {}
    func answerThreadSecretRequest(threadID: String, requestID: String, choice: VaultChoiceItem, pin: SecretRoutePin?) async throws {}
    func createVaultSecret(threadID: String, name: String, marker: String, value: SecretBytes, pin: SecretRoutePin?) async -> VaultSaveResult { .refused }
    func findVaultSecret(threadID: String, marker: String, pin: SecretRoutePin?) async throws -> (id: String, name: String)? { nil }
}

/// The demo request has its item on another machine too.
extension PreviewGoatCoreClient: RemoteVaultClient {
    func locateRemoteVaultItems(threadID: String, requestID: String, origin: String) async throws -> [RemoteVaultItem] {
        guard requestID == "req-secret-demo" else { return [] }
        return [RemoteVaultItem(id: "sec_demo_remote", label: "npm release", origin: origin, hostID: "demo-mac-studio", hostName: "Mac Studio")]
    }

    func useRemoteVault(threadID: String, requestID: String, action: RemoteVaultAction) async throws {}
}
