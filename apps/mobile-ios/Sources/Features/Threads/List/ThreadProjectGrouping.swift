import Foundation

/// Cross-machine canonical `repositoryIdentity` project grouping for the Threads List
/// (PR #6936 `30d374a1feb`: `remoteProject.ts`, `sidebarProjects.ts`, `folderPlacement.ts`).
///
/// Maps per-machine project keys (`"<envID>:<projectID>"`) and workspace roots onto a unified
/// canonical repository identity (`"repo:<canonicalKey>"`), strips managed bare-repo suffixes
/// (`--<sha12>.git`), and picks canonical non-auxiliary checkout labels cleanly across machines.
public struct ThreadProjectRepositoryCatalog: Sendable, Equatable {
    public static let repoKeyPrefix = "repo:"
    public static let empty = ThreadProjectRepositoryCatalog()

    private let identityByProjectKey: [String: String]
    private let identityByWorkspaceRoot: [String: String]
    private let canonicalLabelByIdentity: [String: String]
    /// Settings > Project grouping. It decides what `repositoryIdentity` returns: the repository, the repository and
    /// the project's folder in it, or nothing.
    public let groupingMode: ProjectGroupingMode
    private let projects: [NewTaskProjectOption]
    private let repositoryRoots: [String: String]

    private static let auxiliaryCheckoutRegex = try! NSRegularExpression(
        pattern: "(?:^|[_-])(review|shard|devbuild|bare)$|--[0-9a-f]{12}(?:\\.git)?$",
        options: [.caseInsensitive]
    )

    public init() {
        self.init(projects: [])
    }

    /// The same projects under another grouping setting.
    public func grouped(by mode: ProjectGroupingMode) -> ThreadProjectRepositoryCatalog {
        mode == groupingMode ? self : ThreadProjectRepositoryCatalog(
            projects: projects, repositoryRoots: repositoryRoots, groupingMode: mode
        )
    }

    /// `repositoryRoots` holds each project's repository root on its machine, by `"<envID>:<projectID>"`. A project
    /// without one is grouped by its repository (RN `deriveRepositoryScopedKey`).
    public init(projects: [NewTaskProjectOption], repositoryRoots: [String: String] = [:],
                groupingMode: ProjectGroupingMode = .repository) {
        self.projects = projects
        self.repositoryRoots = repositoryRoots
        self.groupingMode = groupingMode
        var byProjectKey: [String: String] = [:]
        var byRoot: [String: String] = [:]
        var bestCandidateByIdentity: [String: (rank: Int, rootLen: Int, label: String)] = [:]

        for project in projects where groupingMode != .separate && !project.isArchived && !project.isScratch {
            let normalizedRoot = Self.normalizePath(project.workspaceRoot)
            let repository = Self.normalizeRepositoryIdentity(project.repositoryIdentity)
                ?? Self.inferredBareRepoIdentity(fromWorkspaceRoot: project.workspaceRoot)
            guard let repository else { continue }

            let scopedKey = "\(project.environmentId):\(project.id)"
            var identity = repository
            if groupingMode == .repositoryPath,
               let path = Self.relativePath(of: project.workspaceRoot, under: repositoryRoots[scopedKey]), !path.isEmpty {
                identity = Self.normalizeRepositoryIdentity("\(repository)::\(path)") ?? repository
            }
            byProjectKey[scopedKey] = identity
            if !normalizedRoot.isEmpty {
                byRoot[Self.scopedRootKey(environmentId: project.environmentId, normalizedRoot: normalizedRoot)] = identity
            }

            let label = ThreadProjectLabel.folderLabel(project.workspaceRoot, project.title)
                ?? Self.repoSlug(of: identity)
            if let label, !label.isEmpty {
                let rank = Self.candidateRank(
                    workspaceRoot: project.workspaceRoot,
                    label: label,
                    repositoryIdentity: identity
                )
                let rootLen = normalizedRoot.isEmpty ? Int.max : normalizedRoot.count
                if let existing = bestCandidateByIdentity[identity] {
                    if rank < existing.rank || (rank == existing.rank && rootLen < existing.rootLen) {
                        bestCandidateByIdentity[identity] = (rank, rootLen, label)
                    }
                } else {
                    bestCandidateByIdentity[identity] = (rank, rootLen, label)
                }
            }
        }

        self.identityByProjectKey = byProjectKey
        self.identityByWorkspaceRoot = byRoot
        self.canonicalLabelByIdentity = bestCandidateByIdentity.mapValues(\.label)
    }

    public var isEmpty: Bool {
        identityByProjectKey.isEmpty && identityByWorkspaceRoot.isEmpty
    }

    /// Normalizes a raw `repositoryIdentity` string into a canonical lowercase key (no trailing `.git`).
    public static func normalizeRepositoryIdentity(_ raw: String?) -> String? {
        guard var trimmed = raw?.trimmingCharacters(in: .whitespacesAndNewlines), !trimmed.isEmpty else {
            return nil
        }
        trimmed = trimmed.lowercased()
        while trimmed.hasSuffix("/") {
            trimmed.removeLast()
        }
        if trimmed.hasSuffix(".git"), trimmed.count > 4 {
            trimmed.removeLast(4)
        }
        return trimmed.isEmpty ? nil : trimmed
    }

    /// Infers canonical `<host>/<owner>/<repo>` from GOAT's managed bare-repo cache paths
    /// (`.../.goat2/repos/<host>/<owner>/<repo>--<sha12>.git`) when explicit catalog metadata is absent.
    public static func inferredBareRepoIdentity(fromWorkspaceRoot root: String?) -> String? {
        guard let root = root?.trimmingCharacters(in: .whitespacesAndNewlines), !root.isEmpty else {
            return nil
        }
        let parts = root.split(whereSeparator: { $0 == "/" || $0 == "\\" }).map(String.init)
        guard parts.count >= 4 else { return nil }
        for index in 0..<(parts.count - 3) {
            let segment = parts[index].lowercased()
            let next = parts[index + 1].lowercased()
            let isGoatDir = segment == ".goat2" || segment == ".goat" || segment.hasPrefix(".goat2-") || segment.hasPrefix(".goat-")
            guard isGoatDir && next == "repos" else { continue }
            var repoSegments = Array(parts[(index + 2)...])
            guard repoSegments.count >= 2, let last = repoSegments.last else { continue }
            let strippedLast = ThreadProjectLabel.stripManagedBareRepoSuffix(last)
            guard strippedLast != last else { continue }
            repoSegments[repoSegments.count - 1] = strippedLast
            return normalizeRepositoryIdentity(repoSegments.joined(separator: "/"))
        }
        return nil
    }

    public static func unifiedKey(forRepositoryIdentity identity: String) -> String {
        "\(repoKeyPrefix)\(identity)"
    }

    public static func repositoryIdentity(fromUnifiedKey key: String) -> String? {
        guard key.hasPrefix(repoKeyPrefix) else { return nil }
        return normalizeRepositoryIdentity(String(key.dropFirst(repoKeyPrefix.count)))
    }

    /// Resolves the canonical repository identity for a thread from catalog project keys, workspace roots,
    /// or managed bare-repo cache paths.
    public func repositoryIdentity(for thread: ThreadSummary) -> String? {
        if thread.isScratchProject || groupingMode == .separate { return nil }
        if !thread.projectKey.isEmpty, let byKey = identityByProjectKey[thread.projectKey] {
            return byKey
        }
        if let root = thread.projectWorkspaceRoot {
            let normalized = Self.normalizePath(root)
            if !normalized.isEmpty,
               let byRoot = identityByWorkspaceRoot[Self.scopedRootKey(environmentId: thread.machineID, normalizedRoot: normalized)] {
                return byRoot
            }
            if let inferred = Self.inferredBareRepoIdentity(fromWorkspaceRoot: root) {
                return inferred
            }
        }
        return nil
    }

    /// Resolves the canonical repository identity for a pending draft.
    public func repositoryIdentity(environmentId: String, projectId: String?, cwd: String?) -> String? {
        guard groupingMode != .separate else { return nil }
        if let projectId, !projectId.isEmpty, projectId != newTaskNoProjectStartLocationID {
            let scopedKey = "\(environmentId):\(projectId)"
            if let byKey = identityByProjectKey[scopedKey] {
                return byKey
            }
        }
        if let cwd {
            let normalized = Self.normalizePath(cwd)
            if !normalized.isEmpty,
               let byRoot = identityByWorkspaceRoot[Self.scopedRootKey(environmentId: environmentId, normalizedRoot: normalized)] {
                return byRoot
            }
            if let inferred = Self.inferredBareRepoIdentity(fromWorkspaceRoot: cwd) {
                return inferred
            }
        }
        return nil
    }

    /// Builds unified project filter options across machines (most recent first, preserving `"No project"` last).
    public func projectOptions(from threads: [ThreadSummary]) -> [ThreadProjectOption] {
        struct GroupAccumulator {
            let key: String
            let repositoryIdentity: String?
            var label: String
            var bestRank: Int
            var bestRootLen: Int
            var memberKeys: Set<String>
        }

        var orderedKeys: [String] = []
        var accumulators: [String: GroupAccumulator] = [:]

        for thread in threads where !thread.isArchived && !thread.isScratchProject && !thread.projectKey.isEmpty {
            let repoIdentity = repositoryIdentity(for: thread)
            let optionKey = repoIdentity.map(Self.unifiedKey(forRepositoryIdentity:)) ?? thread.projectKey
            let candidateLabel = thread.projectLabel
                ?? repoIdentity.flatMap { canonicalLabelByIdentity[$0] ?? Self.repoSlug(of: $0) }
            guard let label = candidateLabel, !label.isEmpty else { continue }

            let rootLen = thread.projectWorkspaceRoot.map { Self.normalizePath($0).count } ?? Int.max
            let rank = repoIdentity.map {
                Self.candidateRank(workspaceRoot: thread.projectWorkspaceRoot, label: label, repositoryIdentity: $0)
            } ?? 1

            if var existing = accumulators[optionKey] {
                existing.memberKeys.insert(thread.projectKey)
                if let repoIdentity, let catalogLabel = canonicalLabelByIdentity[repoIdentity] {
                    existing.label = catalogLabel
                    existing.bestRank = -1
                } else if rank < existing.bestRank || (rank == existing.bestRank && rootLen < existing.bestRootLen) {
                    existing.label = label
                    existing.bestRank = rank
                    existing.bestRootLen = rootLen
                }
                accumulators[optionKey] = existing
            } else {
                let initialLabel = repoIdentity.flatMap { canonicalLabelByIdentity[$0] } ?? label
                let initialRank = (repoIdentity.flatMap { canonicalLabelByIdentity[$0] } != nil) ? -1 : rank
                orderedKeys.append(optionKey)
                accumulators[optionKey] = GroupAccumulator(
                    key: optionKey,
                    repositoryIdentity: repoIdentity,
                    label: initialLabel,
                    bestRank: initialRank,
                    bestRootLen: rootLen,
                    memberKeys: [thread.projectKey]
                )
            }
        }

        var options = orderedKeys.compactMap { key -> ThreadProjectOption? in
            guard let acc = accumulators[key] else { return nil }
            return ThreadProjectOption(
                key: acc.key,
                label: acc.label,
                memberProjectKeys: acc.memberKeys,
                repositoryIdentity: acc.repositoryIdentity
            )
        }
        if threads.contains(where: { !$0.isArchived && $0.isScratchProject }) {
            options.append(ThreadProjectOption(key: ThreadProjectOption.noProjectKey, label: ""))
        }
        return options
    }

    /// Resolves a selected/persisted filter key against current options, migrating legacy per-machine keys
    /// (`"<env>:<projectID>"`) onto their unified `"repo:<identity>"` option cleanly.
    public static func resolveScopedProjectKey(_ selectedKey: String?, in options: [ThreadProjectOption]) -> String? {
        guard let selectedKey else { return nil }
        if options.contains(where: { $0.key == selectedKey }) {
            return selectedKey
        }
        if let unified = options.first(where: { $0.memberProjectKeys.contains(selectedKey) }) {
            return unified.key
        }
        return nil
    }

    /// Matches a thread against the resolved project filter key (supports `noProjectKey`, unified
    /// `"repo:<identity>"` across machines, and legacy per-machine project keys).
    public func matches(thread: ThreadSummary, selectedProjectKey: String) -> Bool {
        if selectedProjectKey == ThreadProjectOption.noProjectKey {
            return thread.isScratchProject
        }
        if let targetIdentity = Self.repositoryIdentity(fromUnifiedKey: selectedProjectKey) {
            return repositoryIdentity(for: thread) == targetIdentity
        }
        if thread.projectKey == selectedProjectKey {
            return true
        }
        if let targetIdentity = identityByProjectKey[selectedProjectKey] {
            return repositoryIdentity(for: thread) == targetIdentity
        }
        return false
    }

    /// The same for a project of one machine, also when none of its threads is listed.
    func matches(project: ProjectOnMachine, selectedProjectKey: String) -> Bool {
        if "\(project.machineID):\(project.projectID)" == selectedProjectKey { return true }
        guard let targetIdentity = Self.repositoryIdentity(fromUnifiedKey: selectedProjectKey) else { return false }
        return repositoryIdentity(environmentId: project.machineID, projectId: project.projectID, cwd: nil) == targetIdentity
    }

    /// Filters pending unsent drafts under unified repository grouping as well as legacy per-machine keys.
    func filteredPendingDrafts(
        _ drafts: [NewTaskPendingDraft],
        machineID: String?,
        scopedProjectKey: String?,
        searchQuery: String
    ) -> [NewTaskPendingDraft] {
        if scopedProjectKey == ThreadProjectOption.noProjectKey {
            return NewTaskPendingDrafts.filtered(
                drafts,
                machineID: machineID,
                projectKey: nil,
                searchQuery: searchQuery
            ).filter { $0.projectId == newTaskNoProjectStartLocationID }
        }
        if let scopedProjectKey,
           let targetIdentity = Self.repositoryIdentity(fromUnifiedKey: scopedProjectKey) {
            return NewTaskPendingDrafts.filtered(
                drafts,
                machineID: machineID,
                projectKey: nil,
                searchQuery: searchQuery
            ).filter { draft in
                repositoryIdentity(
                    environmentId: draft.environmentId,
                    projectId: draft.projectId,
                    cwd: draft.cwd
                ) == targetIdentity
            }
        }
        return NewTaskPendingDrafts.filtered(
            drafts,
            machineID: machineID,
            projectKey: scopedProjectKey,
            searchQuery: searchQuery
        )
    }

    private static func candidateRank(workspaceRoot: String?, label: String, repositoryIdentity: String) -> Int {
        let leaf = workspaceRoot.flatMap { path -> String? in
            path.split(whereSeparator: { $0 == "/" || $0 == "\\" }).map(String.init).last
        } ?? label
        let aux = isAuxiliaryCheckoutSegment(leaf)
        let slug = repoSlug(of: repositoryIdentity)?.lowercased()
        let normalizedLeaf = ThreadProjectLabel.stripManagedBareRepoSuffix(leaf).lowercased()
        let matchesSlug = slug != nil && (normalizedLeaf == slug || label.lowercased() == slug)
        if !aux && matchesSlug { return 0 }
        if !aux { return 1 }
        return 2
    }

    private static func isAuxiliaryCheckoutSegment(_ segment: String) -> Bool {
        guard !segment.isEmpty else { return false }
        let range = NSRange(location: 0, length: (segment as NSString).length)
        return auxiliaryCheckoutRegex.firstMatch(in: segment, options: [], range: range) != nil
    }

    private static func repoSlug(of repositoryIdentity: String) -> String? {
        repositoryIdentity.split(separator: "/").last.map(String.init)
    }

    private static func scopedRootKey(environmentId: String, normalizedRoot: String) -> String {
        "\(environmentId)\u{0000}\(normalizedRoot)"
    }

    /// RN `deriveRepositoryRelativeProjectPath`: "" at the root, nil without a root or outside it.
    static func relativePath(of workspaceRoot: String, under repositoryRoot: String?) -> String? {
        let path = normalizePath(workspaceRoot).replacingOccurrences(of: "\\", with: "/")
        let root = normalizePath(repositoryRoot ?? "").replacingOccurrences(of: "\\", with: "/")
        guard !path.isEmpty, !root.isEmpty else { return nil }
        if path == root { return "" }
        let prefix = root.hasSuffix("/") ? root : root + "/"
        return path.hasPrefix(prefix) ? String(path.dropFirst(prefix.count)) : nil
    }

    private static func normalizePath(_ path: String) -> String {
        var trimmed = path.trimmingCharacters(in: .whitespacesAndNewlines)
        while trimmed.count > 1 && (trimmed.hasSuffix("/") || trimmed.hasSuffix("\\")) {
            trimmed.removeLast()
        }
        return trimmed
    }
}
