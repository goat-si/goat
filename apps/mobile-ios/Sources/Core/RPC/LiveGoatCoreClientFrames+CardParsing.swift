import Foundation

extension LiveGoatCoreClientFrames {
    private static func cleanStr(_ raw: Any?) -> String? {
        (raw as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyFrameValue
    }

    /// Parses a wire `ThreadCard` JSON string via R-19B Rust FFI (`remoteCatalogParseCardMetadataJson`).
    static func parseCardMetadataJSON(
        _ cardJSON: String, fallbackNodeID: String? = nil, transportEnvironmentID: String? = nil,
        cardSeq: UInt64 = 0, updatedAtMs: Int64 = 0, machineNames: [String: String] = [:]
    ) -> MobileWireResolvedCardMetadata? {
        try? MobileWireRoutingBridge.parseCardMetadataJSON(
            cardJSON, fallbackNodeID: fallbackNodeID, transportEnvironmentID: transportEnvironmentID,
            cardSeq: cardSeq, updatedAtMs: updatedAtMs, machineNames: machineNames
        )
    }

    func parseThreadCard(
        _ obj: [String: Any], environmentID: String, defaultEnvName: String, projects: [String: LiveProjectRecord]
    ) -> (key: String, entry: CardEntry, lifecycle: LiveThreadCardLifecycleRecord)? {
        guard let rawID = Self.cleanStr(obj["id"]) else { return nil }
        let remoteMachine = obj["machine"] as? [String: Any]
        let rawRemoteNodeID = Self.cleanStr(remoteMachine?["nodeId"])
        let envID = rawRemoteNodeID.flatMap { catalog.transportEnvironmentID(forLocalNodeID: $0) } ?? rawRemoteNodeID ?? environmentID
        let isDirect = (envID == environmentID)
        let envName = Self.cleanStr(remoteMachine?["name"]) ?? defaultEnvName
        let title = Self.cleanStr(obj["title"]) ?? "Untitled thread"

        let projectID = Self.cleanStr(obj["projectId"])
        let joinedProject = projectID.flatMap { projects[$0] }
        let wsObj = obj["workspace"] as? [String: Any], checkoutObj = obj["checkout"] as? [String: Any], engineObj = obj["engine"] as? [String: Any]
        let cardWsRoot = Self.cleanStr(checkoutObj?["mainRoot"]) ?? Self.cleanStr(wsObj?["root"]) ?? Self.cleanStr(obj["effectiveCwd"]) ?? Self.cleanStr(engineObj?["cwd"])
        let effectiveCwd = Self.cleanStr(wsObj?["worktreePath"]) ?? Self.cleanStr(obj["effectiveCwd"]) ?? cardWsRoot
        let currentBranch = Self.cleanStr(wsObj?["branch"])

        let status = Self.resolveThreadListStatus(from: obj)
        let openAsks = (obj["openAsks"] as? Int) ?? 0
        let parsedUpdatedMs = Self.parseRFC3339Ms(Self.cleanStr(obj["lastActivityAt"]) ?? (obj["updatedAt"] as? String))
        let updatedAt = parsedUpdatedMs.map { Date(timeIntervalSince1970: Double($0) / 1000.0) }
        // RN `threadLastPromptAt`: max(createdAt, latestUserAuthoredMessageAt ?? latestUserMessageAt).
        let createdAtMs = Self.parseRFC3339Ms(obj["createdAt"] as? String)
        let promptedMs = obj.keys.contains("latestUserAuthoredMessageAt")
            ? Self.parseRFC3339Ms(obj["latestUserAuthoredMessageAt"] as? String)
            : Self.parseRFC3339Ms(obj["latestUserMessageAt"] as? String)
        let lastPromptAtMs = max(createdAtMs ?? 0, promptedMs ?? 0)
        let lastPromptAt = lastPromptAtMs > 0 ? Date(timeIntervalSince1970: Double(lastPromptAtMs) / 1000.0) : nil
        let kindStr = ((obj["kind"] as? String) ?? "").lowercased()
        let rawExcerpt = Self.cleanStr(obj["latestAnswerExcerpt"])
        let silent = kindStr == "bot" && rawExcerpt.map(GoatBotPageProjection.isPlaceholder) == true
        let unreadCount = max(openAsks, !silent && obj["unread"] as? Bool == true ? 1 : 0)
        let parentObj = obj["parent"] as? [String: Any], forkedObj = obj["forkedFrom"] as? [String: Any], launchedObj = obj["launchedBy"] as? [String: Any]
        let parentTID = Self.cleanStr(parentObj?["threadId"]), forkedTID = Self.cleanStr(forkedObj?["threadId"])
        let lineageParent = parentTID ?? forkedTID ?? Self.cleanStr(launchedObj?["threadId"])
        let lineageRel: String? = Self.cleanStr(parentObj?["relationship"]) ?? Self.cleanStr(parentObj?["kind"])
            ?? (parentTID != nil ? "subagent" : (forkedTID != nil ? "fork" : Self.cleanStr(launchedObj?["kind"])))
        let sideChatOf = Self.cleanStr(obj["sideChatOf"])
        let resolvedProvider = threadList.resolveProviderDriver(
            environmentID: envID, transportEnvironmentID: environmentID, engineObj: engineObj, engineRefObj: obj["engineRef"] as? [String: Any]
        )

        let mappedDriver = resolvedProvider.rawInstanceID.flatMap {
            threadList.mappedDriver(forInstanceID: $0, environmentID: envID, transportEnvironmentID: environmentID)
        }
        let scopedID = HostScopedThreadID.format(environmentID: envID, threadID: rawID)
        let parsedLife = LiveThreadListCatalogStore.parseLifecycleRecord(
            from: obj, transportEnvironmentID: environmentID, rawThreadID: rawID, status: status,
            branch: currentBranch, providerInstanceID: resolvedProvider.rawInstanceID, updatedAtMs: parsedUpdatedMs ?? 0,
            resolvedDriver: mappedDriver
        )
        let lifecycle: LiveThreadCardLifecycleRecord = (isDirect && parsedLife.remoteMachineNodeID != nil)
            ? LiveThreadCardLifecycleRecord(
                transportEnvironmentID: environmentID, rawThreadID: parsedLife.rawThreadID, appliedSeq: parsedLife.appliedSeq,
                settled: parsedLife.settled, snoozedUntil: parsedLife.snoozedUntil, snoozedAtMs: parsedLife.snoozedAtMs,
                wokeAt: parsedLife.wokeAt, wokeAtMs: parsedLife.wokeAtMs, unread: parsedLife.unread, openAsks: parsedLife.openAsks,
                isWorking: parsedLife.isWorking, isWaiting: parsedLife.isWaiting, needsInput: parsedLife.needsInput,
                hasOpenApprovalOrOtherRequest: parsedLife.hasOpenApprovalOrOtherRequest, hasChildAttention: parsedLife.hasChildAttention,
                isQueuedOnHost: parsedLife.isQueuedOnHost, needsYouAtMs: parsedLife.needsYouAtMs, latestFailedAtMs: parsedLife.latestFailedAtMs,
                latestUserMessageAtMs: parsedLife.latestUserMessageAtMs, latestRunCompletedAtMs: parsedLife.latestRunCompletedAtMs,
                updatedAtMs: parsedLife.updatedAtMs, branch: parsedLife.branch, remoteMachineNodeID: nil, remoteMachineName: nil,
                autoSettleDisabled: parsedLife.autoSettleDisabled, providerInstanceID: parsedLife.providerInstanceID,
                hasActiveRun: parsedLife.hasActiveRun, activeRunID: parsedLife.activeRunID, isKeptActive: parsedLife.isKeptActive,
                autoReviewExplicit: parsedLife.autoReviewExplicit, runtimeMode: parsedLife.runtimeMode,
                engineRefDriver: parsedLife.engineRefDriver, isFenced: parsedLife.isFenced,
                autoReviewActive: parsedLife.autoReviewActive
            )
            : parsedLife

        let foldMeta = LiveThreadCardFoldMetadata.parse(from: obj, catalog: catalog)
        let excerpt = silent ? nil : rawExcerpt, pinKey = Self.cleanStr(obj["pinOrderKey"])
        var summary = ThreadSummary(
            id: scopedID, title: title, projectName: joinedProject?.title ?? "", machineName: envName,
            previewText: excerpt ?? "", runState: status.runState, unreadCount: unreadCount,
            isPinned: (Self.cleanStr(obj["pinnedAt"]) != nil) || (pinKey != nil), isArchived: Self.cleanStr(obj["archivedAt"]) != nil,
            isOwnedAgent: (kindStr != "worker"), machineID: envID, status: status, projectID: projectID ?? "",
            projectTitle: joinedProject?.title, projectWorkspaceRoot: joinedProject?.workspaceRoot ?? cardWsRoot,
            updatedAt: updatedAt, lastPromptAt: lastPromptAt, providerID: resolvedProvider.providerID,
            botSession: (kindStr == "bot") ? true : nil, botID: (kindStr == "bot") ? Self.cleanStr(obj["botId"]) : nil,
            botWorkKind: Self.cleanStr(obj["botWorkKind"]),
            launchedBy: Self.cleanStr(launchedObj?["kind"]) ?? Self.cleanStr(launchedObj?["threadId"]),
            launchedByVia: Self.cleanStr(launchedObj?["via"]),
            launchedByEnvironmentID: foldMeta.launchOrigin?.environmentID ?? Self.cleanStr(launchedObj?["environmentId"]),
            lineageParentThreadID: lineageParent, lineageRelationship: lineageRel, sideChatOfThreadID: sideChatOf,
            parentThreadID: foldMeta.parentThreadID, launchOrigin: foldMeta.launchOrigin,
            organizedParent: foldMeta.organizedParent, childCounts: foldMeta.childCounts,
            externalJob: Self.cleanStr(obj["externalJobId"]).map { ExternalJobRef(environmentID: environmentID, jobID: $0) },
            cardSequence: LiveGoatCoreClientProjections.uint64Value(obj["appliedSeq"]) ?? 0,
            titleSource: Self.cleanStr(obj["titleSource"])
        )
        summary.lastActivityAt = silent || Self.cleanStr(obj["lastActivityAt"]) == nil ? nil : updatedAt
        summary.cardUpdatedAt = Self.parseRFC3339Ms(obj["updatedAt"] as? String).map { Date(timeIntervalSince1970: Double($0) / 1000.0) }
        summary.createdAt = createdAtMs.map { Date(timeIntervalSince1970: Double($0) / 1000.0) }
        summary.place = ThreadPlace(card: obj)
        summary.codexSessionID = CodexThreadLink.sessionID(ofEngine: obj["engineRef"] as? [String: Any])
        summary.worksInWorktree = Self.cleanStr(wsObj?["worktreePath"]) != nil || (Self.cleanStr(wsObj?["mode"]).map { $0 != "local" } ?? false)
        summary.isBusyOnHost = openAsks > 0 || Self.cleanStr(obj["activeRunId"]) != nil
            || ["queued", "running", "needs_you"].contains(Self.cleanStr(obj["status"])?.lowercased() ?? "")
        let meta = LiveThreadCardMetadata(
            projectID: projectID, workspaceRoot: effectiveCwd, currentBranch: currentBranch, sideChatOfThreadID: sideChatOf,
            latestAnswerExcerpt: excerpt,
            activeRunStartedAt: Self.parseRFC3339Ms(obj["activeRunStartedAt"] as? String).map { Date(timeIntervalSince1970: Double($0) / 1000.0) },
            engine: LiveThreadEngineConfig.parse(from: obj),
            face: BotFaceFacts.Conversation(
                card: obj, createdAt: createdAtMs, userMessageAt: parsedLife.latestUserMessageAtMs,
                completedAt: parsedLife.latestRunCompletedAtMs, updatedAt: parsedUpdatedMs
            ),
            workerOf: Set([parentTID, Self.cleanStr(launchedObj?["threadId"])].compactMap { $0 }).subtracting([rawID]).sorted()
        )
        return (
            scopedID,
            CardEntry(
                summary: summary, updatedMs: parsedUpdatedMs ?? 0, appliedSeq: summary.cardSequence,
                activeRunID: Self.cleanStr(obj["activeRunId"]), metadata: meta, isDirect: isDirect,
                transportEnvironmentID: environmentID, pinOrderKey: pinKey
            ),
            lifecycle
        )
    }

    /// Resolves `LiveThreadCardMetadata` for direct and hub-relayed remote fleet peer threads across
    /// both transport-bucket and logical-scoped keys (using R-19A/B `wireParseRemoteThreadId` normalization).
    func threadCardMetadata(environmentID: String, rawThreadID: String, remoteMachineNodeID: String? = nil) -> LiveThreadCardMetadata? {
        let trimmedEnv = environmentID.trimmingCharacters(in: .whitespacesAndNewlines)
        let trimmedRaw = rawThreadID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedRaw.isEmpty else { return nil }

        let parsedScoped = HostScopedThreadID.parse(trimmedRaw)
        let inner = parsedScoped?.threadID ?? trimmedRaw
        let parsedRemote = MobileWireRoutingBridge.parseRemoteThreadID(inner) ?? LiveGoatCoreClient.parseRemoteThreadID(inner)
        let pureRaw = parsedRemote?.rawThreadID ?? inner

        let parsedEnvKey = TerminalLauncherLogic.parseRemoteMachineKey(trimmedEnv)
        let transportEnv = parsedEnvKey?.environmentId ?? trimmedEnv
        let explicitRemote = remoteMachineNodeID?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyFrameValue
        let logicalEnv = explicitRemote ?? parsedRemote?.nodeID ?? parsedEnvKey?.nodeId ?? parsedScoped?.environmentID ?? transportEnv

        let canonicalLogical = catalog.transportEnvironmentID(forLocalNodeID: logicalEnv) ?? logicalEnv
        let canonicalTransport = catalog.transportEnvironmentID(forLocalNodeID: transportEnv) ?? transportEnv
        let logicalScoped = HostScopedThreadID.format(environmentID: canonicalLogical, threadID: pureRaw)
        let rawLogicalScoped = (logicalEnv != canonicalLogical) ? HostScopedThreadID.format(environmentID: logicalEnv, threadID: pureRaw) : nil

        return lock.withLock {
            if let direct = cardsByEnv[canonicalLogical]?[logicalScoped], direct.isDirect { return direct.metadata }
            var best: CardEntry?
            let consider: (CardEntry) -> Void = { cand in
                if let curr = best { if Self.shouldPreferCard(cand, over: curr) { best = cand } } else { best = cand }
            }
            for envCards in cardsByEnv.values {
                if let c = envCards[logicalScoped] { consider(c) }
                if let rawKey = rawLogicalScoped, let c = envCards[rawKey] { consider(c) }
            }
            if let best { return best.metadata }

            guard explicitRemote == nil, parsedRemote == nil, parsedEnvKey == nil, parsedScoped == nil else { return nil }
            let buckets = canonicalTransport == transportEnv ? [transportEnv] : [transportEnv, canonicalTransport]
            var matchedMachines = Set<String>()
            for bucket in buckets {
                guard let envCards = cardsByEnv[bucket] else { continue }
                for (scopedKey, cand) in envCards where HostScopedThreadID.rawThreadID(from: scopedKey) == pureRaw {
                    matchedMachines.insert(cand.summary.machineID.isEmpty ? bucket : cand.summary.machineID)
                    if matchedMachines.count > 1 { return nil }
                    consider(cand)
                }
            }
            return best?.metadata
        }
    }

    static func looksLikeUUID(_ value: String) -> Bool { UUID(uuidString: value) != nil }
    static func parseRFC3339Ms(_ raw: String?) -> Int64? { RFC3339FastParser.parseEpochMs(raw) }
    static func formatRFC3339UTC(_ date: Date) -> String { RFC3339FastParser.formatUTC(date) }
    static func currentRFC3339UTC() -> String { RFC3339FastParser.formatUTC(Date()) }
}

extension String {
    var nonEmptyFrameValue: String? { isEmpty ? nil : self }
}
