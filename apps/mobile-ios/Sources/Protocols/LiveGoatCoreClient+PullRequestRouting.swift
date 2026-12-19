import Foundation

/// Live host identity verification and routed-state reporting for `PullRequestRoutingClient`,
/// matching RN `WS_METHODS.pullRequestsRouting`, `pullRequestsRoutingIdentity`, and `pullRequestsReportState`
/// (`packages/contracts/src/pullRequest.ts:468-484`, `packages/contracts/src/rpc.ts:1294-1305,1445-1449`).
extension LiveGoatCoreClient: PullRequestRoutingVerifying {
    private struct WireRoutingOriginResult: Decodable {
        let accountId: String
        let host: String
        let provider: String
        let projectTitle: String?
        let workspaceRoot: String?
    }

    private struct WireRoutingIdentityResult: Decodable {
        let accountId: String
        let host: String
        let provider: String
    }

    public func loadPullRequestRoutingOrigin(target: GoatPullRequestTarget) async throws -> PullRequestRoutingOriginIdentity? {
        var payload: [String: Any] = [
            "projectId": target.projectId,
            "repository": target.repository,
            "number": target.number,
        ]
        if let host = target.host, !host.isEmpty { payload["host"] = host }
        guard let raw = try await performCanonicalRPC(
            environmentID: target.environmentId,
            method: "pullRequests.routing",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
            timeoutMs: 2_000
        ), let data = raw.data(using: .utf8),
           let decoded = try? JSONDecoder().decode(WireRoutingOriginResult.self, from: data),
           !decoded.accountId.isEmpty, !decoded.host.isEmpty, !decoded.provider.isEmpty else {
            return nil
        }
        return PullRequestRoutingOriginIdentity(
            provider: decoded.provider,
            host: decoded.host,
            accountId: decoded.accountId,
            projectTitle: decoded.projectTitle,
            workspaceRoot: decoded.workspaceRoot
        )
    }

    public func loadPullRequestRoutingIdentity(environmentID: String, host: String) async throws -> PullRequestRoutingAccountIdentity? {
        guard let raw = try await performCanonicalRPC(
            environmentID: environmentID,
            method: "pullRequests.routingIdentity",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(["host": host]),
            timeoutMs: 2_000
        ), let data = raw.data(using: .utf8),
           let decoded = try? JSONDecoder().decode(WireRoutingIdentityResult.self, from: data),
           !decoded.accountId.isEmpty, !decoded.host.isEmpty, !decoded.provider.isEmpty else {
            return nil
        }
        return PullRequestRoutingAccountIdentity(
            provider: decoded.provider,
            host: decoded.host,
            accountId: decoded.accountId
        )
    }

    public func reportPullRequestRoutedState(target: GoatPullRequestTarget, state: PrState, isDraft: Bool) async {
        var reference: [String: Any] = [
            "projectId": target.projectId,
            "repository": target.repository,
            "number": target.number,
        ]
        if let host = target.host, !host.isEmpty { reference["host"] = host }
        let wireState: String = switch state {
        case .merged: "merged"
        case .closed: "closed"
        case .open, .draft: "open"
        }
        let payload: [String: Any] = [
            "reference": reference,
            "state": wireState,
            "isDraft": state == .draft || isDraft,
        ]
        _ = try? await performCanonicalRPC(
            environmentID: target.environmentId,
            method: "pullRequests.reportState",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
            timeoutMs: 5_000
        )
    }
}
