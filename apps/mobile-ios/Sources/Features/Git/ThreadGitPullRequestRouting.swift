import Foundation

/// Destination resolved for opening a pull/merge request URL (RN `useOpenPullRequest.ts:26-42`,
/// `GitOverviewSheet.tsx:173-182`, `P15C-03`, `P10T1-04`).
/// Prefers the in-app `.pullRequest` route when available and parseable; falls back to an external
/// browser URL validated by the fail-closed `http:`/`https:` allowlist otherwise.
public enum ThreadGitPullRequestDestination: Equatable, Sendable {
    case inApp(GoatRoute)
    case externalBrowser(URL)
}

/// Parses repository change-request URLs into in-app `GoatRoute.pullRequest` destinations
/// matching RN `useOpenPullRequest.ts:26-42` / `pullRequestNavigation.ts`, with fail-closed
/// `http:`/`https:` external browser fallback (`openExternalUrl.ts:66-114`, `P15C-03`, `P10T1-04`).
public enum ThreadGitPullRequestRouting {
    public struct ParsedChangeRequest: Sendable, Equatable, Hashable {
        public let repository: String
        public let number: Int

        public init(repository: String, number: Int) {
            self.repository = repository
            self.number = number
        }
    }

    /// Fail-closed external web URL allowlist matching RN `isAllowedExternalUrl`
    /// (`apps/mobile/src/lib/openExternalUrl.ts:66-90`). Allows only `http://` and `https://` URLs
    /// with a non-empty host, no leading/trailing whitespace, no ASCII control characters, and no
    /// embedded user/password credentials.
    public static func allowedExternalWebURL(_ rawURL: String?) -> URL? {
        guard let rawURL, !rawURL.isEmpty else { return nil }
        guard rawURL.trimmingCharacters(in: .whitespacesAndNewlines) == rawURL else { return nil }
        for scalar in rawURL.unicodeScalars {
            if scalar.value <= 0x1F || scalar.value == 0x7F {
                return nil
            }
        }
        let lower = rawURL.lowercased()
        guard lower.hasPrefix("https://") || lower.hasPrefix("http://") else { return nil }
        guard let components = URLComponents(string: rawURL),
              let scheme = components.scheme?.lowercased(),
              scheme == "https" || scheme == "http",
              let host = components.host, !host.isEmpty,
              components.user == nil,
              components.password == nil,
              let url = components.url else {
            return nil
        }
        return url
    }

    /// Parses a GitHub, GitLab, or Forgejo/Gitea pull/merge request URL through S12's canonical
    /// `PullRequestLinkParser.route(fromURL:environmentId:projectId:threadId:)`, gated on the
    /// fail-closed `http:`/`https:` allowlist (`allowedExternalWebURL`).
    public static func parseChangeRequestURL(_ rawURL: String) -> ParsedChangeRequest? {
        guard allowedExternalWebURL(rawURL) != nil else { return nil }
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
    /// for the current branch's open PR or a linked PR URL. Returns `nil` when the URL fails the
    /// `http:`/`https:` allowlist, does not parse, or `projectId` is missing.
    public static func route(
        thread: GoatThreadRef,
        status: ThreadGitStatusSnapshot?,
        urlOverride: String? = nil,
        projectIdOverride: String? = nil
    ) -> GoatRoute? {
        let projectId = (projectIdOverride ?? status?.pr?.projectId ?? status?.projectId)?
            .trimmingCharacters(in: .whitespacesAndNewlines)
        guard let projectId, !projectId.isEmpty else { return nil }

        guard let candidateURL = candidatePullRequestURL(status: status, urlOverride: urlOverride),
              allowedExternalWebURL(candidateURL) != nil else {
            return nil
        }
        return PullRequestLinkParser.route(
            fromURL: candidateURL,
            environmentId: thread.environmentId,
            projectId: projectId,
            threadId: thread.threadId
        )
    }

    /// Resolves the RN-aligned destination for opening a PR (`useOpenPullRequest.ts:26-42`, `P15C-03`,
    /// `P10T1-04`): in-app `.pullRequest` first when parseable and openable, otherwise fail-closed
    /// external `http:`/`https:` browser URL.
    public static func destination(
        thread: GoatThreadRef,
        status: ThreadGitStatusSnapshot?,
        urlOverride: String? = nil,
        projectIdOverride: String? = nil,
        canOpenInApp: Bool
    ) -> ThreadGitPullRequestDestination? {
        if canOpenInApp,
           let inAppRoute = route(
               thread: thread,
               status: status,
               urlOverride: urlOverride,
               projectIdOverride: projectIdOverride
           ) {
            return .inApp(inAppRoute)
        }
        let candidateURL = candidatePullRequestURL(status: status, urlOverride: urlOverride)
        if let externalURL = allowedExternalWebURL(candidateURL) {
            return .externalBrowser(externalURL)
        }
        return nil
    }

    /// Navigator-backed overload of `destination(...)` checking `canOpen(route:navigator:)` before
    /// preferring the in-app `.pullRequest` route.
    @MainActor
    public static func destination(
        thread: GoatThreadRef,
        status: ThreadGitStatusSnapshot?,
        urlOverride: String? = nil,
        projectIdOverride: String? = nil,
        navigator: GoatNavigator?
    ) -> ThreadGitPullRequestDestination? {
        let inAppRoute = route(
            thread: thread,
            status: status,
            urlOverride: urlOverride,
            projectIdOverride: projectIdOverride
        )
        if let inAppRoute, canOpen(route: inAppRoute, navigator: navigator) {
            return .inApp(inAppRoute)
        }
        let candidateURL = candidatePullRequestURL(status: status, urlOverride: urlOverride)
        if let externalURL = allowedExternalWebURL(candidateURL) {
            return .externalBrowser(externalURL)
        }
        return nil
    }

    private static func candidatePullRequestURL(
        status: ThreadGitStatusSnapshot?,
        urlOverride: String?
    ) -> String? {
        if let urlOverride {
            return urlOverride
        }
        guard status?.pr?.state == "open" else { return nil }
        return status?.pr?.url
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
