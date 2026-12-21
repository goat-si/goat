import Foundation

extension LiveGoatCoreClient: ThreadHistoryPaginationClient {
    public var supportsThreadHistoryPagination: Bool { true }

    struct ReadPageTarget {
        let transportEnvironmentID: String
        let logicalEnvironmentID: String
        let wireThreadID: String
        let cacheScopedID: String
        let remoteMachineNodeID: String?
        let remoteMachineName: String?
        let remoteMachineWire: [String: Any]?
    }

    func resolvedAvailableModels(transportEnvID: String, remoteMachineNodeID: String?) -> [ComposerModelOption] {
        let catalogByEnv = frames.catalog.liveModelsByEnvironment()
        if let remoteNode = remoteMachineNodeID?.trimmingCharacters(in: .whitespacesAndNewlines),
           !remoteNode.isEmpty {
            let canonicalRemote = frames.catalog.transportEnvironmentID(forLocalNodeID: remoteNode) ?? remoteNode
            if let remoteModels = catalogByEnv[remoteNode]?.models, !remoteModels.isEmpty {
                return remoteModels
            }
            if canonicalRemote != remoteNode,
               let mappedModels = catalogByEnv[canonicalRemote]?.models, !mappedModels.isEmpty {
                return mappedModels
            }
            // For a genuinely remote peer whose catalog has not arrived yet, never leak Hub's
            // provider instance IDs or option descriptors onto the remote thread.
            if canonicalRemote != transportEnvID {
                return []
            }
        }
        return catalogByEnv[transportEnvID]?.models ?? []
    }

    /// Resolves `read_page` routing for both local threads and fleet-relayed `goat2-remote:<node>:<id>` threads
    /// matching Rust `ClientFrame::ReadPage` (`crates/goat2-host-ws/src/ws/connection/dispatch.rs:145-152`).
    /// Canonicalizes `cacheScopedID` as `<logicalOwner>::<wireThreadID>` across all callers so
    /// `loadThreadDetail` and `updateComposerConfiguration` always hit the exact same cache key.
    func resolveReadPageTarget(threadID: String, machineID: String?) throws -> ReadPageTarget {
        let scopedEnvFromThread = HostScopedThreadID.environmentID(from: threadID)
        let explicitEnv = scopedEnvFromThread ?? machineID
        let envID = try resolveEnvironmentID(explicit: explicitEnv)
        let rawThreadID = HostScopedThreadID.rawThreadID(from: threadID)
        let scoped = HostScopedThreadID.format(environmentID: envID, threadID: rawThreadID)
        let connectedSet = lock.withLock { Set(socketIDByEnv.keys.filter { !revokedEnvIDs.contains($0) }) }

        if let remote = Self.parseRemoteThreadPrefix(rawThreadID) {
            let remoteScoped = HostScopedThreadID.format(environmentID: remote.nodeID, threadID: remote.rawThreadID)
            let rec = frames.threadList.lifecycleRecord(forScopedID: remoteScoped)
            let peer = frames.catalog.fleetPeer(nodeID: remote.nodeID, connectedTransports: connectedSet)
            let transportEnv = rec?.transportEnvironmentID ?? peer?.transportEnvironmentID ?? envID
            let canonicalLogical = frames.catalog.transportEnvironmentID(forLocalNodeID: remote.nodeID) ?? remote.nodeID
            let knownName = rec?.remoteMachineName
                ?? peer?.label
                ?? lock.withLock {
                    pairedMachines[canonicalLogical]?.displayName
                        ?? pairedMachines.values.first(where: { $0.nodeID == remote.nodeID })?.displayName
                }
            let name = Self.sanitizedReadPageMachineName(knownName ?? remote.nodeID, fallback: remote.nodeID)
            return ReadPageTarget(
                transportEnvironmentID: transportEnv,
                logicalEnvironmentID: canonicalLogical,
                wireThreadID: remote.rawThreadID,
                cacheScopedID: HostScopedThreadID.format(environmentID: canonicalLogical, threadID: remote.rawThreadID),
                remoteMachineNodeID: remote.nodeID,
                remoteMachineName: name,
                remoteMachineWire: ["nodeId": remote.nodeID, "name": name]
            )
        }

        if let rec = frames.threadList.lifecycleRecord(forScopedID: scoped)
            ?? frames.threadList.lifecycleRecord(forScopedID: threadID),
           let remoteNode = rec.remoteMachineNodeID
        {
<<<<<<< HEAD
            let fallbackPeerLabel = frames.catalog.fleetPeer(nodeID: remoteNode, connectedTransports: connectedSet)?.label
            let name = Self.sanitizedReadPageMachineName(rec.remoteMachineName ?? fallbackPeerLabel ?? remoteNode, fallback: remoteNode)
||||||| parent of bca389bfcfb (fix(mobile-ios): address all 12 C-Gate R1 findings for model switch & resend card)
            let name = Self.sanitizedReadPageMachineName(rec.remoteMachineName ?? remoteNode, fallback: remoteNode)
=======
            let name = Self.sanitizedReadPageMachineName(rec.remoteMachineName ?? remoteNode, fallback: remoteNode)
            let canonicalOwner = frames.catalog.transportEnvironmentID(forLocalNodeID: remoteNode) ?? remoteNode
>>>>>>> bca389bfcfb (fix(mobile-ios): address all 12 C-Gate R1 findings for model switch & resend card)
            return ReadPageTarget(
                transportEnvironmentID: rec.transportEnvironmentID,
                logicalEnvironmentID: remoteNode,
                wireThreadID: rec.rawThreadID,
<<<<<<< HEAD
                cacheScopedID: HostScopedThreadID.format(environmentID: remoteNode, threadID: rec.rawThreadID),
                remoteMachineNodeID: remoteNode,
                remoteMachineName: name,
||||||| parent of bca389bfcfb (fix(mobile-ios): address all 12 C-Gate R1 findings for model switch & resend card)
                cacheScopedID: scoped,
=======
                cacheScopedID: HostScopedThreadID.format(environmentID: canonicalOwner, threadID: rec.rawThreadID),
>>>>>>> bca389bfcfb (fix(mobile-ios): address all 12 C-Gate R1 findings for model switch & resend card)
                remoteMachineWire: ["nodeId": remoteNode, "name": name]
            )
        }

<<<<<<< HEAD
        let (isDirectlyPaired, isDirectlyConnected) = lock.withLock {
            (pairedMachines[envID] != nil, socketIDByEnv[envID] != nil && !revokedEnvIDs.contains(envID))
||||||| parent of bca389bfcfb (fix(mobile-ios): address all 12 C-Gate R1 findings for model switch & resend card)
        if let remote = Self.parseRemoteThreadPrefix(rawThreadID) {
            let knownName = lock.withLock {
                pairedMachines.values.first(where: { $0.nodeID == remote.nodeID })?.displayName
            } ?? frames.catalog.fleetPeer(nodeID: remote.nodeID)?.label
            let name = Self.sanitizedReadPageMachineName(knownName ?? remote.nodeID, fallback: remote.nodeID)
            return ReadPageTarget(
                transportEnvironmentID: envID,
                wireThreadID: remote.rawThreadID,
                cacheScopedID: scoped,
                remoteMachineWire: ["nodeId": remote.nodeID, "name": name]
            )
=======
        if let remote = Self.parseRemoteThreadPrefix(rawThreadID) {
            let knownName = lock.withLock {
                pairedMachines.values.first(where: { $0.nodeID == remote.nodeID })?.displayName
            } ?? frames.catalog.fleetPeer(nodeID: remote.nodeID)?.label
            let name = Self.sanitizedReadPageMachineName(knownName ?? remote.nodeID, fallback: remote.nodeID)
            let canonicalOwner = frames.catalog.transportEnvironmentID(forLocalNodeID: remote.nodeID) ?? remote.nodeID
            return ReadPageTarget(
                transportEnvironmentID: envID,
                wireThreadID: remote.rawThreadID,
                cacheScopedID: HostScopedThreadID.format(environmentID: canonicalOwner, threadID: remote.rawThreadID),
                remoteMachineWire: ["nodeId": remote.nodeID, "name": name]
            )
>>>>>>> bca389bfcfb (fix(mobile-ios): address all 12 C-Gate R1 findings for model switch & resend card)
        }
        if let peer = frames.catalog.fleetPeer(nodeID: envID, connectedTransports: connectedSet),
           !isDirectlyPaired || (!isDirectlyConnected && peer.transportEnvironmentID != envID && connectedSet.contains(peer.transportEnvironmentID) && peer.isEnabled && peer.isOnline) {
            let name = Self.sanitizedReadPageMachineName(peer.label, fallback: peer.nodeID)
            return ReadPageTarget(
                transportEnvironmentID: peer.transportEnvironmentID,
                logicalEnvironmentID: peer.nodeID,
                wireThreadID: rawThreadID,
                cacheScopedID: HostScopedThreadID.format(environmentID: peer.nodeID, threadID: rawThreadID),
<<<<<<< HEAD
                remoteMachineNodeID: peer.nodeID,
                remoteMachineName: name,
||||||| parent of bca389bfcfb (fix(mobile-ios): address all 12 C-Gate R1 findings for model switch & resend card)
                cacheScopedID: scoped,
=======
>>>>>>> bca389bfcfb (fix(mobile-ios): address all 12 C-Gate R1 findings for model switch & resend card)
                remoteMachineWire: ["nodeId": peer.nodeID, "name": name]
            )
        }

        return ReadPageTarget(
            transportEnvironmentID: envID,
            logicalEnvironmentID: envID,
            wireThreadID: rawThreadID,
<<<<<<< HEAD
            cacheScopedID: scoped,
            remoteMachineNodeID: nil,
            remoteMachineName: nil,
||||||| parent of bca389bfcfb (fix(mobile-ios): address all 12 C-Gate R1 findings for model switch & resend card)
            cacheScopedID: scoped,
=======
            cacheScopedID: HostScopedThreadID.format(environmentID: envID, threadID: rawThreadID),
>>>>>>> bca389bfcfb (fix(mobile-ios): address all 12 C-Gate R1 findings for model switch & resend card)
            remoteMachineWire: nil
        )
    }

    func buildReadPageParamsJSON(
        target: ReadPageTarget,
        before: UInt64,
        limit: Int,
        includeInherited: Bool = false,
        inheritedCursor: [String: Any]? = nil
    ) -> String {
        var params: [String: Any] = [
            "threadId": target.wireThreadID,
            "before": before,
            "limit": limit,
        ]
        if let machine = target.remoteMachineWire {
            params["machine"] = machine
        }
        if includeInherited || inheritedCursor != nil {
            params["includeInherited"] = true
        }
        if let inheritedCursor {
            params["inheritedCursor"] = inheritedCursor
        }
        return LiveGoatCoreClientProjections.encodeJSON(params)
    }

    static func parseRemoteThreadPrefix(_ value: String) -> (nodeID: String, rawThreadID: String)? {
        guard value.hasPrefix("goat2-remote:") else { return nil }
        let rest = value.dropFirst("goat2-remote:".count)
        guard let colon = rest.firstIndex(of: ":") else { return nil }
        let rawNode = String(rest[..<colon])
        let nodeID = (rawNode.removingPercentEncoding ?? rawNode).trimmingCharacters(in: .whitespacesAndNewlines)
        let inner = String(rest[rest.index(after: colon)...]).trimmingCharacters(in: .whitespacesAndNewlines)
        guard !nodeID.isEmpty, !inner.isEmpty else { return nil }
        return (nodeID, inner)
    }

    private static func sanitizedReadPageMachineName(_ candidate: String, fallback: String) -> String {
        let trimmed = candidate.trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.isEmpty ? fallback : trimmed
    }

    public func threadBaselineScopeKey(environmentID: String, threadID: String) -> String {
        if let cache = bridge as? any NativeThreadBaselineCacheBridge {
            return cache.threadBaselineScopeKey(environmentID: environmentID, threadID: threadID)
        }
        return "\(environmentID):\(threadID)"
    }

    public func loadPersistedThreadBaseline(
        environmentID: String,
        threadID: String
    ) throws -> NativeThreadBaselineRecord? {
        guard let cache = bridge as? any NativeThreadBaselineCacheBridge else {
            return nil
        }
        return try cache.loadThreadBaseline(environmentID: environmentID, threadID: threadID)
    }

    public func savePersistedThreadBaseline(
        environmentID: String,
        threadID: String,
        seq: UInt64,
        payloadJSON: String,
        essential: Bool = false
    ) throws {
        guard let cache = bridge as? any NativeThreadBaselineCacheBridge else {
            return
        }
        try cache.saveThreadBaseline(
            environmentID: environmentID,
            threadID: threadID,
            seq: seq,
            payloadJSON: payloadJSON,
            essential: essential
        )
    }

    public func removePersistedThreadBaseline(environmentID: String, threadID: String) throws {
        guard let cache = bridge as? any NativeThreadBaselineCacheBridge else {
            return
        }
        try cache.removeThreadBaseline(environmentID: environmentID, threadID: threadID)
    }

    private static let baselinePersistQueue = DispatchQueue(
        label: "si.goat.native.conversation-cache.baseline-persist",
        qos: .utility
    )

    private static func isValidBaselineEnvironmentID(_ value: String) -> Bool {
        !value.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            && !value.contains("\0")
            && !value.contains(":")
    }

    private static func isValidBaselineThreadID(_ value: String) -> Bool {
        !value.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty && !value.contains("\0")
    }

    func mergeLatestPageParsedWithHistoryCache(
        scoped: String,
        pageJSON: String?
    ) -> ThreadParsedPage {
        let envID = HostScopedThreadID.environmentID(from: scoped)
        let rawThreadID = HostScopedThreadID.rawThreadID(from: scoped)
        let hasValidScope = envID.map(Self.isValidBaselineEnvironmentID) == true
            && Self.isValidBaselineThreadID(rawThreadID)

        if let pageJSON, !pageJSON.isEmpty {
            let parsed = historyPages.mergeLatestPageParsed(
                scopedThreadID: scoped,
                pageJSON: pageJSON
            )
            if parsed.lines.isEmpty && parsed.inheritedSegments.isEmpty && parsed.inheritedNextCursor == nil {
                // Online empty page (e.g., after clear_session) must evict stale in-memory & persisted baselines.
                if pageJSON.trimmingCharacters(in: .whitespacesAndNewlines).hasPrefix("{") {
                    historyPages.clearThread(scoped)
                    if hasValidScope, let envID {
                        try? removePersistedThreadBaseline(environmentID: envID, threadID: rawThreadID)
                    }
                }
                return parsed
            }
            if hasValidScope, let envID, !parsed.lines.isEmpty {
                let seq = parsed.newestSeq ?? 0
                let byteCount = pageJSON.utf8.count
                if historyPages.shouldPersistBaseline(scopedThreadID: scoped, seq: seq, byteCount: byteCount) {
                    let persistWork: @Sendable () -> Void = { [weak self] in
                        guard let self else { return }
                        do {
                            try self.savePersistedThreadBaseline(
                                environmentID: envID,
                                threadID: rawThreadID,
                                seq: seq,
                                payloadJSON: pageJSON,
                                essential: false
                            )
                            self.historyPages.recordPersistedBaseline(
                                scopedThreadID: scoped,
                                seq: seq,
                                byteCount: byteCount
                            )
                        } catch {
                            GoatCoreLog.warning("ConversationCache.saveThreadBaseline skipped for \(scoped): \(error)")
                        }
                    }
                    if Thread.isMainThread {
                        Self.baselinePersistQueue.async(execute: persistWork)
                    } else {
                        persistWork()
                    }
                }
            }
            return parsed
        }

        if let envID {
            let isRevoked = lock.withLock { revokedEnvIDs.contains(envID) }
                || ((try? isNotesEnvironmentRevoked(environmentID: envID)) == true)
            if isRevoked {
                historyPages.clearEnvironment(envID)
                return .empty
            }
        }

        if let cached = historyPages.cachedParsedPage(scopedThreadID: scoped),
           !cached.lines.isEmpty || !cached.inheritedSegments.isEmpty
        {
            return cached
        }

        if hasValidScope, let envID {
            do {
                if let persisted = try loadPersistedThreadBaseline(environmentID: envID, threadID: rawThreadID),
                   !persisted.payloadJSON.isEmpty
                {
                    return historyPages.mergeLatestPageParsed(
                        scopedThreadID: scoped,
                        pageJSON: persisted.payloadJSON
                    )
                }
            } catch {
                GoatCoreLog.warning("ConversationCache.loadThreadBaseline failed for \(scoped): \(error)")
            }
        }
        return .empty
    }

    func mergeLatestPageWithHistoryCache(
        scoped: String,
        rawThreadID: String,
        pageJSON: String?
    ) -> (mergedPageJSON: String?, hasMoreHistory: Bool, oldestSeq: UInt64?) {
        let parsed = mergeLatestPageParsedWithHistoryCache(scoped: scoped, pageJSON: pageJSON)
        guard !parsed.lines.isEmpty || !parsed.inheritedSegments.isEmpty || parsed.inheritedNextCursor != nil else {
            return (pageJSON, parsed.hasMore, parsed.oldestSeq)
        }
        let encoded = ThreadHistoryPageMerger.encodeMergedPageJSON(
            lines: parsed.lines,
            hasMore: parsed.hasMore,
            threadID: rawThreadID,
            foldedTurns: parsed.foldedTurns,
            inheritedSegments: parsed.inheritedSegments,
            inheritedNextCursor: parsed.inheritedNextCursor,
            inheritedStatus: parsed.inheritedStatus
        ) ?? pageJSON
        return (encoded, parsed.hasMore, parsed.oldestSeq)
    }

    public func loadOlderThreadHistory(
        threadID: String,
        machineID: String?,
        beforeSeq: UInt64,
        limit: Int = ThreadHistoryPageMerger.defaultPageLimit
    ) async throws -> ThreadHistoryPageResult {
        let target = try resolveReadPageTarget(threadID: threadID, machineID: machineID)
        let isOffline = lock.withLock { socketIDByEnv[target.transportEnvironmentID] == nil }
        if isOffline {
            throw GoatCoreError.environmentOffline(environmentID: target.transportEnvironmentID)
        }
        let cappedLimit = max(1, min(limit, 500))
        let inheritedState = historyPages.inheritedPaginationState(
            scopedThreadID: target.cacheScopedID,
            beforeSeq: beforeSeq
        )
        let params = buildReadPageParamsJSON(
            target: target,
            before: beforeSeq,
            limit: cappedLimit,
            includeInherited: inheritedState.includeInherited,
            inheritedCursor: inheritedState.cursor
        )
        let olderPageJSON = try await performCanonicalRPC(
            environmentID: target.transportEnvironmentID,
            method: "read_page",
            paramsJSON: params
        )
        let merged = historyPages.prependOlderPageParsed(
            scopedThreadID: target.cacheScopedID,
            requestedBeforeSeq: beforeSeq,
            olderPageJSON: olderPageJSON,
            includedInherited: inheritedState.includeInherited
        )
        let summaryMachineIDOverride: String? = (
            machineID == target.transportEnvironmentID
                && target.remoteMachineNodeID != nil
                && Self.parseRemoteThreadPrefix(HostScopedThreadID.rawThreadID(from: threadID)) != nil
        ) ? target.transportEnvironmentID : nil
        let detail = try await buildThreadDetailSnapshot(
            environmentID: target.logicalEnvironmentID,
            transportEnvironmentID: target.transportEnvironmentID,
            remoteMachineNodeID: target.remoteMachineNodeID,
            remoteMachineName: target.remoteMachineName,
            summaryMachineIDOverride: summaryMachineIDOverride,
            rawThreadID: target.wireThreadID,
            wireThreadID: target.wireThreadID,
            scoped: target.cacheScopedID,
            isOffline: false,
            parsedPage: merged.page
        )
        return ThreadHistoryPageResult(
            detail: detail,
            loadedLineCount: merged.loadedLineCount,
            hasMoreHistory: merged.page.hasMore,
            oldestHistorySeq: merged.page.oldestSeq
        )
    }

    public func loadDeferredTurnWork(
        threadID: String,
        machineID: String?,
        runID: String
    ) async throws -> ThreadHistoryPageResult? {
        let target = try resolveReadPageTarget(threadID: threadID, machineID: machineID)
        guard let range = historyPages.deferredTurnRange(scopedThreadID: target.cacheScopedID, runID: runID) else {
            return nil
        }
        let isOffline = lock.withLock { socketIDByEnv[target.transportEnvironmentID] == nil }
        if isOffline {
            throw GoatCoreError.environmentOffline(environmentID: target.transportEnvironmentID)
        }
        let span = range.toSeq >= range.fromSeq ? Int(min(500, range.toSeq - range.fromSeq + 1)) : ThreadHistoryPageMerger.defaultPageLimit
        let maxSafe = UInt64(LiveGoatCoreClientProjections.maxSafeWireInteger)
        let before: UInt64 = range.toSeq < maxSafe ? range.toSeq + 1 : maxSafe
        let params = buildReadPageParamsJSON(target: target, before: before, limit: max(1, span))
        let rangePageJSON = try await performCanonicalRPC(
            environmentID: target.transportEnvironmentID,
            method: "read_page",
            paramsJSON: params
        )
        let merged = historyPages.mergeDeferredTurnPageParsed(
            scopedThreadID: target.cacheScopedID,
            runID: runID,
            rangePageJSON: rangePageJSON
        )
        let summaryMachineIDOverride: String? = (
            machineID == target.transportEnvironmentID
                && target.remoteMachineNodeID != nil
                && Self.parseRemoteThreadPrefix(HostScopedThreadID.rawThreadID(from: threadID)) != nil
        ) ? target.transportEnvironmentID : nil
        let detail = try await buildThreadDetailSnapshot(
            environmentID: target.logicalEnvironmentID,
            transportEnvironmentID: target.transportEnvironmentID,
            remoteMachineNodeID: target.remoteMachineNodeID,
            remoteMachineName: target.remoteMachineName,
            summaryMachineIDOverride: summaryMachineIDOverride,
            rawThreadID: target.wireThreadID,
            wireThreadID: target.wireThreadID,
            scoped: target.cacheScopedID,
            isOffline: false,
            parsedPage: merged.page
        )
        return ThreadHistoryPageResult(
            detail: detail,
            loadedLineCount: merged.loadedLineCount,
            hasMoreHistory: merged.page.hasMore,
            oldestHistorySeq: merged.page.oldestSeq
        )
    }

    func buildThreadDetailSnapshot(
        environmentID envID: String,
        transportEnvironmentID: String? = nil,
        remoteMachineNodeID: String? = nil,
        remoteMachineName: String? = nil,
        summaryMachineIDOverride: String? = nil,
        rawThreadID: String,
        wireThreadID: String? = nil,
        scoped: String,
        isOffline: Bool,
        parsedPage: ThreadParsedPage
    ) async throws -> ThreadDetailSnapshot {
        let transportEnvID = transportEnvironmentID ?? envID
        let resolvedWireID = wireThreadID ?? rawThreadID
        let activeMarkdown = bridge.activeMarkdownSnapshot(environmentID: transportEnvID, threadID: resolvedWireID)
            ?? (envID != transportEnvID ? bridge.activeMarkdownSnapshot(environmentID: envID, threadID: resolvedWireID) : nil)
            ?? (resolvedWireID != rawThreadID ? bridge.activeMarkdownSnapshot(environmentID: transportEnvID, threadID: rawThreadID) : nil)
        let inheritedLines = LiveGoatCoreClientProjections.extractInheritedHistoryLines(
            fromSegments: parsedPage.inheritedSegments
        )
        let projected = LiveGoatCoreClientProjections.projectThreadPage(
            lines: parsedPage.lines,
            inheritedLines: inheritedLines,
            activeMarkdownOverride: activeMarkdown
        )
        let hydratedMessages = hydrateCachedAttachmentPreviews(
            environmentID: transportEnvID,
            messages: projected.messages
        )
        let requestTargetEnvID = remoteMachineNodeID ?? envID
        for message in hydratedMessages {
            if let apprID = message.inlineApproval?.decisionID {
                frames.recordThreadRequestTarget(requestID: apprID, environmentID: requestTargetEnvID, threadID: resolvedWireID)
            }
            if let askID = message.askRequest?.decisionID {
                frames.recordThreadRequestTarget(requestID: askID, environmentID: requestTargetEnvID, threadID: resolvedWireID)
            }
            if let secretID = message.secretRequest?.decisionID {
                frames.recordThreadRequestTarget(requestID: secretID, environmentID: requestTargetEnvID, threadID: resolvedWireID)
            }
            if let handoffID = message.humanHandoff?.decisionID {
                frames.recordThreadRequestTarget(requestID: handoffID, environmentID: requestTargetEnvID, threadID: resolvedWireID)
            }
        }
        if projected.maxSeq > 0 {
            lock.withLock {
                maxSeqByScopedThread[scoped] = max(maxSeqByScopedThread[scoped] ?? 0, projected.maxSeq)
            }
        }

        var outboxRecords = (try? bridge.listOutbox(environmentID: transportEnvID, scopeID: resolvedWireID)) ?? []
        if envID != transportEnvID {
            let logicalOutbox = (try? bridge.listOutbox(environmentID: envID, scopeID: resolvedWireID)) ?? []
            if !logicalOutbox.isEmpty {
                var seenIDs = Set(outboxRecords.map(\.entryID))
                for record in logicalOutbox where seenIDs.insert(record.entryID).inserted {
                    outboxRecords.append(record)
                }
            }
        }
        if resolvedWireID != rawThreadID {
            let extra = (try? bridge.listOutbox(environmentID: transportEnvID, scopeID: rawThreadID)) ?? []
            if !extra.isEmpty {
                var seenIDs = Set(outboxRecords.map(\.entryID))
                for record in extra where seenIDs.insert(record.entryID).inserted {
                    outboxRecords.append(record)
                }
            }
        }
        let outboxEntries = LiveGoatCoreClientProjections.projectOutboxEntries(outboxRecords)
        let rawSummary = try await fetchThreadSummary(
            environmentID: envID,
            rawThreadID: resolvedWireID,
            fallbackPinned: nil,
            fallbackArchived: nil,
            remoteMachineName: remoteMachineName,
            parsedPageLines: parsedPage.lines
        )
        let summary = summaryMachineIDOverride.map { Self.threadSummary(rawSummary, withMachineID: $0) } ?? rawSummary
        let cardMeta = frames.threadCardMetadata(
            environmentID: transportEnvID,
            rawThreadID: resolvedWireID,
            remoteMachineNodeID: remoteMachineNodeID
        )
        let availableModels = resolvedAvailableModels(transportEnvID: transportEnvID, remoteMachineNodeID: remoteMachineNodeID)
        let liveLifecycle = frames.threadList.lifecycleRecord(forScopedID: summary.id)
            ?? frames.threadList.lifecycleRecord(forScopedID: scoped)
        let storedConfig = lock.withLock { composerConfigByScopedThread[scoped] }
        let storedBaseline = frames.catalog.composerConfigBaseline(forScopedThread: scoped)
        let resolvedEngine = cardMeta?.engine ?? LiveThreadEngineConfig.extractFromLogLines(parsedPage.lines)
        let config: ComposerConfiguration
        if let engine = resolvedEngine {
            let currentAppliedSeq = liveLifecycle?.appliedSeq ?? projected.maxSeq
            if let pending = LivePendingComposerConfigStore.shared.resolvePending(
                client: self,
                scoped: scoped,
                engine: engine,
                currentAppliedSeq: currentAppliedSeq
            ) {
                config = LiveThreadEngineConfig.enrichLabel(for: pending, availableModels: availableModels)
            } else if let storedConfig,
                      let storedBaseline,
                      storedBaseline.matchesPendingWrite(current: engine, pending: storedConfig) {
                config = LiveThreadEngineConfig.enrichLabel(for: storedConfig, availableModels: availableModels)
            } else {
                if storedConfig != nil || storedBaseline != nil {
                    lock.withLock { _ = composerConfigByScopedThread.removeValue(forKey: scoped) }
                    frames.catalog.setComposerConfigBaseline(nil, forScopedThread: scoped)
                }
                config = engine.toComposerConfiguration(availableModels: availableModels)
            }
        } else if let storedConfig {
            config = LiveThreadEngineConfig.enrichLabel(for: storedConfig, availableModels: availableModels)
        } else {
            config = ComposerConfiguration()
        }
        let isStreaming: Bool
        if projected.sawRunLifecycle && !projected.hasOpenRun {
            isStreaming = false
        } else {
            let hasLiveStreamingMessage = hydratedMessages.contains(where: \.isStreaming)
            isStreaming = projected.hasOpenRun || summary.runState == .running || hasLiveStreamingMessage
        }
        let workspaceRoot = cardMeta?.workspaceRoot ?? summary.projectWorkspaceRoot
        let rawFeedSource = LiveGoatCoreClientFeedProjection.projectFeedSource(
            lines: parsedPage.lines,
            inheritedLines: inheritedLines,
            foldedTurns: parsedPage.foldedTurns,
            messages: hydratedMessages,
            isStreamingActive: isStreaming,
            threadID: resolvedWireID
        )
        let feedSource = hydrateCachedAttachmentPreviews(environmentID: transportEnvID, feed: rawFeedSource)
        let isSideChat = (cardMeta?.sideChatOfThreadID ?? summary.sideChatOfThreadID) != nil
        let sideChatAllowed = !isOffline && !isSideChat
        let queueAndHold = LiveGoatCoreClientProjections.extractQueueAndHoldState(from: parsedPage.lines)
        for resend in queueAndHold.openResendRequests {
            frames.recordThreadRequestTarget(requestID: resend.requestID, environmentID: requestTargetEnvID, threadID: resolvedWireID)
        }
        let resolvedQueueRevision = liveLifecycle?.queueRevision ?? queueAndHold.queueRevision
        let resolvedHeldNativeTurnID = liveLifecycle?.heldNativeTurnID ?? queueAndHold.heldNativeTurnID
        return ThreadDetailSnapshot(
            summary: summary,
            messages: hydratedMessages,
            activeModelLabel: config.modelLabel,
            composerConfig: config,
            availableModels: availableModels,
            autocompleteItems: [],
            outboxEntries: outboxEntries,
            isStreamingActive: isStreaming,
            isMachineOffline: isOffline,
            providerSlashCommands: parsedPage.providerSlashCommands,
            sideChatAllowed: sideChatAllowed,
            feed: feedSource,
            workspaceRoot: workspaceRoot,
            hasMoreHistory: parsedPage.hasMore,
            oldestHistorySeq: parsedPage.oldestSeq,
            hostQueuedInputs: queueAndHold.queuedInputs,
            hostQueueRevision: resolvedQueueRevision,
            heldNativeTurnID: resolvedHeldNativeTurnID,
            openResendRequests: queueAndHold.openResendRequests
        )
    }
}

extension CutoverGatedGoatCoreClient: ThreadHistoryPaginationClient {
    public var supportsThreadHistoryPagination: Bool { true }
    public func loadOlderThreadHistory(threadID: String, machineID: String?, beforeSeq: UInt64, limit: Int) async throws -> ThreadHistoryPageResult {
        try await gated("loading earlier thread history") { underlying in
            guard let paginator = underlying as? any ThreadHistoryPaginationClient else {
                throw GoatCoreError.coreBindingNotAttached(operation: "loadOlderThreadHistory")
            }
            return try await paginator.loadOlderThreadHistory(threadID: threadID, machineID: machineID, beforeSeq: beforeSeq, limit: limit)
        }
    }
    public func loadDeferredTurnWork(threadID: String, machineID: String?, runID: String) async throws -> ThreadHistoryPageResult? {
        try await gated("loading earlier turn work") { underlying in
            guard let paginator = underlying as? any ThreadHistoryPaginationClient else { return nil }
            return try await paginator.loadDeferredTurnWork(threadID: threadID, machineID: machineID, runID: runID)
        }
    }
}

extension DeferredLiveGoatCoreClient: ThreadHistoryPaginationClient {
    var supportsThreadHistoryPagination: Bool {
        guard let ready = resolvedClientIfReady() else { return true }
        return (ready as? any ThreadHistoryPaginationClient)?.supportsThreadHistoryPagination ?? false
    }
    func loadOlderThreadHistory(threadID: String, machineID: String?, beforeSeq: UInt64, limit: Int) async throws -> ThreadHistoryPageResult {
        guard let paginator = resolveForPenPairing() as? any ThreadHistoryPaginationClient else {
            throw GoatCoreError.coreBindingNotAttached(operation: "loadOlderThreadHistory")
        }
        return try await paginator.loadOlderThreadHistory(threadID: threadID, machineID: machineID, beforeSeq: beforeSeq, limit: limit)
    }
    func loadDeferredTurnWork(threadID: String, machineID: String?, runID: String) async throws -> ThreadHistoryPageResult? {
        guard let paginator = resolveForPenPairing() as? any ThreadHistoryPaginationClient else { return nil }
        return try await paginator.loadDeferredTurnWork(threadID: threadID, machineID: machineID, runID: runID)
    }
}
