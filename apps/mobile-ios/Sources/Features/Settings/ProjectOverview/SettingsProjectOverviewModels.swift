import Foundation

// RN truth (origin/goat2 5f774cf45e):
// - apps/mobile/src/features/settings/SettingsProjectOverviewRouteScreen.tsx:54-506
// - apps/mobile/src/features/settings/ProjectActionsSettings.tsx:45-288
// - packages/client-runtime/src/state/projectGrouping.ts:235-296
// - packages/client-runtime/src/state/projectRemoval.ts:15-31,53-82
// - packages/client-runtime/src/state/olderSettledThreads.ts:193-220
// - packages/contracts/src/orchestrationV2OlderSettled.ts:9-19
// - apps/mobile/src/state/olderSettledShelf.ts:105-139
// - packages/shared/src/projectScripts.ts:20-73,103-110

public struct SettingsProjectActionScript: Identifiable, Sendable, Equatable, Hashable {
    public var id: String
    public var name: String
    public var command: String
    public var icon: String
    public var runOnWorktreeCreate: Bool
    public var runOnSettle: Bool
    public var runAsCheck: Bool

    public init(
        id: String,
        name: String,
        command: String,
        icon: String = "play",
        runOnWorktreeCreate: Bool = false,
        runOnSettle: Bool = false,
        runAsCheck: Bool = false
    ) {
        self.id = id
        self.name = name
        self.command = command
        self.icon = icon
        self.runOnWorktreeCreate = runOnWorktreeCreate
        self.runOnSettle = runOnSettle
        self.runAsCheck = runAsCheck
    }

    /// RN `projectScriptMenuLabel` (packages/shared/src/projectScripts.ts:103-110).
    public var menuLabel: String {
        var roles: [String] = []
        if runOnWorktreeCreate { roles.append(GoatL10n.sourceText("setup")) }
        if runOnSettle { roles.append(GoatL10n.sourceText("on settle")) }
        if runAsCheck { roles.append(GoatL10n.sourceText("check")) }
        return roles.isEmpty ? name : "\(name) (\(roles.joined(separator: ", ")))"
    }
}

public enum SettingsProjectScriptOverride: Sendable, Equatable {
    case none
    case override([SettingsProjectActionScript])
    case legacyOverride([SettingsProjectActionScript]?)
}

public enum SettingsProjectScriptSource: String, Sendable, Equatable {
    case projectOverride = "project-override"
    case legacyOverride = "legacy-override"
    case stored
    case defaults
    case unconfigured
    case projectFile = "project-file"
}

public struct SettingsProjectScriptConfiguration: Sendable, Equatable {
    public var scripts: [SettingsProjectActionScript]
    public var source: SettingsProjectScriptSource

    public init(scripts: [SettingsProjectActionScript], source: SettingsProjectScriptSource) {
        self.scripts = scripts
        self.source = source
    }
}

public struct SettingsProjectFileResult: Sendable, Equatable {
    public enum Status: String, Sendable, Equatable {
        case unread
        case unreadable
        case loading
        case missing
        case invalid
        case valid
    }

    public var status: Status
    public var relativePath: String
    public var setupScript: SettingsProjectActionScript?

    public init(status: Status, relativePath: String = "goat.json", setupScript: SettingsProjectActionScript? = nil) {
        self.status = status
        self.relativePath = relativePath
        self.setupScript = setupScript
    }
}

public struct SettingsProjectOverviewEnvironment: Identifiable, Sendable, Equatable {
    public var id: String
    public var label: String
    public var displayURL: String?
    public var isConnected: Bool
    public var canOperate: Bool
    public var canReadFilesystem: Bool
    public var canWriteSettings: Bool
    public var supportsProjectOrganization: Bool
    public var supportsProjectSettingsOverrides: Bool
    public var defaultProjectScripts: [SettingsProjectActionScript]
    public var projectSettingsFolded: Bool

    public init(
        id: String,
        label: String,
        displayURL: String? = nil,
        isConnected: Bool,
        canOperate: Bool,
        canReadFilesystem: Bool,
        canWriteSettings: Bool,
        supportsProjectOrganization: Bool,
        supportsProjectSettingsOverrides: Bool,
        defaultProjectScripts: [SettingsProjectActionScript] = [],
        projectSettingsFolded: Bool = true
    ) {
        self.id = id
        self.label = label
        self.displayURL = displayURL
        self.isConnected = isConnected
        self.canOperate = canOperate
        self.canReadFilesystem = canReadFilesystem
        self.canWriteSettings = canWriteSettings
        self.supportsProjectOrganization = supportsProjectOrganization
        self.supportsProjectSettingsOverrides = supportsProjectSettingsOverrides
        self.defaultProjectScripts = defaultProjectScripts
        self.projectSettingsFolded = projectSettingsFolded
    }
}

public struct SettingsProjectOverviewMember: Identifiable, Sendable, Equatable {
    public var projectID: String
    public var environmentID: String
    public var title: String
    public var hasCustomTitle: Bool
    public var workspaceRoot: String
    public var repositoryCanonicalKey: String?
    public var repositoryDisplayName: String?
    public var repositoryName: String?
    public var repositoryRelativePath: String?
    public var storedScripts: [SettingsProjectActionScript]
    public var scriptOverride: SettingsProjectScriptOverride

    public var id: String { "\(environmentID):\(projectID)" }

    public init(
        projectID: String,
        environmentID: String,
        title: String,
        hasCustomTitle: Bool = false,
        workspaceRoot: String,
        repositoryCanonicalKey: String? = nil,
        repositoryDisplayName: String? = nil,
        repositoryName: String? = nil,
        repositoryRelativePath: String? = nil,
        storedScripts: [SettingsProjectActionScript] = [],
        scriptOverride: SettingsProjectScriptOverride = .none
    ) {
        self.projectID = projectID
        self.environmentID = environmentID
        self.title = title
        self.hasCustomTitle = hasCustomTitle
        self.workspaceRoot = workspaceRoot
        self.repositoryCanonicalKey = repositoryCanonicalKey
        self.repositoryDisplayName = repositoryDisplayName
        self.repositoryName = repositoryName
        self.repositoryRelativePath = repositoryRelativePath
        self.storedScripts = storedScripts
        self.scriptOverride = scriptOverride
    }
}

public struct SettingsProjectOverviewGroup: Identifiable, Sendable, Equatable {
    public var key: String
    public var label: String
    public var representative: SettingsProjectOverviewMember
    public var members: [SettingsProjectOverviewMember]
    public var pinned: Bool
    public var archived: Bool

    public var id: String { key }

    public init(
        key: String,
        label: String,
        representative: SettingsProjectOverviewMember,
        members: [SettingsProjectOverviewMember],
        pinned: Bool,
        archived: Bool
    ) {
        self.key = key
        self.label = label
        self.representative = representative
        self.members = members
        self.pinned = pinned
        self.archived = archived
    }
}

public struct SettingsProjectOlderSettledState: Sendable, Equatable {
    public var environmentID: String
    public var beforeMs: Int64
    public var countsByProjectID: [String: Int]
    /// Nil when a host only provides legacy total counts without separating side chats (RN returns null / unknown).
    public var sideChatCountsByProjectID: [String: Int]?

    public init(
        environmentID: String,
        beforeMs: Int64,
        countsByProjectID: [String: Int],
        sideChatCountsByProjectID: [String: Int]?
    ) {
        self.environmentID = environmentID
        self.beforeMs = beforeMs
        self.countsByProjectID = countsByProjectID
        self.sideChatCountsByProjectID = sideChatCountsByProjectID
    }
}

public struct SettingsProjectOverviewThread: Sendable, Equatable {
    public var environmentID: String
    public var projectID: String
    public var isSubagent: Bool
    public var isSideChat: Bool
    /// Mirrors RN `OrchestrationV2ThreadShell.settledOverride` (`"settled"`, `"active"`, or `nil`).
    public var settledOverride: String?
    /// Milliseconds since epoch when the thread settled; nil while active/unsettled.
    public var settledAtMs: Int64?

    public init(
        environmentID: String,
        projectID: String,
        isSubagent: Bool = false,
        isSideChat: Bool = false,
        settledOverride: String? = nil,
        settledAtMs: Int64? = nil
    ) {
        self.environmentID = environmentID
        self.projectID = projectID
        self.isSubagent = isSubagent
        self.isSideChat = isSideChat
        self.settledOverride = settledOverride
        self.settledAtMs = settledAtMs
    }

    public var removalThread: ProjectRemovalThread {
        ProjectRemovalThread(
            environmentID: environmentID,
            projectID: projectID,
            isSubagent: isSubagent,
            isSideChat: isSideChat
        )
    }
}

public struct SettingsProjectOverviewSnapshot: Sendable, Equatable {
    public var environments: [SettingsProjectOverviewEnvironment]
    public var groups: [SettingsProjectOverviewGroup]
    public var threads: [SettingsProjectOverviewThread]
    /// Nil when older settled counts are unavailable; removal confirm then treats thread counts as `.unknown` (P15C-08).
    public var olderSettledByEnvironment: [String: SettingsProjectOlderSettledState]?

    public init(
        environments: [SettingsProjectOverviewEnvironment],
        groups: [SettingsProjectOverviewGroup],
        threads: [SettingsProjectOverviewThread],
        olderSettledByEnvironment: [String: SettingsProjectOlderSettledState]?
    ) {
        self.environments = environments
        self.groups = groups
        self.threads = threads
        self.olderSettledByEnvironment = olderSettledByEnvironment
    }
}

public struct SettingsProjectOverviewMemberUpdate: Sendable, Equatable {
    public var title: String?
    public var pinned: Bool?
    public var archived: Bool?

    public init(title: String? = nil, pinned: Bool? = nil, archived: Bool? = nil) {
        self.title = title
        self.pinned = pinned
        self.archived = archived
    }
}

public enum SettingsProjectOverviewActionChange: String, Sendable, Equatable {
    case turnOff = "turn-off"
    case inherit
}

public struct SettingsProjectOverviewAlert: Equatable, Sendable {
    public var title: String
    public var message: String

    public init(title: String, message: String) {
        self.title = title
        self.message = message
    }
}

public struct SettingsProjectOverviewRemovalConfirmation: Equatable, Sendable {
    public var projectKey: String?
    public var members: [SettingsProjectOverviewMember]
    public var targetKind: ProjectRemovalTargetKind
    public var title: String
    public var message: String
    public var confirmText: String

    public init(
        projectKey: String?,
        members: [SettingsProjectOverviewMember],
        targetKind: ProjectRemovalTargetKind,
        title: String,
        message: String,
        confirmText: String
    ) {
        self.projectKey = projectKey
        self.members = members
        self.targetKind = targetKind
        self.title = title
        self.message = message
        self.confirmText = confirmText
    }
}

// MARK: - RN Pure Parity Helpers

/// RN `deriveProjectGroupLabel` (packages/client-runtime/src/state/projectGrouping.ts:235-296).
public func deriveProjectGroupLabel(
    groupKey: String,
    representative: SettingsProjectOverviewMember,
    members: [SettingsProjectOverviewMember]
) -> String {
    func uniqueNonEmpty(_ values: [String?]) -> [String] {
        var seen: Set<String> = []
        var result: [String] = []
        for value in values {
            guard let trimmed = value?.trimmingCharacters(in: .whitespacesAndNewlines), !trimmed.isEmpty else { continue }
            if seen.insert(trimmed).inserted { result.append(trimmed) }
        }
        return result
    }

    func isSubfolderOfRepositoryGroup(_ member: SettingsProjectOverviewMember) -> Bool {
        guard let canonicalKey = member.repositoryCanonicalKey, canonicalKey == groupKey else { return false }
        guard let relativePath = member.repositoryRelativePath?.trimmingCharacters(in: .whitespacesAndNewlines) else { return false }
        return !relativePath.isEmpty
    }

    let renamedTitles = uniqueNonEmpty(
        members
            .filter { $0.hasCustomTitle && !isSubfolderOfRepositoryGroup($0) }
            .map { Optional($0.title) }
    )
    if renamedTitles.count == 1, let renamedTitle = renamedTitles.first {
        return renamedTitle
    }

    let sharedTitles = uniqueNonEmpty(members.map { Optional($0.title) })
    let sharedDisplayNames = uniqueNonEmpty(members.map(\.repositoryDisplayName))
    let sharedRepositoryNames = uniqueNonEmpty(members.map(\.repositoryName))

    if sharedTitles.count == 1,
       let sharedTitle = sharedTitles.first,
       members.contains(where: \.hasCustomTitle) ||
           (!sharedDisplayNames.contains(sharedTitle) && !sharedRepositoryNames.contains(sharedTitle)) {
        return sharedTitle
    }
    if sharedDisplayNames.count == 1, let displayName = sharedDisplayNames.first {
        return displayName
    }
    if sharedRepositoryNames.count == 1, let repositoryName = sharedRepositoryNames.first {
        return repositoryName
    }

    if let canonicalKey = representative.repositoryCanonicalKey, canonicalKey == groupKey {
        if let displayName = representative.repositoryDisplayName?.trimmingCharacters(in: .whitespacesAndNewlines), !displayName.isEmpty {
            return displayName
        }
        if let repositoryName = representative.repositoryName?.trimmingCharacters(in: .whitespacesAndNewlines), !repositoryName.isEmpty {
            return repositoryName
        }
        return representative.title
    }
    return representative.title
}

/// RN `isOlderSettledThreadShell` (packages/contracts/src/orchestrationV2OlderSettled.ts:9-19).
public func isOlderSettledThreadShell(
    _ thread: SettingsProjectOverviewThread,
    beforeMs: Int64
) -> Bool {
    guard !thread.isSubagent,
          thread.settledOverride == "settled",
          let settledAtMs = thread.settledAtMs else {
        return false
    }
    return settledAtMs < beforeMs
}

/// RN `readUnloadedListedThreadCount` / `unloadedListedOlderSettledCount`
/// (apps/mobile/src/state/olderSettledShelf.ts:105-139, packages/client-runtime/src/state/olderSettledThreads.ts:193-220).
/// Returns `.unknown` whenever older-settled data is missing or lacks side-chat breakdown for a non-zero total (P15C-08).
public func readUnloadedListedThreadCount(
    members: [SettingsProjectOverviewMember],
    threads: [SettingsProjectOverviewThread],
    olderSettledByEnvironment: [String: SettingsProjectOlderSettledState]?
) -> ProjectUnloadedThreadCount {
    guard let olderSettledByEnvironment else { return .unknown }
    var unloaded = 0
    var seenEnvironments: Set<String> = []
    let environmentIDs = members.compactMap { member -> String? in
        seenEnvironments.insert(member.environmentID).inserted ? member.environmentID : nil
    }
    for environmentID in environmentIDs {
        guard let older = olderSettledByEnvironment[environmentID] else { continue }
        let projectIDs = Set(members.filter { $0.environmentID == environmentID }.map(\.projectID))
        for projectID in projectIDs {
            let total = older.countsByProjectID[projectID] ?? 0
            if total > 0 && older.sideChatCountsByProjectID == nil {
                return .unknown
            }
            let sideChats = older.sideChatCountsByProjectID?[projectID] ?? 0
            unloaded += max(0, total - sideChats)
        }
        for thread in threads where thread.environmentID == environmentID && projectIDs.contains(thread.projectID) {
            if !thread.isSideChat && isOlderSettledThreadShell(thread, beforeMs: older.beforeMs) {
                unloaded -= 1
            }
        }
    }
    return .known(max(0, unloaded))
}

/// RN `resolveProjectScriptConfiguration` (packages/shared/src/projectScripts.ts:20-39).
public func resolveProjectScriptConfiguration(
    environment: SettingsProjectOverviewEnvironment,
    member: SettingsProjectOverviewMember
) -> SettingsProjectScriptConfiguration {
    if case .override(let scripts) = member.scriptOverride {
        return SettingsProjectScriptConfiguration(scripts: scripts, source: .projectOverride)
    }
    if !environment.projectSettingsFolded {
        if case .legacyOverride(let legacy) = member.scriptOverride {
            return SettingsProjectScriptConfiguration(
                scripts: legacy ?? environment.defaultProjectScripts,
                source: .legacyOverride
            )
        }
        if !member.storedScripts.isEmpty {
            return SettingsProjectScriptConfiguration(scripts: member.storedScripts, source: .stored)
        }
    }
    return SettingsProjectScriptConfiguration(
        scripts: environment.defaultProjectScripts,
        source: environment.defaultProjectScripts.isEmpty ? .unconfigured : .defaults
    )
}

/// RN `resolveProjectSetupScriptConfiguration` (packages/shared/src/projectScripts.ts:42-63).
public func resolveProjectSetupScriptConfiguration(
    configuration: SettingsProjectScriptConfiguration,
    file: SettingsProjectFileResult?
) -> SettingsProjectScriptConfiguration {
    guard configuration.source == .unconfigured,
          let file,
          file.status == .valid,
          let declared = file.setupScript,
          declared.runOnWorktreeCreate else {
        return configuration
    }
    var id = "goat-file-setup"
    var suffix = 2
    while configuration.scripts.contains(where: { $0.id == id }) {
        id = "goat-file-setup-\(suffix)"
        suffix += 1
    }
    let resolved = SettingsProjectActionScript(
        id: id,
        name: declared.name,
        command: declared.command,
        icon: declared.icon.isEmpty ? "play" : declared.icon,
        runOnWorktreeCreate: true,
        runOnSettle: declared.runOnSettle,
        runAsCheck: declared.runAsCheck
    )
    return SettingsProjectScriptConfiguration(
        scripts: configuration.scripts + [resolved],
        source: .projectFile
    )
}

/// RN `projectScriptsInheritDefaults` (packages/shared/src/projectScripts.ts:65-75).
public func projectScriptsInheritDefaults(
    environment: SettingsProjectOverviewEnvironment,
    member: SettingsProjectOverviewMember
) -> Bool {
    if case .override = member.scriptOverride {
        return false
    }
    if environment.projectSettingsFolded {
        return true
    }
    switch member.scriptOverride {
    case .legacyOverride(let legacy):
        return legacy == nil
    case .none:
        return member.storedScripts.isEmpty
    case .override:
        return false
    }
}

/// P15C-08: requires every caller to pass explicit `unloadedThreadCount` (real unloaded count or `.unknown`),
/// never relying on `planProjectRemoval`'s `.known(0)` default.
public enum SettingsProjectOverviewRemovalPlanner {
    public static func plan(
        members: [SettingsProjectOverviewMember],
        environments: [SettingsProjectOverviewEnvironment],
        groupMemberCount: Int,
        hasOtherMembers: Bool,
        displayName: String,
        threads: [SettingsProjectOverviewThread],
        unloadedThreadCount: ProjectUnloadedThreadCount
    ) -> ProjectRemovalPlan {
        let managedMembers = members.map { member in
            let env = environments.first { $0.id == member.environmentID }
            return ManagedProjectMember(
                projectId: member.projectID,
                environmentId: member.environmentID,
                environmentLabel: env?.label,
                title: member.title,
                workspaceRoot: member.workspaceRoot,
                isOnline: env?.isConnected ?? false,
                repositoryCanonicalKey: member.repositoryCanonicalKey
            )
        }
        return planProjectRemoval(
            members: managedMembers,
            groupMemberCount: groupMemberCount,
            hasOtherMembers: hasOtherMembers,
            displayName: displayName,
            threads: threads.map(\.removalThread),
            unloadedThreadCount: unloadedThreadCount
        )
    }
}
