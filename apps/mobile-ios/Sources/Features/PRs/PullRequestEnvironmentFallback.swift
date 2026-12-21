import Foundation

/// Pure Swift port of RN `pullRequestEnvironmentFallback.ts` + list-level online-machine fallback.
/// Never defaults a PR list or detail view to an offline host when an online host can serve it.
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
    /// is offline and another connected environment has a matching repository or project checkout
    /// (RN `pullRequestEnvironmentFallback.ts:11-48`).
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

        let rawRepo = target.repository.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let repoFull = rawRepo.hasSuffix(".git") ? String(rawRepo.dropLast(4)) : rawRepo
        let repoBase = repoFull.split(separator: "/").last.map(String.init) ?? repoFull
        let ownProjectName = projects
            .first(where: { $0.environmentId == target.environmentId && $0.projectId == target.projectId })?
            .name.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()

        let matchingCopy = projects.first { project in
            guard project.environmentId != target.environmentId,
                  connectedIDs.contains(project.environmentId) else { return false }
            let rawName = project.name.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
            let name = rawName.hasSuffix(".git") ? String(rawName.dropLast(4)) : rawName
            if !repoFull.isEmpty && (name == repoFull || name == repoBase) {
                return true
            }
            if let ownProjectName, !ownProjectName.isEmpty, name == ownProjectName {
                return true
            }
            return false
        }

        guard let copy = matchingCopy else { return nil }
        return GoatPullRequestTarget(
            environmentId: copy.environmentId,
            projectId: copy.projectId,
            repository: target.repository,
            number: target.number,
            host: target.host,
            threadId: target.threadId,
            navigationUrl: target.navigationUrl,
            navigationId: target.navigationId,
            expectedAccountId: target.expectedAccountId
        )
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
}
