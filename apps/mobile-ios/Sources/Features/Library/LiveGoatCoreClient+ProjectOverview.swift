import Foundation

/// Live `GoatCoreProjectOverviewCalling` implementation backed by canonical `goat2-contracts`
/// project RPCs (`update_project`, `delete_project`, `workspace_read_file`) and live
/// `HostFrame::Projects` / `cards_*` / `threadList` projections.
extension LiveGoatCoreClient {
    public var canLoadProjectOverview: Bool { true }

    public func loadProjectOverviewSnapshot() async throws -> SettingsProjectOverviewSnapshot {
        let connected = lock.withLock { Set(socketIDByEnv.keys) }
        let pairedEnvList: [SettingsProjectOverviewEnvironment] = lock.withLock {
            machineOrder.compactMap { envID -> SettingsProjectOverviewEnvironment? in
                guard let rec = pairedMachines[envID] else { return nil }
                let isOnline = socketIDByEnv[envID] != nil
                let label = frames.hostLabel(for: envID) ?? rec.displayName
                let botSnap = frames.botSettings.snapshot(for: envID)
                let canOperate = botSnap.canOperate(connected: isOnline)
                let canWriteSettings = botSnap.canWriteSettings(connected: isOnline)
                return SettingsProjectOverviewEnvironment(
                    id: envID,
                    label: label,
                    displayURL: rec.hostAddress.isEmpty ? nil : rec.hostAddress,
                    isConnected: isOnline,
                    canOperate: canOperate,
                    canReadFilesystem: isOnline,
                    canWriteSettings: canWriteSettings,
                    supportsProjectOrganization: isOnline,
                    supportsProjectSettingsOverrides: isOnline,
                    defaultProjectScripts: [],
                    projectSettingsFolded: true
                )
            }
        }
        let pairedIDs = Set(pairedEnvList.map(\.id))
        let fleetEnvList: [SettingsProjectOverviewEnvironment] = frames.catalog
            .liveFleetPeers(connectedTransports: connected)
            .compactMap { peer -> SettingsProjectOverviewEnvironment? in
                guard !peer.isHidden, !pairedIDs.contains(peer.nodeID) else { return nil }
                let isOnline = connected.contains(peer.transportEnvironmentID) && peer.isEnabled && peer.isOnline
                // `update_project` / `delete_project` have no `machine` relay field in `ClientFrame`:
                // unpaired fleet peers are read-only until paired directly.
                return SettingsProjectOverviewEnvironment(
                    id: peer.nodeID,
                    label: peer.label,
                    displayURL: peer.hostAddress.isEmpty ? nil : peer.hostAddress,
                    isConnected: isOnline,
                    canOperate: false,
                    canReadFilesystem: false,
                    canWriteSettings: false,
                    supportsProjectOrganization: false,
                    supportsProjectSettingsOverrides: false,
                    defaultProjectScripts: [],
                    projectSettingsFolded: true
                )
            }
        let environments = pairedEnvList + fleetEnvList

        let liveProjects = frames.catalog.liveProjects().filter { !$0.isScratch }
        var membersByGroupKey: [String: (pinned: Bool, archived: Bool, members: [SettingsProjectOverviewMember])] = [:]
        var groupOrder: [String] = []
        for proj in liveProjects {
            let groupKey: String
            if let repoKey = proj.repositoryIdentity?.trimmingCharacters(in: .whitespacesAndNewlines), !repoKey.isEmpty {
                groupKey = repoKey
            } else {
                groupKey = "\(proj.environmentID):\(proj.id)"
            }
            let storedScripts: [SettingsProjectActionScript] = frames.botSettings.runtimeStore
                .projectScripts(environmentID: proj.environmentID, projectID: proj.id)
                .map {
                    SettingsProjectActionScript(id: $0.id, name: $0.name, command: $0.command)
                }
            let scriptOverride: SettingsProjectScriptOverride
            // repositoryActionsEnabled covers only the actions of goat.json. The project's own list always runs.
            if !storedScripts.isEmpty {
                scriptOverride = .override(storedScripts)
            } else if proj.repositoryActionsEnabled == false {
                scriptOverride = .override([])
            } else {
                scriptOverride = .none
            }
            let member = SettingsProjectOverviewMember(
                projectID: proj.id,
                environmentID: proj.environmentID,
                title: proj.title,
                hasCustomTitle: proj.hasCustomTitle,
                workspaceRoot: proj.workspaceRoot,
                repositoryCanonicalKey: proj.repositoryIdentity,
                repositoryDisplayName: proj.repositoryIdentity,
                repositoryName: proj.title,
                repositoryRelativePath: nil,
                storedScripts: storedScripts,
                scriptOverride: scriptOverride
            )
            if var entry = membersByGroupKey[groupKey] {
                entry.pinned = entry.pinned || proj.isPinned
                entry.archived = entry.archived && proj.isArchived
                entry.members.append(member)
                membersByGroupKey[groupKey] = entry
            } else {
                groupOrder.append(groupKey)
                membersByGroupKey[groupKey] = (pinned: proj.isPinned, archived: proj.isArchived, members: [member])
            }
        }

        let groups: [SettingsProjectOverviewGroup] = groupOrder.compactMap { key in
            guard let entry = membersByGroupKey[key], let representative = entry.members.first else { return nil }
            let label = deriveProjectGroupLabel(groupKey: key, representative: representative, members: entry.members)
            return SettingsProjectOverviewGroup(
                key: key,
                label: label,
                representative: representative,
                members: entry.members,
                pinned: entry.pinned,
                archived: entry.archived
            )
        }

        let liveThreads = frames.liveThreads()
        let overviewThreads: [SettingsProjectOverviewThread] = liveThreads.compactMap { summary -> SettingsProjectOverviewThread? in
            guard !summary.projectID.isEmpty else { return nil }
            let isSubagent = (summary.lineageParentThreadID != nil && summary.sideChatOfThreadID == nil)
                || !summary.isOwnedAgent
            let isSideChat = summary.sideChatOfThreadID != nil
            let lifecycle = frames.threadList.lifecycleRecord(forScopedID: summary.id)
            let settledOverride: String? = (lifecycle?.settled == true) ? "settled" : nil
            let settledAtMs: Int64? = (lifecycle?.settled == true) ? lifecycle?.updatedAtMs : nil
            return SettingsProjectOverviewThread(
                environmentID: summary.machineID,
                projectID: summary.projectID,
                isSubagent: isSubagent,
                isSideChat: isSideChat,
                settledOverride: settledOverride,
                settledAtMs: settledAtMs
            )
        }

        // Older-settled server counts are not carried on `HostFrame::Projects`; return nil so
        // `readUnloadedListedThreadCount` reports `.unknown` honestly (P15C-08).
        return SettingsProjectOverviewSnapshot(
            environments: environments,
            groups: groups,
            threads: overviewThreads,
            olderSettledByEnvironment: nil
        )
    }

    public func updateProjectOverviewMember(
        environmentID: String,
        projectID: String,
        update: SettingsProjectOverviewMemberUpdate
    ) async throws {
        let envID = try requireExplicitEnvironmentID(environmentID)
        var params: [String: Any] = ["projectId": projectID]
        if let title = update.title?.trimmingCharacters(in: .whitespacesAndNewlines), !title.isEmpty {
            params["title"] = title
        }
        if let pinned = update.pinned {
            params["pinned"] = pinned
        }
        if let archived = update.archived {
            params["archived"] = archived
        }
        _ = try await performCanonicalRPC(
            environmentID: envID,
            method: "update_project",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params),
            clientRequestID: UUID().uuidString
        )
        frames.catalog.updateProjectOverviewFields(
            environmentID: envID,
            projectID: projectID,
            title: params["title"] as? String,
            pinned: update.pinned,
            archived: update.archived
        )
        notifyWorkspaceChanged()
    }

    public func deleteProjectOverviewMember(environmentID: String, projectID: String, force: Bool) async throws {
        let envID = try requireExplicitEnvironmentID(environmentID)
        _ = try await performCanonicalRPC(
            environmentID: envID,
            method: "delete_project",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON([
                "projectId": projectID,
                "force": force,
            ]),
            clientRequestID: UUID().uuidString
        )
        frames.catalog.removeProject(environmentID: envID, projectID: projectID)
        notifyWorkspaceChanged()
    }

    public func loadProjectOverviewActionsFile(
        environmentID: String,
        workspaceRoot: String
    ) async throws -> SettingsProjectFileResult {
        let envID = try requireExplicitEnvironmentID(environmentID)
        let trimmedRoot = workspaceRoot.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedRoot.isEmpty else {
            return SettingsProjectFileResult(status: .unreadable, relativePath: "goat.json")
        }
        do {
            let raw = try await performCanonicalRPCWithStructuredError(
                environmentID: envID,
                method: "workspace_read_file",
                paramsJSON: LiveGoatCoreClientProjections.encodeJSON([
                    "cwd": trimmedRoot,
                    "relativePath": "goat.json",
                    "allowMissing": true,
                ]),
                clientRequestID: UUID().uuidString
            )
            let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
            let fileObj = (root["workspaceFile"] as? [String: Any]) ?? root
            if (fileObj["exists"] as? Bool) == false {
                return SettingsProjectFileResult(status: .missing, relativePath: "goat.json")
            }
            guard let contents = (fileObj["contents"] as? String) ?? (fileObj["content"] as? String) else {
                return SettingsProjectFileResult(status: .unreadable, relativePath: "goat.json")
            }
            guard let jsonObj = LiveGoatCoreClientProjections.parseJSONObject(contents) else {
                return SettingsProjectFileResult(status: .invalid, relativePath: "goat.json")
            }
            let setupScript = Self.parseGoatJsonSetupScript(jsonObj)
            return SettingsProjectFileResult(
                status: .valid,
                relativePath: "goat.json",
                setupScript: setupScript
            )
        } catch let err as LiveStructuredRPCError where err.reason == "not_found" || err.reason == "missing" || err.reason == "deleted_on_disk" {
            return SettingsProjectFileResult(status: .missing, relativePath: "goat.json")
        } catch {
            let lower = error.localizedDescription.lowercased()
            if lower.contains("not found")
                || lower.contains("enoent")
                || lower.contains("missing")
                || lower.contains("no such file")
                || lower.contains("deleted on disk") {
                return SettingsProjectFileResult(status: .missing, relativePath: "goat.json")
            }
            return SettingsProjectFileResult(status: .unreadable, relativePath: "goat.json")
        }
    }

    public func updateProjectOverviewActions(
        environmentID: String,
        projectID: String,
        change: SettingsProjectOverviewActionChange
    ) async throws {
        let envID = try requireExplicitEnvironmentID(environmentID)
        let params: [String: Any]
        switch change {
        case .turnOff:
            params = [
                "projectId": projectID,
                "repositoryActionsEnabled": false,
                "scripts": [],
            ]
        case .inherit:
            params = [
                "projectId": projectID,
                "repositoryActionsEnabled": true,
                "scripts": [],
            ]
        }
        _ = try await performCanonicalRPC(
            environmentID: envID,
            method: "update_project",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params),
            clientRequestID: UUID().uuidString
        )
        frames.botSettings.runtimeStore.setProjectScripts(environmentID: envID, projectID: projectID, scripts: [])
        frames.catalog.updateProjectOverviewFields(
            environmentID: envID,
            projectID: projectID,
            repositoryActionsEnabled: change == .inherit
        )
        notifyWorkspaceChanged()
    }

    public func clearProjectOverviewComposerDrafts(environmentID: String, projectID: String) async throws {
        try await clearProjectOverviewComposerDrafts(
            environmentID: environmentID,
            projectID: projectID,
            draftStore: .live
        )
    }

    public func clearProjectOverviewComposerDrafts(
        environmentID: String,
        projectID: String,
        draftStore: ComposerDraftStore
    ) async throws {
        let trimmedEnv = environmentID.trimmingCharacters(in: .whitespacesAndNewlines)
        let trimmedProject = projectID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedEnv.isEmpty, !trimmedProject.isEmpty else { return }
        let matchingThreads = frames.liveThreads().filter {
            $0.machineID == trimmedEnv && $0.projectID == trimmedProject
        }
        var keysToClear: Set<String> = [
            ComposerDraftStore.key(environmentID: trimmedEnv, threadID: "project:\(trimmedProject)")
        ]
        for thread in matchingThreads {
            keysToClear.insert(ComposerDraftStore.key(environmentID: trimmedEnv, threadID: thread.id))
            keysToClear.insert(ComposerDraftStore.key(environmentID: nil, threadID: thread.id))
            let wireID = Self.unwrapWireThreadID(thread.id)
            if wireID != thread.id {
                keysToClear.insert(ComposerDraftStore.key(environmentID: trimmedEnv, threadID: wireID))
            }
        }
        for key in keysToClear where draftStore.draft(for: key) != nil {
            draftStore.setDraft("", attachments: [], quote: .some(nil), for: key)
        }
        draftStore.flushIfPending()
    }

    private static func parseGoatJsonSetupScript(_ obj: [String: Any]) -> SettingsProjectActionScript? {
        if let setup = obj["setup"] as? [String: Any],
           let command = (setup["command"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
           !command.isEmpty {
            let name = (setup["name"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
            return SettingsProjectActionScript(
                id: "goat-file-setup",
                name: (name?.isEmpty == false) ? name! : "Setup",
                command: command,
                icon: (setup["icon"] as? String) ?? "play",
                runOnWorktreeCreate: true
            )
        }
        if let scripts = obj["scripts"] as? [[String: Any]],
           let firstSetup = scripts.first(where: { ($0["runOnWorktreeCreate"] as? Bool) == true }),
           let command = (firstSetup["command"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
           !command.isEmpty {
            let name = (firstSetup["name"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
            return SettingsProjectActionScript(
                id: (firstSetup["id"] as? String) ?? "goat-file-setup",
                name: (name?.isEmpty == false) ? name! : "Setup",
                command: command,
                icon: (firstSetup["icon"] as? String) ?? "play",
                runOnWorktreeCreate: true,
                runOnSettle: (firstSetup["runOnSettle"] as? Bool) ?? false,
                runAsCheck: (firstSetup["runAsCheck"] as? Bool) ?? false
            )
        }
        return nil
    }
}
