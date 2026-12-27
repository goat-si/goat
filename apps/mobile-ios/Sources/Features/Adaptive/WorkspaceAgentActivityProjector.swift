import Foundation

/// Projects `WorkspaceSnapshot` into `LocalAgentActivityInput` for Live Activity & Apple Watch sync.
public enum WorkspaceAgentActivityProjector {
    public static func makeInput(
        from snapshot: WorkspaceSnapshot,
        liveActivitiesEnabled: Bool?,
        now: Date = Date()
    ) -> LocalAgentActivityInput {
        makeInput(from: snapshot, liveActivitiesEnabled: liveActivitiesEnabled, now: now, card: .none)
    }

    static func makeInput(
        from snapshot: WorkspaceSnapshot,
        liveActivitiesEnabled: Bool?,
        now: Date,
        card: LiveActivityCardContext
    ) -> LocalAgentActivityInput {
        let connectedIDs = snapshot.machines
            .filter { $0.status == .online || $0.status == .degraded }
            .map(\.id)
        var projectTitlesByKey: [String: String] = [:]
        var shells: [LocalActivityShell] = []
        shells.reserveCapacity(snapshot.threads.count)
        for thread in snapshot.threads {
            let rawID = HostScopedThreadID.rawThreadID(from: thread.id)
            let projectTitle = thread.projectTitle?.trimmingCharacters(in: .whitespacesAndNewlines)
            let resolvedProject = (projectTitle?.isEmpty == false) ? projectTitle! : thread.projectName
            projectTitlesByKey["\(thread.machineID)\u{0}\(thread.projectID)"] = resolvedProject
            let runStatus: String? = switch thread.status {
            case .working, .waiting: "running"
            case .failed, .limited: "failed"
            case .approval, .input, .request, .ready: nil
            }
            let updatedAt = thread.updatedAt ?? now
            shells.append(
                LocalActivityShell(
                    environmentID: thread.machineID,
                    id: rawID,
                    projectID: thread.projectID,
                    title: thread.title,
                    archivedAt: thread.isArchived ? updatedAt : nil,
                    sideChatOf: thread.sideChatOfThreadID,
                    hasPendingApprovals: thread.status == .approval,
                    hasPendingUserInput: thread.status == .input,
                    latestRun: runStatus.map { LocalActivityRun(status: $0, completedAt: $0 == "failed" ? updatedAt : nil) },
                    updatedAt: updatedAt
                )
            )
        }
        var feedByEnv: [String: [LocalDecisionFeedItem]] = [:]
        for item in snapshot.inboxItems {
            let entry = LocalDecisionFeedItem(
                status: "open",
                routedTo: item.routedToParent ? "parent" : "person",
                pending: LocalDecisionPending(
                    threadID: HostScopedThreadID.rawThreadID(from: item.threadID),
                    requestID: item.id,
                    hasApproval: item.kind == .approval
                )
            )
            feedByEnv[item.machineID, default: []].append(entry)
        }
        var input = LocalAgentActivityCollector.collect(
            shells: shells,
            connectedEnvironmentIDs: connectedIDs,
            projectTitle: { envID, projectID in projectTitlesByKey["\(envID)\u{0}\(projectID)"] ?? "" },
            decisionFeed: { envID in feedByEnv[envID] ?? [] },
            liveActivitiesEnabled: liveActivitiesEnabled,
            now: now
        )
        for index in input.threads.indices {
            let thread = input.threads[index]
            if thread.hasPendingApprovals {
                input.threads[index].approval = card.approval(
                    in: snapshot.inboxItems, environmentID: thread.environmentID, threadID: thread.threadID
                )
            } else if thread.runStatus == "running" {
                input.threads[index].runID = card.stoppableRunID(environmentID: thread.environmentID, threadID: thread.threadID)
            }
        }
        // P0-2: Gate Watch-approvable refs through the same strict full-text, non-biometric,
        // non-incomplete, single-request policy used by Live Activities.
        input.approvals = input.approvals.map { ref in
            let hides = card.hidesRequests(ref.environmentID)
            if let eligible = WatchApprovalSecurityPolicy.eligibleApproval(
                in: snapshot.inboxItems,
                environmentID: ref.environmentID,
                threadID: ref.threadID,
                showsRequestText: card.showsRequestText,
                hidesRequests: hides
            ), eligible.item.id == ref.requestID {
                return LocalApprovalRef(
                    environmentID: ref.environmentID,
                    threadID: ref.threadID,
                    requestID: ref.requestID,
                    shownText: eligible.approval.text,
                    requiresBiometricApproval: false,
                    isTruncated: false
                )
            }
            let matching = snapshot.inboxItems.first { $0.id == ref.requestID && $0.machineID == ref.environmentID }
            return LocalApprovalRef(
                environmentID: ref.environmentID,
                threadID: ref.threadID,
                requestID: ref.requestID,
                shownText: nil,
                requiresBiometricApproval: matching?.requiresBiometricApproval ?? false,
                isTruncated: matching?.isIncomplete ?? true
            )
        }
        return input
    }

    public static func resolveLiveActivitiesEnabled(
        preferencesStorage: any SettingsPreferenceStorage = UserDefaultsPreferenceStorage(),
        rustPreferences: RustPreferencesStore = .shared,
        isHydrated: Bool = true
    ) -> Bool? {
        guard isHydrated else { return nil }
        let rustEnabled = (try? rustPreferences.snapshot().liveActivitiesEnabled) ?? true
        guard rustEnabled else { return false }
        if let data = preferencesStorage.loadData(),
           let object = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
           let enabled = object["liveActivitiesEnabled"] as? Bool {
            return enabled
        }
        return true
    }
}
