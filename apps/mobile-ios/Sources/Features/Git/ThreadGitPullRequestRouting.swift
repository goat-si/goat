import Foundation

/// Parses repository change-request URLs into in-app `GoatRoute.pullRequest` destinations
/// matching RN `useOpenPullRequest.ts:26-42` / `pullRequestNavigation.ts`. Never falls back to Safari.
public enum ThreadGitPullRequestRouting {
    public struct ParsedChangeRequest: Sendable, Equatable, Hashable {
        public let repository: String
        public let number: Int

        public init(repository: String, number: Int) {
            self.repository = repository
            self.number = number
        }
    }

    /// Parses a GitHub, GitLab, or Forgejo/Gitea pull/merge request URL through S12's canonical
    /// `PullRequestLinkParser.route(fromURL:environmentId:projectId:threadId:)`.
    public static func parseChangeRequestURL(_ rawURL: String) -> ParsedChangeRequest? {
        guard let route = PullRequestLinkParser.route(
            fromURL: rawURL,
            environmentId: "_",
            projectId: "_"
        ),
        case .pullRequest(_, _, let repository, let number, _, _, _) = route else {
            return nil
        }
        return ParsedChangeRequest(repository: repository, number: number)
    }

    /// Resolves the in-app `.pullRequest` route through `PullRequestLinkParser.route(fromURL:)`
    /// for the current branch's open PR or a linked PR URL. Returns `nil` when the URL does not parse.
    public static func route(
        thread: GoatThreadRef,
        status: ThreadGitStatusSnapshot?,
        urlOverride: String? = nil,
        projectIdOverride: String? = nil
    ) -> GoatRoute? {
        let projectId = (projectIdOverride ?? status?.pr?.projectId ?? status?.projectId)?
            .trimmingCharacters(in: .whitespacesAndNewlines)
        guard let projectId, !projectId.isEmpty else { return nil }

        let candidateURL: String?
        if let urlOverride {
            candidateURL = urlOverride
        } else {
            guard status?.pr?.state == "open" else { return nil }
            candidateURL = status?.pr?.url
        }

        guard let candidateURL else { return nil }
        return PullRequestLinkParser.route(
            fromURL: candidateURL,
            environmentId: thread.environmentId,
            projectId: projectId,
            threadId: thread.threadId
        )
    }

    /// Returns `true` only when `navigator.canOpen(route.name)` is `true` and the registry can draw `route`.
    @MainActor
    public static func canOpen(route: GoatRoute?, navigator: GoatNavigator?) -> Bool {
        guard let route, let navigator else { return false }
        return navigator.canOpen(route.name) && navigator.registry.canDraw(route)
    }

    /// Returns `true` when `error` is `GoatCoreError.coreBindingNotAttached` (P7T2a-08).
    public static func isUnattachedClientError(_ error: any Error) -> Bool {
        if case .coreBindingNotAttached = error as? GoatCoreError {
            return true
        }
        return false
    }
}
