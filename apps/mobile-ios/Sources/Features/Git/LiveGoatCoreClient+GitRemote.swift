import Foundation

/// The GitHub account a computer publishes with. login is nil until somebody signs in there.
public struct GitPublishAccount: Sendable, Equatable {
    public let login: String?
    public let detail: String?

    public init(login: String?, detail: String? = nil) {
        self.login = login
        self.detail = detail
    }
}

public struct GitPublishInput: Sendable, Equatable {
    /// owner/name. The owner can be an organisation, so it says nothing about the account.
    public let repository: String
    public let account: String
    public let isPrivate: Bool

    public init(repository: String, account: String, isPrivate: Bool) {
        self.repository = repository
        self.account = account
        self.isPrivate = isPrivate
    }
}

public struct GitPublishOutcome: Sendable, Equatable {
    public let nameWithOwner: String
    public let url: String?
    /// False when the repository and its remote exist but the branch was not pushed.
    public let isPushed: Bool

    public init(nameWithOwner: String, url: String?, isPushed: Bool) {
        self.nameWithOwner = nameWithOwner
        self.url = url
        self.isPushed = isPushed
    }
}

/// Git work of a thread that involves its remote: finding branches there and publishing a folder that has none.
public protocol GoatGitRemoteClientProtocol: Sendable {
    func searchThreadGitBranches(thread: GoatThreadRef, query: String, cursor: String?) async throws -> ThreadGitBranchPage
    func loadGitPublishAccount(thread: GoatThreadRef) async throws -> GitPublishAccount
    func publishThreadRepository(thread: GoatThreadRef, input: GitPublishInput) async throws -> GitPublishOutcome
}

extension LiveGoatCoreClient: GoatGitRemoteClientProtocol {
    public func searchThreadGitBranches(thread: GoatThreadRef, query: String, cursor: String?) async throws -> ThreadGitBranchPage {
        try await loadThreadGitBranches(thread: thread, query: query, cursor: cursor)
    }

    public func loadGitPublishAccount(thread: GoatThreadRef) async throws -> GitPublishAccount {
        let ctx = try resolveGitThreadContext(thread)
        let raw = try await performGitRPC(
            ctx: ctx, method: "forge_providers", payload: ["cwd": ctx.cwd, "threadId": ctx.rawThreadID]
        )
        return Self.parseGitPublishAccount(LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:])
    }

    static func parseGitPublishAccount(_ root: [String: Any], provider: String = "github") -> GitPublishAccount {
        let providers = (root["forgeProviders"] as? [[String: Any]])
            ?? ((root["forgeProviders"] as? [String: Any])?["providers"] as? [[String: Any]])
            ?? (root["providers"] as? [[String: Any]])
            ?? []
        guard let status = providers.first(where: { $0["kind"] as? String == provider }) else { return GitPublishAccount(login: nil) }
        let auth = status["publishAuth"] as? [String: Any]
        let isReady = status["status"] as? String == "available" && auth?["status"] as? String == "authenticated"
        let login = (auth?["account"] as? String).flatMap { $0.isEmpty ? nil : $0 }
        return GitPublishAccount(login: isReady ? login : nil, detail: (auth?["detail"] as? String) ?? (status["detail"] as? String))
    }

    public func publishThreadRepository(thread: GoatThreadRef, input: GitPublishInput) async throws -> GitPublishOutcome {
        let ctx = try resolveGitThreadContext(thread)
        let raw = try await performGitRPC(
            ctx: ctx,
            method: "publish_repository",
            payload: [
                "cwd": ctx.cwd,
                "threadId": ctx.rawThreadID,
                "provider": "github",
                "repository": input.repository,
                "expectedAccount": input.account,
                "visibility": input.isPrivate ? "private" : "public",
                "remoteName": "origin",
                // SSH first, then HTTPS when the computer has no key for GitHub.
                "protocol": "auto",
            ],
            timeoutMs: Self.slowGitTimeoutMs
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let result = (root["publishRepository"] as? [String: Any]) ?? root
        let repository = result["repository"] as? [String: Any]
        return GitPublishOutcome(
            nameWithOwner: (repository?["nameWithOwner"] as? String) ?? input.repository,
            url: repository?["url"] as? String,
            isPushed: result["status"] as? String != "remote_added"
        )
    }
}

extension GoatCoreClientForwarding {
    private func gitRemoteTarget(_ operation: String) async throws -> any GoatGitRemoteClientProtocol {
        guard let target = try await forwardingTarget(operation: operation) as? any GoatGitRemoteClientProtocol else {
            throw GoatCoreError.coreBindingNotAttached(operation: operation)
        }
        return target
    }

    public func searchThreadGitBranches(thread: GoatThreadRef, query: String, cursor: String?) async throws -> ThreadGitBranchPage {
        try await gitRemoteTarget("searching branches").searchThreadGitBranches(thread: thread, query: query, cursor: cursor)
    }

    public func loadGitPublishAccount(thread: GoatThreadRef) async throws -> GitPublishAccount {
        try await gitRemoteTarget("reading the GitHub account").loadGitPublishAccount(thread: thread)
    }

    public func publishThreadRepository(thread: GoatThreadRef, input: GitPublishInput) async throws -> GitPublishOutcome {
        try await gitRemoteTarget("publishing the repository").publishThreadRepository(thread: thread, input: input)
    }
}

extension CutoverGatedGoatCoreClient: GoatGitRemoteClientProtocol {}
extension DeferredLiveGoatCoreClient: GoatGitRemoteClientProtocol {}
