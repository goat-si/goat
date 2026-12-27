import Foundation

/// Deterministic in-memory Settings > Project overview backing for `PreviewGoatCoreClient`.
final class PreviewProjectOverviewBacking: @unchecked Sendable {
    private let lock = NSLock()
    private var snapshot: SettingsProjectOverviewSnapshot
    private var actionsFiles: [String: SettingsProjectFileResult]
    private var clearedDraftKeys: [String] = []

    init() {
        let studioDefaultScript = SettingsProjectActionScript(
            id: "default-bootstrap",
            name: "Bootstrap workspace",
            command: "pnpm install --frozen-lockfile",
            icon: "play",
            runOnWorktreeCreate: true
        )
        let studioEnv = SettingsProjectOverviewEnvironment(
            id: "studio",
            label: "Mac Studio",
            displayURL: "studio.local:4040",
            isConnected: true,
            canOperate: true,
            canReadFilesystem: true,
            canWriteSettings: true,
            supportsProjectOrganization: true,
            supportsProjectSettingsOverrides: true,
            defaultProjectScripts: [studioDefaultScript],
            projectSettingsFolded: true
        )
        let miniEnv = SettingsProjectOverviewEnvironment(
            id: "mini",
            label: "Mac mini",
            displayURL: "mini.local:4040",
            isConnected: true,
            canOperate: true,
            canReadFilesystem: true,
            canWriteSettings: true,
            supportsProjectOrganization: true,
            supportsProjectSettingsOverrides: true,
            defaultProjectScripts: [],
            projectSettingsFolded: true
        )
        let goatStudio = SettingsProjectOverviewMember(
            projectID: "p-goat-studio",
            environmentID: "studio",
            title: "goat",
            hasCustomTitle: false,
            workspaceRoot: "/Users/dev/src/goat",
            repositoryCanonicalKey: "repo:github.com/goat-si/goat",
            repositoryDisplayName: "goat-si/goat",
            repositoryName: "goat"
        )
        let goatMini = SettingsProjectOverviewMember(
            projectID: "p-goat-mini",
            environmentID: "mini",
            title: "goat",
            hasCustomTitle: false,
            workspaceRoot: "/Users/mini/src/goat",
            repositoryCanonicalKey: "repo:github.com/goat-si/goat",
            repositoryDisplayName: "goat-si/goat",
            repositoryName: "goat"
        )
        let notesStudio = SettingsProjectOverviewMember(
            projectID: "p-notes-studio",
            environmentID: "studio",
            title: "notes",
            hasCustomTitle: false,
            workspaceRoot: "/Users/dev/notes"
        )
        let goatGroup = SettingsProjectOverviewGroup(
            key: "repo:github.com/goat-si/goat",
            label: "goat-si/goat",
            representative: goatStudio,
            members: [goatStudio, goatMini],
            pinned: false,
            archived: false
        )
        let notesGroup = SettingsProjectOverviewGroup(
            key: "local:studio:p-notes-studio",
            label: "notes",
            representative: notesStudio,
            members: [notesStudio],
            pinned: false,
            archived: true
        )
        let threads = [
            SettingsProjectOverviewThread(environmentID: "studio", projectID: "p-goat-studio", settledAtMs: nil),
            SettingsProjectOverviewThread(environmentID: "mini", projectID: "p-goat-mini", settledAtMs: nil),
        ]
        let olderSettled: [String: SettingsProjectOlderSettledState] = [
            "studio": SettingsProjectOlderSettledState(
                environmentID: "studio",
                beforeMs: 1_700_000_000_000,
                countsByProjectID: ["p-goat-studio": 2],
                sideChatCountsByProjectID: ["p-goat-studio": 0]
            ),
            "mini": SettingsProjectOlderSettledState(
                environmentID: "mini",
                beforeMs: 1_700_000_000_000,
                countsByProjectID: [:],
                sideChatCountsByProjectID: [:]
            ),
        ]
        self.snapshot = SettingsProjectOverviewSnapshot(
            environments: [studioEnv, miniEnv],
            groups: [goatGroup, notesGroup],
            threads: threads,
            olderSettledByEnvironment: olderSettled
        )
        self.actionsFiles = [
            "mini:/Users/mini/src/goat": SettingsProjectFileResult(
                status: .valid,
                relativePath: "goat.json",
                setupScript: SettingsProjectActionScript(
                    id: "repo-setup",
                    name: "Setup checkout",
                    command: "pnpm install && pnpm build",
                    icon: "play",
                    runOnWorktreeCreate: true
                )
            ),
        ]
    }

    func loadSnapshot() -> SettingsProjectOverviewSnapshot {
        lock.withLock { snapshot }
    }

    func updateMember(environmentID: String, projectID: String, update: SettingsProjectOverviewMemberUpdate) {
        lock.withLock {
            for groupIndex in snapshot.groups.indices {
                var group = snapshot.groups[groupIndex]
                guard let memberIndex = group.members.firstIndex(where: {
                    $0.environmentID == environmentID && $0.projectID == projectID
                }) else { continue }
                if let title = update.title {
                    group.members[memberIndex].title = title
                    group.members[memberIndex].hasCustomTitle = true
                }
                if let pinned = update.pinned {
                    group.pinned = pinned
                }
                if let archived = update.archived {
                    group.archived = archived
                }
                if let first = group.members.first {
                    group.representative = first
                    group.label = deriveProjectGroupLabel(groupKey: group.key, representative: first, members: group.members)
                }
                snapshot.groups[groupIndex] = group
            }
        }
    }

    func deleteMember(environmentID: String, projectID: String) {
        lock.withLock {
            for groupIndex in snapshot.groups.indices.reversed() {
                var group = snapshot.groups[groupIndex]
                group.members.removeAll { $0.environmentID == environmentID && $0.projectID == projectID }
                if group.members.isEmpty {
                    snapshot.groups.remove(at: groupIndex)
                } else {
                    group.representative = group.members[0]
                    group.label = deriveProjectGroupLabel(
                        groupKey: group.key,
                        representative: group.representative,
                        members: group.members
                    )
                    snapshot.groups[groupIndex] = group
                }
            }
            snapshot.threads.removeAll { $0.environmentID == environmentID && $0.projectID == projectID }
        }
    }

    func loadActionsFile(environmentID: String, workspaceRoot: String) -> SettingsProjectFileResult {
        lock.withLock {
            actionsFiles["\(environmentID):\(workspaceRoot)"]
                ?? SettingsProjectFileResult(status: .missing, relativePath: "goat.json", setupScript: nil)
        }
    }

    func updateActions(environmentID: String, projectID: String, change: SettingsProjectOverviewActionChange) {
        lock.withLock {
            for groupIndex in snapshot.groups.indices {
                var group = snapshot.groups[groupIndex]
                guard let memberIndex = group.members.firstIndex(where: {
                    $0.environmentID == environmentID && $0.projectID == projectID
                }) else { continue }
                switch change {
                case .turnOff:
                    group.members[memberIndex].scriptOverride = .override([])
                case .inherit:
                    group.members[memberIndex].scriptOverride = .none
                }
                snapshot.groups[groupIndex] = group
            }
        }
    }

    func clearComposerDrafts(environmentID: String, projectID: String) {
        lock.withLock {
            clearedDraftKeys.append("\(environmentID):\(projectID)")
        }
    }
}

extension PreviewGoatCoreClient {
    public func loadProjectOverviewSnapshot() async throws -> SettingsProjectOverviewSnapshot {
        try checkForcedError()
        if demoMode != nil { return SettingsProjectOverviewSnapshot(environments: [], groups: [], threads: [], olderSettledByEnvironment: nil) }
        return projectOverview.loadSnapshot()
    }

    public func updateProjectOverviewMember(
        environmentID: String,
        projectID: String,
        update: SettingsProjectOverviewMemberUpdate
    ) async throws {
        try checkForcedError()
        projectOverview.updateMember(environmentID: environmentID, projectID: projectID, update: update)
    }

    public func deleteProjectOverviewMember(environmentID: String, projectID: String, force: Bool) async throws {
        try checkForcedError()
        _ = force
        projectOverview.deleteMember(environmentID: environmentID, projectID: projectID)
    }

    public func loadProjectOverviewActionsFile(environmentID: String, workspaceRoot: String) async throws -> SettingsProjectFileResult {
        try checkForcedError()
        return projectOverview.loadActionsFile(environmentID: environmentID, workspaceRoot: workspaceRoot)
    }

    public func updateProjectOverviewActions(
        environmentID: String,
        projectID: String,
        change: SettingsProjectOverviewActionChange
    ) async throws {
        try checkForcedError()
        projectOverview.updateActions(environmentID: environmentID, projectID: projectID, change: change)
    }

    public func clearProjectOverviewComposerDrafts(environmentID: String, projectID: String) async throws {
        try checkForcedError()
        projectOverview.clearComposerDrafts(environmentID: environmentID, projectID: projectID)
    }
}
