import Foundation

/// RN `PREFIX` (`new-task-start-locations.ts:9`): prefix for synthetic no-project and folder-path start locations.
public let newTaskFolderStartLocationPrefix = "goat2-folder:"

/// Validation errors for the "Folder path" start location prompt (`NewTaskRouteScreen.tsx:556-566`).
public enum NewTaskFolderPathValidationError: Error, Sendable, Equatable {
    case empty
    case notAbsolute

    public var alertTitle: String {
        switch self {
        case .empty: return GoatL10n.sourceText("Enter a folder path")
        case .notAbsolute: return GoatL10n.sourceText("Enter a full folder path")
        }
    }

    public var alertMessage: String {
        switch self {
        case .empty: return GoatL10n.sourceText("The folder path cannot be empty.")
        case .notAbsolute: return GoatL10n.sourceText("Start with /, ~ or a drive letter such as C:\\.")
        }
    }
}

/// RN `normalizeStartFolderPath` (`new-task-start-locations.ts:26-42`).
public func normalizeNewTaskStartFolderPath(
    _ raw: String
) -> Result<String, NewTaskFolderPathValidationError> {
    let value = raw.trimmingCharacters(in: .whitespacesAndNewlines)
    guard !value.isEmpty else { return .failure(.empty) }

    let chars = Array(value)
    let isPosixAbsolute = chars.first == "/"
    let isHome = value == "~" || value.hasPrefix("~/") || value.hasPrefix("~\\")
    let isDriveAbsolute = chars.count >= 3
        && chars[0].isASCII && chars[0].isLetter
        && chars[1] == ":"
        && (chars[2] == "/" || chars[2] == "\\")
    let isUNC = isUNCPath(value)

    guard isPosixAbsolute || isHome || isDriveAbsolute || isUNC else {
        return .failure(.notAbsolute)
    }

    if isDriveAbsolute && chars.dropFirst(2).allSatisfy({ $0 == "/" || $0 == "\\" }) {
        return .success(String(chars.prefix(3)))
    }
    if value == "/" {
        return .success("/")
    }
    var trimmed = value
    while let last = trimmed.last, last == "/" || last == "\\" {
        trimmed.removeLast()
    }
    return .success(trimmed.isEmpty ? "/" : trimmed)
}

/// Synthetic project id for a folder-path draft (`new-task-start-locations.ts:46`).
public func newTaskFolderStartLocationID(path: String) -> String {
    newTaskFolderStartLocationPrefix + path
}

/// Display title for a folder-path draft (`new-task-start-locations.ts:47-49`).
public func newTaskFolderStartLocationTitle(path: String) -> String {
    if isRootOnlyPath(path) { return path }
    return path.split(whereSeparator: { $0 == "/" || $0 == "\\" }).last.map(String.init) ?? path
}

/// RN `displayWorkspacePath` (`new-task-project-picker.ts:32-37`): replaces the home directory prefix with `~`.
public func displayNewTaskWorkspacePath(_ workspaceRoot: String) -> String {
    var trimmed = workspaceRoot.trimmingCharacters(in: .whitespacesAndNewlines)
    while trimmed.count > 1, let last = trimmed.last, last == "/" || last == "\\" {
        trimmed.removeLast()
    }
    if trimmed == "~" || trimmed.hasPrefix("~/") {
        return trimmed
    }
    if let remainder = stripHomePrefix(trimmed) {
        return "~" + remainder.replacingOccurrences(of: "\\", with: "/")
    }
    return trimmed
}

/// RN `managedWorktreeSourceFolder` (`new-task-project-picker.ts:43-53`):
/// returns the source folder name when `workspaceRoot` is a GOAT-managed worktree (`<.../.goat*>/worktrees/<source>/<name>`).
public func managedWorktreeSourceFolder(_ workspaceRoot: String) -> String? {
    let segments = workspaceRoot
        .trimmingCharacters(in: .whitespacesAndNewlines)
        .split(whereSeparator: { $0 == "/" || $0 == "\\" })
        .map(String.init)
    let count = segments.count
    guard count >= 4, segments[count - 3] == "worktrees" else { return nil }
    let hasGoatAncestor = segments[0..<(count - 3)].contains { $0.hasPrefix(".goat") }
    return hasGoatAncestor ? ThreadProjectLabel.stripManagedBareRepoSuffix(segments[count - 2]) : nil
}

/// RN `workspaceFolderName` (`new-task-project-selection.ts:40-42`):
/// last folder segment, or nil for empty strings and filesystem/drive roots.
public func newTaskWorkspaceFolderName(_ workspaceRoot: String) -> String? {
    let trimmed = workspaceRoot.trimmingCharacters(in: .whitespacesAndNewlines)
    guard !trimmed.isEmpty, !isRootOnlyPath(trimmed) else { return nil }
    return trimmed.split(whereSeparator: { $0 == "/" || $0 == "\\" }).last.map(String.init)
}

/// Normalized repository identity key used for grouping and matching across machines.
func normalizedNewTaskRepositoryIdentity(_ identity: String?) -> String? {
    guard let trimmed = identity?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased(),
          !trimmed.isEmpty else {
        return nil
    }
    return trimmed
}

// MARK: - Picker Row & State Models

public struct NewTaskProjectPickerRow: Identifiable, Sendable, Equatable {
    public let id: String
    public let title: String
    public let projects: [NewTaskProjectOption]
    public let selectionTarget: NewTaskProjectOption
    public let machines: [String]
    public let subtitle: String
    public let isPinned: Bool

    public init(
        id: String,
        title: String,
        projects: [NewTaskProjectOption],
        selectionTarget: NewTaskProjectOption,
        machines: [String],
        subtitle: String,
        isPinned: Bool
    ) {
        self.id = id
        self.title = title
        self.projects = projects
        self.selectionTarget = selectionTarget
        self.machines = machines
        self.subtitle = subtitle
        self.isPinned = isPinned
    }
}

public struct NewTaskProjectEmptyState: Sendable, Equatable {
    public let title: String
    public let detail: String
    public let isLoading: Bool

    public init(title: String, detail: String, isLoading: Bool) {
        self.title = title
        self.detail = detail
        self.isLoading = isLoading
    }
}

public struct NewTaskProjectPickerState: Sendable, Equatable {
    public let allRows: [NewTaskProjectPickerRow]
    public let visibleRows: [NewTaskProjectPickerRow]
    public let startTarget: NewTaskEnvironmentOption?
    public let emptyState: NewTaskProjectEmptyState?
    public let showsSearchField: Bool
    public let showsAddProject: Bool

    public init(
        allRows: [NewTaskProjectPickerRow],
        visibleRows: [NewTaskProjectPickerRow],
        startTarget: NewTaskEnvironmentOption?,
        emptyState: NewTaskProjectEmptyState?,
        showsSearchField: Bool,
        showsAddProject: Bool
    ) {
        self.allRows = allRows
        self.visibleRows = visibleRows
        self.startTarget = startTarget
        self.emptyState = emptyState
        self.showsSearchField = showsSearchField
        self.showsAddProject = showsAddProject
    }
}

/// Pure grouping, ordering, search filtering, and empty-state derivation for `NewTaskProjectScreen`.
public enum NewTaskProjectPickerModel {
    private struct ProjectCluster {
        let id: String
        let order: Int
        var projects: [NewTaskProjectOption]
    }

    public static func resolvePreferredEnvironmentId(
        context: NewTaskContextSnapshot?,
        activeEnvironmentId: String?,
        defaultMachine: Bool
    ) -> String? {
        // A picker opened for a new thread starts on the default machine, whatever draft was open before it.
        if !defaultMachine, let activeEnvironmentId, !activeEnvironmentId.isEmpty {
            return activeEnvironmentId
        }
        guard let environments = context?.environments else { return nil }
        if defaultMachine {
            return environments.first(where: { $0.isDefault && $0.isConnected })?.id
                ?? environments.first(where: \.isDefault)?.id
                ?? environments.first(where: \.isConnected)?.id
        }
        return environments.first(where: \.isDefault)?.id
            ?? environments.first(where: \.isConnected)?.id
    }

    /// RN `startTarget` (`NewTaskRouteScreen.tsx:449-458`):
    /// preferred connected paired machine, else first connected paired machine.
    public static func resolveStartTarget(
        context: NewTaskContextSnapshot?,
        preferredEnvironmentId: String?
    ) -> NewTaskEnvironmentOption? {
        guard let environments = context?.environments else { return nil }
        if let preferredEnvironmentId,
           let preferred = environments.first(where: { $0.id == preferredEnvironmentId && $0.isConnected }) {
            return preferred
        }
        return environments.first(where: \.isConnected)
    }

    /// Groups and orders pickable projects matching `pickableProjectGroups` + `buildProjectPickerRows`.
    public static func buildRows(
        context: NewTaskContextSnapshot,
        preferredEnvironmentId: String?
    ) -> [NewTaskProjectPickerRow] {
        let pickable = context.projects.filter { project in
            !project.isArchived
                && !project.isScratch
                && managedWorktreeSourceFolder(project.workspaceRoot) == nil
        }
        guard !pickable.isEmpty else { return [] }

        let connectedIds = Set(context.environments.filter(\.isConnected).map(\.id))
        let labelsByEnvironment = Dictionary(
            uniqueKeysWithValues: context.environments.map { ($0.id, $0.label) }
        )

        var clusters: [ProjectCluster] = []
        var repoClusterIndex: [String: Int] = [:]
        var unidentifiedByName: [String: [Int]] = [:]

        for (index, project) in pickable.enumerated() {
            if let repoKey = normalizedNewTaskRepositoryIdentity(project.repositoryIdentity) {
                if let existing = repoClusterIndex[repoKey] {
                    clusters[existing].projects.append(project)
                } else {
                    repoClusterIndex[repoKey] = clusters.count
                    clusters.append(ProjectCluster(id: "repo:\(repoKey)", order: index, projects: [project]))
                }
            } else {
                let name = (newTaskWorkspaceFolderName(project.workspaceRoot) ?? project.title).lowercased()
                unidentifiedByName[name, default: []].append(index)
            }
        }

        // Unidentified checkouts with the same folder name on different machines merge into one row,
        // unless one machine holds two distinct folders with that name (ambiguous).
        for (name, indices) in unidentifiedByName {
            var foldersByEnv: [String: Set<String>] = [:]
            for idx in indices {
                let project = pickable[idx]
                let key = project.environmentId + "\0" + displayNewTaskWorkspacePath(project.workspaceRoot)
                foldersByEnv[project.environmentId, default: []].insert(key)
            }
            let ambiguous = foldersByEnv.values.contains { $0.count > 1 }
            if ambiguous {
                for idx in indices {
                    let project = pickable[idx]
                    clusters.append(ProjectCluster(
                        id: "\(project.environmentId):\(project.id)",
                        order: idx,
                        projects: [project]
                    ))
                }
            } else {
                let grouped = indices.map { pickable[$0] }
                let first = grouped[0]
                clusters.append(ProjectCluster(
                    id: "folder:\(name):\(first.environmentId):\(first.id)",
                    order: indices[0],
                    projects: grouped
                ))
            }
        }

        // Pinned groups first, preserving relative order within pinned and unpinned (`pickableProjectGroups`).
        let sortedClusters = clusters.sorted { lhs, rhs in
            let lhsPinned = lhs.projects.contains(where: \.isPinned)
            let rhsPinned = rhs.projects.contains(where: \.isPinned)
            if lhsPinned != rhsPinned { return lhsPinned }
            return lhs.order < rhs.order
        }

        return sortedClusters.map { cluster in
            let target = selectionTarget(
                for: cluster.projects,
                preferredEnvironmentId: preferredEnvironmentId,
                connectedEnvironmentIds: connectedIds
            )
            let ordered = cluster.projects.filter { $0.environmentId == target.environmentId }
                + cluster.projects.filter { $0.environmentId != target.environmentId }

            var seenMachines = Set<String>()
            var machines: [String] = []
            for checkout in ordered {
                guard let label = labelsByEnvironment[checkout.environmentId]?
                    .trimmingCharacters(in: .whitespacesAndNewlines),
                    !label.isEmpty,
                    seenMachines.insert(label).inserted else {
                    continue
                }
                machines.append(label)
            }

            return NewTaskProjectPickerRow(
                id: cluster.id,
                title: target.title,
                projects: cluster.projects,
                selectionTarget: target,
                machines: machines,
                subtitle: pickerSubtitle(checkouts: ordered, machines: machines),
                isPinned: cluster.projects.contains(where: \.isPinned)
            )
        }
    }

    /// RN `filterProjectPickerRows` (`new-task-project-picker.ts:225-242`).
    public static func filterRows(
        _ rows: [NewTaskProjectPickerRow],
        searchText: String
    ) -> [NewTaskProjectPickerRow] {
        let query = searchText.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard !query.isEmpty else { return rows }
        return rows.filter { row in
            row.title.lowercased().contains(query)
                || row.machines.contains { $0.lowercased().contains(query) }
                || row.projects.contains { project in
                    project.title.lowercased().contains(query)
                        || project.workspaceRoot.lowercased().contains(query)
                        || displayNewTaskWorkspacePath(project.workspaceRoot).lowercased().contains(query)
                }
        }
    }

    /// RN `deriveProjectEmptyState` + `NewTaskRouteScreen.tsx:666-727`.
    public static func deriveEmptyState(
        context: NewTaskContextSnapshot?,
        isLoadingContext: Bool,
        contextLoadError: String?,
        startTarget: NewTaskEnvironmentOption?,
        allRowsCount: Int,
        visibleRowsCount: Int
    ) -> NewTaskProjectEmptyState? {
        if allRowsCount > 0 {
            guard visibleRowsCount == 0 else { return nil }
            return NewTaskProjectEmptyState(
                title: GoatL10n.sourceText("No matching projects"),
                detail: GoatL10n.sourceText("Try a project name, folder or machine."),
                isLoading: false
            )
        }

        if context == nil {
            if isLoadingContext || contextLoadError == nil {
                return NewTaskProjectEmptyState(
                    title: GoatL10n.sourceText("Loading environments"),
                    detail: GoatL10n.sourceText("Checking saved environments on this device."),
                    isLoading: true
                )
            }
            let detail = contextLoadError?.trimmingCharacters(in: .whitespacesAndNewlines)
            return NewTaskProjectEmptyState(
                title: GoatL10n.sourceText("Environment unavailable"),
                detail: (detail?.isEmpty == false ? detail! : nil)
                    ?? GoatL10n.sourceText("The saved environment is offline. Check the URL or start the environment, then retry."),
                isLoading: false
            )
        }

        let environments = context?.environments ?? []
        if environments.isEmpty {
            return NewTaskProjectEmptyState(
                title: GoatL10n.sourceText("Connect your hub"),
                detail: GoatL10n.sourceText("Connect your hub before creating a task."),
                isLoading: false
            )
        }

        if let startTarget, !isLoadingContext {
            return NewTaskProjectEmptyState(
                title: GoatL10n.sourceText("No projects on \(startTarget.label)"),
                detail: GoatL10n.sourceText("Start with No project or a folder path, or add a project."),
                isLoading: false
            )
        }

        let hasConnecting = environments.contains { $0.phase == .connecting || $0.phase == .reconnecting }
        if (isLoadingContext || hasConnecting) && contextLoadError == nil {
            return NewTaskProjectEmptyState(
                title: GoatL10n.sourceText("Connecting to environment"),
                detail: GoatL10n.sourceText("Loading projects from the saved environment."),
                isLoading: true
            )
        }

        let hasUnavailable = environments.contains { $0.phase == .offline || $0.phase == .refused }
        if hasUnavailable && startTarget == nil {
            let detail = contextLoadError?.trimmingCharacters(in: .whitespacesAndNewlines)
            return NewTaskProjectEmptyState(
                title: GoatL10n.sourceText("Environment unavailable"),
                detail: (detail?.isEmpty == false ? detail! : nil)
                    ?? GoatL10n.sourceText("The saved environment is offline. Check the URL or start the environment, then retry."),
                isLoading: false
            )
        }

        return NewTaskProjectEmptyState(
            title: GoatL10n.sourceText("No projects found"),
            detail: GoatL10n.sourceText("The connected environment did not report any projects."),
            isLoading: false
        )
    }

    public static func buildState(
        context: NewTaskContextSnapshot?,
        isLoadingContext: Bool,
        contextLoadError: String?,
        activeEnvironmentId: String?,
        defaultMachine: Bool,
        searchText: String,
        hasAddProjectHandler: Bool,
        machineScope: String? = nil
    ) -> NewTaskProjectPickerState {
        // A fleet switch with no single copy of the draft's project lists that machine's projects only.
        var context = context
        if let machineScope, var scoped = context {
            scoped.projects = scoped.projects.filter { $0.environmentId == machineScope }
            context = scoped
        }
        let preferredEnv = resolvePreferredEnvironmentId(
            context: context,
            activeEnvironmentId: machineScope ?? activeEnvironmentId,
            defaultMachine: defaultMachine && machineScope == nil
        )
        let startTarget = resolveStartTarget(context: context, preferredEnvironmentId: preferredEnv)
        let allRows = context.map { buildRows(context: $0, preferredEnvironmentId: preferredEnv) } ?? []
        let visibleRows = filterRows(allRows, searchText: searchText)
        let emptyState = deriveEmptyState(
            context: context,
            isLoadingContext: isLoadingContext,
            contextLoadError: contextLoadError,
            startTarget: startTarget,
            allRowsCount: allRows.count,
            visibleRowsCount: visibleRows.count
        )
        let hasReadyEnvironment = context?.environments.contains(where: \.isConnected) ?? false
        return NewTaskProjectPickerState(
            allRows: allRows,
            visibleRows: visibleRows,
            startTarget: startTarget,
            emptyState: emptyState,
            showsSearchField: !allRows.isEmpty,
            showsAddProject: hasAddProjectHandler && hasReadyEnvironment
        )
    }

    /// RN `getProjectScopeSelectionTarget` (`new-task-project-selection.ts:20-37`), preferring non-auxiliary
    /// main checkouts over review/shard/bare caches when a machine holds multiple clones of the same repo.
    private static func selectionTarget(
        for checkouts: [NewTaskProjectOption],
        preferredEnvironmentId: String?,
        connectedEnvironmentIds: Set<String>
    ) -> NewTaskProjectOption {
        let ranked = checkouts.sorted { lhs, rhs in
            let lhsConnected = connectedEnvironmentIds.contains(lhs.environmentId)
            let rhsConnected = connectedEnvironmentIds.contains(rhs.environmentId)
            if lhsConnected != rhsConnected { return lhsConnected }
            let lhsPreferred = lhs.environmentId == preferredEnvironmentId
            let rhsPreferred = rhs.environmentId == preferredEnvironmentId
            if lhsPreferred != rhsPreferred { return lhsPreferred }
            let lhsRank = checkoutRank(lhs)
            let rhsRank = checkoutRank(rhs)
            if lhsRank != rhsRank { return lhsRank < rhsRank }
            return false
        }
        return ranked[0]
    }

    private static func checkoutRank(_ project: NewTaskProjectOption) -> Int {
        guard let leaf = newTaskWorkspaceFolderName(project.workspaceRoot)?.lowercased() else { return 2 }
        if leaf.range(of: "--[0-9a-f]{12}(?:\\.git)?$", options: [.regularExpression, .caseInsensitive]) != nil {
            return 3
        }
        let repoSlug = normalizedNewTaskRepositoryIdentity(project.repositoryIdentity)?
            .split(separator: "/")
            .last
            .map(String.init)
        if let repoSlug, leaf == repoSlug { return 0 }
        if leaf.range(of: "(?:^|[_-])(review|shard|devbuild|bare)$", options: [.regularExpression, .caseInsensitive]) != nil {
            return 2
        }
        return 1
    }

    /// RN `pickerSubtitle` (`new-task-project-picker.ts:207-222`).
    private static func pickerSubtitle(
        checkouts: [NewTaskProjectOption],
        machines: [String]
    ) -> String {
        let envCount = Set(checkouts.map(\.environmentId)).count
        if envCount > 1 {
            let shown = Array(machines.prefix(3))
            if shown.isEmpty {
                return GoatL10n.sourceText("\(envCount) machines")
            }
            let more = envCount - shown.count
            if more > 0 {
                return shown.joined(separator: ", ") + " +\(more)"
            }
            return shown.joined(separator: ", ")
        }
        var seenFolders = Set<String>()
        var folders: [String] = []
        for checkout in checkouts {
            let display = displayNewTaskWorkspacePath(checkout.workspaceRoot)
            if seenFolders.insert(display).inserted {
                folders.append(display)
            }
        }
        let whereText = folders.count == 1 ? folders[0] : GoatL10n.sourceText("\(folders.count) folders")
        if let firstMachine = machines.first {
            return "\(firstMachine) · \(whereText)"
        }
        return whereText
    }
}

// MARK: - Path Helpers

private func isRootOnlyPath(_ path: String) -> Bool {
    guard !path.isEmpty else { return true }
    let chars = Array(path)
    var index = 0
    if chars.count >= 2 && chars[0].isASCII && chars[0].isLetter && chars[1] == ":" {
        index = 2
    }
    return chars[index...].allSatisfy { $0 == "/" || $0 == "\\" }
}

private func isUNCPath(_ value: String) -> Bool {
    guard value.hasPrefix("\\\\") else { return false }
    let rest = value.dropFirst(2)
    guard let separator = rest.firstIndex(where: { $0 == "/" || $0 == "\\" }),
          separator != rest.startIndex else {
        return false
    }
    let afterHost = rest[rest.index(after: separator)...]
    guard let firstShareChar = afterHost.first, firstShareChar != "/", firstShareChar != "\\" else {
        return false
    }
    return true
}

private func stripHomePrefix(_ path: String) -> String? {
    // /root or /root/...
    if path == "/root" { return "" }
    if path.hasPrefix("/root/") || path.hasPrefix("/root\\") {
        return String(path.dropFirst("/root".count))
    }

    // /Users/<name> or /home/<name>
    for prefix in ["/Users/", "/home/"] where path.hasPrefix(prefix) {
        let after = path.dropFirst(prefix.count)
        guard let first = after.first, first != "/" else { return nil }
        if let nextSlash = after.firstIndex(where: { $0 == "/" || $0 == "\\" }) {
            return String(after[nextSlash...])
        }
        return ""
    }

    // [A-Za-z]:[/\]Users[/\]<name>
    let chars = Array(path)
    if chars.count >= 9,
       chars[0].isASCII && chars[0].isLetter,
       chars[1] == ":",
       (chars[2] == "/" || chars[2] == "\\") {
        let afterDrive = path.dropFirst(3)
        if afterDrive.hasPrefix("Users/") || afterDrive.hasPrefix("Users\\") {
            let afterUsers = afterDrive.dropFirst("Users/".count)
            guard let first = afterUsers.first, first != "/", first != "\\" else { return nil }
            if let nextSlash = afterUsers.firstIndex(where: { $0 == "/" || $0 == "\\" }) {
                return String(afterUsers[nextSlash...])
            }
            return ""
        }
    }

    return nil
}
