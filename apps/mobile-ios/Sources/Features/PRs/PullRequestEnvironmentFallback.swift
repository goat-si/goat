import Foundation

/// Zero-RPC in-memory catalog provider for Pull Requests environment/project fallback (`P1-7`),
/// avoiding any network fan-out across paired hosts when evaluating offline PR detail fallback.
public protocol PullRequestEnvironmentCatalogProviding: Sendable {
    func cachedPullRequestEnvironmentsAndProjects() -> (
        environments: [PullRequestEnvironmentOption],
        projects: [PullRequestProjectOption]
    )?
}

/// Pure Swift port of RN `pullRequestEnvironmentFallback.ts` + list-level online-machine fallback.
/// Never defaults a PR list or detail view to an offline host when an online host can serve it,
/// and enforces strict canonical `host/owner/repo` matching so PRs never leak across forges or owners.
public enum PullRequestEnvironmentFallback {
    /// Resolves the best environment ID for the PR list:
    /// - If `selectedEnvironmentId` is nil, returns nil ("All online environments").
    /// - If `selectedEnvironmentId` is connected (or not yet known because `environments` is empty), keeps it.
    /// - If `selectedEnvironmentId` is offline (or missing) AND at least one connected online environment exists,
    ///   falls back to the first connected online environment so the user never lands on an offline dead end.
    /// - If ALL environments are offline, preserves `selectedEnvironmentId` so `.environmentOffline` displays honestly.
    public static func resolveListEnvironment(
        selectedEnvironmentId: String?,
        environments: [PullRequestEnvironmentOption]
    ) -> String? {
        guard let selected = selectedEnvironmentId?.trimmingCharacters(in: .whitespacesAndNewlines),
              !selected.isEmpty else {
            return nil
        }
        guard !environments.isEmpty else {
            return selected
        }
        if let match = environments.first(where: { $0.id == selected }), match.isConnected {
            return selected
        }
        if let online = environments.first(where: \.isConnected) {
            return online.id
        }
        return selected
    }

    /// Resolves a fallback online target for a single PR detail screen when `target.environmentId`
    /// is offline and another connected environment has an exact canonical `host/owner/repo` checkout
    /// (RN `pullRequestEnvironmentFallback.ts:11-48`). Fails closed (`nil`) when host or canonical
    /// repository identity is missing or differs across forge/owner.
    public static func resolveDetailFallback(
        target: GoatPullRequestTarget,
        environments: [PullRequestEnvironmentOption],
        projects: [PullRequestProjectOption]
    ) -> GoatPullRequestTarget? {
        if let requested = environments.first(where: { $0.id == target.environmentId }),
           requested.isConnected {
            return nil
        }
        let connectedIDs = Set(environments.filter(\.isConnected).map(\.id))
        guard !connectedIDs.isEmpty else { return nil }

        let own = projects.first(where: {
            $0.environmentId == target.environmentId && $0.projectId == target.projectId
        })
        let resolvedHost: String? = {
            if let explicit = target.host?.trimmingCharacters(in: .whitespacesAndNewlines), !explicit.isEmpty {
                return explicit.lowercased()
            }
            if let ownKey = own?.repositoryCanonicalKey?.trimmingCharacters(in: .whitespacesAndNewlines),
               let first = ownKey.split(separator: "/").first, !first.isEmpty {
                return String(first).lowercased()
            }
            return nil
        }()
        guard let host = resolvedHost, !host.isEmpty else { return nil }

        let normalizedRepo = normalizeRepoPath(target.repository)
        guard !normalizedRepo.isEmpty, normalizedRepo.contains("/") else { return nil }
        let expectedKey = "\(host)/\(normalizedRepo)"

        let matchingCopy = projects.first { project in
            guard project.environmentId != target.environmentId,
                  connectedIDs.contains(project.environmentId),
                  let rawCanonical = project.repositoryCanonicalKey?.trimmingCharacters(in: .whitespacesAndNewlines),
                  !rawCanonical.isEmpty else {
                return false
            }
            return normalizeCanonicalKey(rawCanonical) == expectedKey
        }

        guard let copy = matchingCopy else { return nil }
        return GoatPullRequestTarget(
            environmentId: copy.environmentId,
            projectId: copy.projectId,
            repository: target.repository,
            number: target.number,
            host: target.host ?? host,
            threadId: target.threadId,
            navigationUrl: target.navigationUrl,
            navigationId: target.navigationId,
            expectedAccountId: target.expectedAccountId
        )
    }

    /// True ONLY when an error indicates the target host is offline or unreachable (not 404/auth/permission errors).
    public static func isOfflineError(_ error: any Error) -> Bool {
        if let coreError = error as? GoatCoreError {
            switch coreError {
            case .environmentOffline:
                return true
            case .authExpired, .invalidPairingInput, .remoteOutdated, .mcpAppRefused, .coreBindingNotAttached, .transportBackpressure:
                return false
            case .rpcFailure(let message):
                let lower = message.lowercased()
                return lower.contains("offline") || lower.contains("not connected") || lower.contains("socket closed")
            }
        }
        let lower = error.localizedDescription.lowercased()
        return lower.contains("offline") || lower.contains("not connected") || lower.contains("socket closed")
    }

    /// Picks the best connected environment ID from an ordered candidate list (never defaulting
    /// to an offline machine when an online candidate exists).
    public static func firstOnlineEnvironmentID(
        candidates: [String],
        statuses: [String: MachineConnectionStatus],
        fallbackOrder: [String]
    ) -> String? {
        func isOnline(_ id: String) -> Bool {
            let status = statuses[id] ?? .offline
            return status == .online || status == .degraded
        }
        if let onlineCandidate = candidates.first(where: isOnline) {
            return onlineCandidate
        }
        if let anyOnline = fallbackOrder.first(where: isOnline) {
            return anyOnline
        }
        return candidates.first ?? fallbackOrder.first
    }

    private static func normalizeRepoPath(_ raw: String) -> String {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let stripped = trimmed.trimmingCharacters(in: CharacterSet(charactersIn: "/"))
        return stripped.hasSuffix(".git") ? String(stripped.dropLast(4)) : stripped
    }

    private static func normalizeCanonicalKey(_ raw: String) -> String {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        return trimmed.hasSuffix(".git") ? String(trimmed.dropLast(4)) : trimmed
    }
}
