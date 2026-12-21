import Foundation

extension LiveGoatCoreClientFrames {
    func parseThreadCard(
        _ obj: [String: Any],
        environmentID: String,
        defaultEnvName: String,
        projects: [String: LiveProjectRecord]
    ) -> (key: String, entry: CardEntry, lifecycle: LiveThreadCardLifecycleRecord)? {
        guard let rawID = (obj["id"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
              !rawID.isEmpty else {
            return nil
        }
        let remoteMachine = obj["machine"] as? [String: Any]
        let rawRemoteNodeID = (remoteMachine?["nodeId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyFrameValue
        let canonicalPairedEnv = rawRemoteNodeID.flatMap { catalog.transportEnvironmentID(forLocalNodeID: $0) }
        let envID = canonicalPairedEnv ?? rawRemoteNodeID ?? environmentID
        let isDirect = (envID == environmentID)
        let envName = (remoteMachine?["name"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
            .nonEmptyFrameValue ?? defaultEnvName
        let title = (obj["title"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
            .nonEmptyFrameValue ?? "Untitled thread"

        let projectID = (obj["projectId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyFrameValue
        let joinedProject = projectID.flatMap { projects[$0] }
        let workspaceObj = obj["workspace"] as? [String: Any]
        let checkoutObj = obj["checkout"] as? [String: Any]
        let engineObj = obj["engine"] as? [String: Any]
        let cardWorkspaceRoot = (checkoutObj?["mainRoot"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyFrameValue
            ?? (workspaceObj?["root"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyFrameValue
            ?? (obj["effectiveCwd"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyFrameValue
            ?? (engineObj?["cwd"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyFrameValue
        let effectiveCwd = (workspaceObj?["worktreePath"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyFrameValue
            ?? (obj["effectiveCwd"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyFrameValue
            ?? cardWorkspaceRoot
        let currentBranch = (workspaceObj?["branch"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyFrameValue
        let projectTitle = joinedProject?.title
        let projectWorkspaceRoot = joinedProject?.workspaceRoot ?? cardWorkspaceRoot

        let status = Self.resolveThreadListStatus(from: obj)
        let openAsks = (obj["openAsks"] as? Int) ?? 0
        let updatedRaw = (obj["lastActivityAt"] as? String)?.nonEmptyFrameValue ?? (obj["updatedAt"] as? String)
        let parsedUpdatedMs = Self.parseRFC3339Ms(updatedRaw)
        let updatedAt = parsedUpdatedMs.map { Date(timeIntervalSince1970: Double($0) / 1000.0) }
        // RN `threadSort.ts:34-43` (`threadLastPromptAt`):
        // `max(createdAt, latestUserAuthoredMessageAt !== undefined ? latestUserAuthoredMessageAt : latestUserMessageAt)`.
        // NEVER fall back to `lastActivityAt` or `updatedAt`, which background activity and child chatter churn.
        let createdAtMs = Self.parseRFC3339Ms(obj["createdAt"] as? String)
        let hasExplicitUserAuthoredKey = obj.keys.contains("latestUserAuthoredMessageAt")
        let promptedMs: Int64? = hasExplicitUserAuthoredKey
            ? Self.parseRFC3339Ms(obj["latestUserAuthoredMessageAt"] as? String)
            : Self.parseRFC3339Ms(obj["latestUserMessageAt"] as? String)
        let lastPromptAtMs = max(createdAtMs ?? 0, promptedMs ?? 0)
        let lastPromptAt: Date? = lastPromptAtMs > 0
            ? Date(timeIntervalSince1970: Double(lastPromptAtMs) / 1000.0)
            : nil
        let unreadFlag = (obj["unread"] as? Bool) ?? false
        let unreadCount = max(openAsks, unreadFlag ? 1 : 0)

        let kindStr = ((obj["kind"] as? String) ?? "").lowercased()
        // Matches `shellProjection.ts:393` & `card.rs:793`: only `kind == "bot"` marks a bot session.
        let botSession: Bool? = (kindStr == "bot") ? true : nil
        let botWorkKind = (obj["botWorkKind"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyFrameValue
        let parentObj = obj["parent"] as? [String: Any]
        let forkedFromObj = obj["forkedFrom"] as? [String: Any]
        let launchedByObj = obj["launchedBy"] as? [String: Any]
        let launchedBy = (launchedByObj?["kind"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyFrameValue
            ?? (launchedByObj?["threadId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyFrameValue
        let launchedByVia = (launchedByObj?["via"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyFrameValue
        let launchedByEnvironmentID = (launchedByObj?["environmentId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyFrameValue
        let parentThreadID = (parentObj?["threadId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyFrameValue
        let forkedFromThreadID = (forkedFromObj?["threadId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyFrameValue
        let lineageParent = parentThreadID
            ?? forkedFromThreadID
            ?? (launchedByObj?["threadId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyFrameValue
        let lineageRelationship: String? = if let explicit = (parentObj?["relationship"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyFrameValue
            ?? (parentObj?["kind"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyFrameValue {
            explicit
        } else if parentThreadID != nil {
            "subagent"
        } else if forkedFromThreadID != nil {
            "fork"
        } else {
            (launchedByObj?["kind"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyFrameValue
        }
        let sideChatOf = (obj["sideChatOf"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyFrameValue
        let resolvedProvider = threadList.resolveProviderDriver(
            environmentID: envID,
            transportEnvironmentID: environmentID,
            engineObj: engineObj,
            engineRefObj: obj["engineRef"] as? [String: Any]
        )

        let scopedID = HostScopedThreadID.format(environmentID: envID, threadID: rawID)
        let parsedLifecycle = LiveThreadListCatalogStore.parseLifecycleRecord(
            from: obj,
            transportEnvironmentID: environmentID,
            rawThreadID: rawID,
            status: status,
            branch: currentBranch,
            providerInstanceID: resolvedProvider.rawInstanceID,
            updatedAtMs: parsedUpdatedMs ?? 0
        )
        let lifecycleRecord: LiveThreadCardLifecycleRecord = if isDirect && parsedLifecycle.remoteMachineNodeID != nil {
            LiveThreadCardLifecycleRecord(
                transportEnvironmentID: environmentID,
                rawThreadID: parsedLifecycle.rawThreadID,
                appliedSeq: parsedLifecycle.appliedSeq,
                settled: parsedLifecycle.settled,
                snoozedUntil: parsedLifecycle.snoozedUntil,
                snoozedAtMs: parsedLifecycle.snoozedAtMs,
                wokeAt: parsedLifecycle.wokeAt,
                wokeAtMs: parsedLifecycle.wokeAtMs,
                unread: parsedLifecycle.unread,
                openAsks: parsedLifecycle.openAsks,
                isWorking: parsedLifecycle.isWorking,
                isWaiting: parsedLifecycle.isWaiting,
                needsInput: parsedLifecycle.needsInput,
                hasOpenApprovalOrOtherRequest: parsedLifecycle.hasOpenApprovalOrOtherRequest,
                hasChildAttention: parsedLifecycle.hasChildAttention,
                isQueuedOnHost: parsedLifecycle.isQueuedOnHost,
                needsYouAtMs: parsedLifecycle.needsYouAtMs,
                latestFailedAtMs: parsedLifecycle.latestFailedAtMs,
                latestUserMessageAtMs: parsedLifecycle.latestUserMessageAtMs,
                latestRunCompletedAtMs: parsedLifecycle.latestRunCompletedAtMs,
                updatedAtMs: parsedLifecycle.updatedAtMs,
                branch: parsedLifecycle.branch,
                remoteMachineNodeID: nil,
                remoteMachineName: nil,
                autoSettleDisabled: parsedLifecycle.autoSettleDisabled,
                providerInstanceID: parsedLifecycle.providerInstanceID
            )
        } else {
            parsedLifecycle
        }

        let foldMeta = LiveThreadCardFoldMetadata.parse(from: obj, catalog: catalog)
        let latestAnswerExcerpt = (obj["latestAnswerExcerpt"] as? String)?
            .trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyFrameValue
        let pinOrderKey = (obj["pinOrderKey"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyFrameValue
        let summary = ThreadSummary(
            id: scopedID,
            title: title,
            projectName: projectTitle ?? "",
            machineName: envName,
            previewText: latestAnswerExcerpt ?? "",
            runState: status.runState,
            unreadCount: unreadCount,
            isPinned: ((obj["pinnedAt"] as? String)?.nonEmptyFrameValue != nil) || (pinOrderKey != nil),
            isArchived: ((obj["archivedAt"] as? String)?.nonEmptyFrameValue != nil),
            isOwnedAgent: (kindStr != "worker"),
            machineID: envID,
            status: status,
            projectID: projectID ?? "",
            projectTitle: projectTitle,
            projectWorkspaceRoot: projectWorkspaceRoot,
            updatedAt: updatedAt,
            lastPromptAt: lastPromptAt,
            providerID: resolvedProvider.providerID,
            botSession: botSession,
            botWorkKind: botWorkKind,
            launchedBy: launchedBy,
            launchedByVia: launchedByVia,
            launchedByEnvironmentID: foldMeta.launchOrigin?.environmentID ?? launchedByEnvironmentID,
            lineageParentThreadID: lineageParent,
            lineageRelationship: lineageRelationship,
            sideChatOfThreadID: sideChatOf,
            parentThreadID: foldMeta.parentThreadID,
            launchOrigin: foldMeta.launchOrigin,
            organizedParent: foldMeta.organizedParent,
            childCounts: foldMeta.childCounts
        )
        let activeRunStartedAt = Self.parseRFC3339Ms(obj["activeRunStartedAt"] as? String)
            .map { Date(timeIntervalSince1970: Double($0) / 1000.0) }
        let meta = LiveThreadCardMetadata(
            projectID: projectID,
            workspaceRoot: effectiveCwd,
            currentBranch: currentBranch,
            sideChatOfThreadID: sideChatOf,
            latestAnswerExcerpt: latestAnswerExcerpt,
            activeRunStartedAt: activeRunStartedAt,
            engine: LiveThreadEngineConfig.parse(from: obj)
        )
        let appliedSeq = LiveGoatCoreClientProjections.uint64Value(obj["appliedSeq"]) ?? 0
        let activeRunID = (obj["activeRunId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyFrameValue
        return (
            scopedID,
            CardEntry(
                summary: summary,
                updatedMs: parsedUpdatedMs ?? 0,
                appliedSeq: appliedSeq,
                activeRunID: activeRunID,
                metadata: meta,
                isDirect: isDirect,
                transportEnvironmentID: environmentID,
                pinOrderKey: pinOrderKey
            ),
            lifecycleRecord
        )
    }

    /// Resolves `LiveThreadCardMetadata` for direct and hub-relayed remote fleet peer threads across
    /// both transport-bucket (`cardsByEnv[transportEnv]`) and logical-scoped (`<peerNode>::<raw>`) keys.
    func threadCardMetadata(
        environmentID: String,
        rawThreadID: String,
        remoteMachineNodeID: String? = nil
    ) -> LiveThreadCardMetadata? {
        let trimmedEnv = environmentID.trimmingCharacters(in: .whitespacesAndNewlines)
        let trimmedRaw = rawThreadID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedRaw.isEmpty else { return nil }

        let parsedScoped = HostScopedThreadID.parse(trimmedRaw)
        let innerThread = parsedScoped?.threadID ?? trimmedRaw
        let parsedRemote = LiveGoatCoreClient.parseRemoteThreadID(innerThread)
        let pureRaw = parsedRemote?.rawThreadID ?? innerThread

        let parsedEnvKey = TerminalLauncherLogic.parseRemoteMachineKey(trimmedEnv)
        let transportEnv = parsedEnvKey?.environmentId ?? trimmedEnv
        let explicitRemote = remoteMachineNodeID?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyFrameValue
        let logicalEnv = explicitRemote
            ?? parsedRemote?.nodeID
            ?? parsedEnvKey?.nodeId
            ?? parsedScoped?.environmentID
            ?? transportEnv

        let canonicalLogical = catalog.transportEnvironmentID(forLocalNodeID: logicalEnv) ?? logicalEnv
        let canonicalTransport = catalog.transportEnvironmentID(forLocalNodeID: transportEnv) ?? transportEnv
        let logicalScoped = HostScopedThreadID.format(environmentID: canonicalLogical, threadID: pureRaw)
        let rawLogicalScoped = (logicalEnv != canonicalLogical)
            ? HostScopedThreadID.format(environmentID: logicalEnv, threadID: pureRaw)
            : nil

        return lock.withLock {
            if let direct = cardsByEnv[canonicalLogical]?[logicalScoped], direct.isDirect {
                return direct.metadata
            }
            var best: CardEntry?
            for envCards in cardsByEnv.values {
                if let candidate = envCards[logicalScoped] {
                    if let current = best {
                        if Self.shouldPreferCard(candidate, over: current) { best = candidate }
                    } else {
                        best = candidate
                    }
                }
                if let rawLogicalScoped, let candidate = envCards[rawLogicalScoped] {
                    if let current = best {
                        if Self.shouldPreferCard(candidate, over: current) { best = candidate }
                    } else {
                        best = candidate
                    }
                }
            }
            if let best { return best.metadata }

            // Fallback ONLY when caller supplied a transport environment and bare raw thread ID
            // without targeting a specific peer (`remoteMachineNodeID`, `goat2-remote:`,
            // `goat2-fleet-remote:`, or scoped `<peer>::<raw>`). Fail closed if multiple peers match.
            guard explicitRemote == nil, parsedRemote == nil, parsedEnvKey == nil, parsedScoped == nil else {
                return nil
            }
            let candidateBuckets = canonicalTransport == transportEnv
                ? [transportEnv]
                : [transportEnv, canonicalTransport]
            var matchedMachines = Set<String>()
            for bucket in candidateBuckets {
                guard let envCards = cardsByEnv[bucket] else { continue }
                for (scopedKey, candidate) in envCards where HostScopedThreadID.rawThreadID(from: scopedKey) == pureRaw {
                    let owner = candidate.summary.machineID.isEmpty ? bucket : candidate.summary.machineID
                    matchedMachines.insert(owner)
                    if matchedMachines.count > 1 { return nil }
                    if let current = best {
                        if Self.shouldPreferCard(candidate, over: current) { best = candidate }
                    } else {
                        best = candidate
                    }
                }
            }
            return best?.metadata
        }
    }

    /// Rejects raw UUID project IDs (RN `projectFolderLabel` in `contracts-rs/src/folderPlacement.ts:55-77`).
    static func looksLikeUUID(_ value: String) -> Bool {
        UUID(uuidString: value) != nil
    }

    static func parseRFC3339Ms(_ raw: String?) -> Int64? {
        RFC3339FastParser.parseEpochMs(raw)
    }

    static func formatRFC3339UTC(_ date: Date) -> String {
        RFC3339FastParser.formatUTC(date)
    }

    static func currentRFC3339UTC() -> String {
        RFC3339FastParser.formatUTC(Date())
    }
}


extension String {
    var nonEmptyFrameValue: String? { isEmpty ? nil : self }
}
