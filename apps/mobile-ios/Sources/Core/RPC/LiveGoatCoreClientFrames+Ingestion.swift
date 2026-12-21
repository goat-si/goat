import Foundation

extension LiveGoatCoreClientFrames {
    func handleInboundFrame(
        environmentID: String,
        socketID: String = "",
        rawJSON: String,
        preParsedRoot: [String: Any]? = nil,
        machineNameLookup: (String) -> String
    ) {
        let root: [String: Any]
        if let preParsedRoot {
            root = preParsedRoot
        } else {
            lock.withLock { _perfFallbackJSONParseCount += 1 }
            guard let parsed = LiveGoatCoreClientProjections.parseJSONObject(rawJSON) else { return }
            root = parsed
        }
        guard let frameType = root["type"] as? String else {
            return
        }
        onInboundActivity?(environmentID)
        if let stale = fleetPages.checkStaleCardsSubID(
            frameType: frameType,
            root: root,
            environmentID: environmentID
        ), stale.shouldIgnore {
            if let subToUnsub = stale.subIDToUnsubscribe {
                onFleetPageOneShotCompleted?(environmentID, socketID, subToUnsub)
            }
            return
        }
        if frameType != "phone_hello" {
            memory.handle(frameType, root: root, environmentID: environmentID, socketID: socketID)
            livePreview.handleFrame(frameType, root: root, environmentID: environmentID)
        }
        var workspaceChanged = botSettings.handleFrame(frameType, root: root, rawJSON: rawJSON, environmentID: environmentID)
        var workspaceUrgent = (frameType == "bot_changed" || frameType == "bot_removed") && workspaceChanged
        var changedThreadsToNotify: [(environmentID: String, rawThreadID: String)] = []
        var cardsCaughtUpEnv: String?
        switch frameType {
        case "phone_hello":
            let reportedEnv = (root["environmentId"] as? String) ?? ""
            let label = (root["label"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
            GoatCoreLog.info("Received phone_hello env=\(environmentID) reportedEnv=\(reportedEnv) label=\(label)")
            if !label.isEmpty { lock.withLock { hostLabelsByEnv[environmentID] = label } }
            if let phoneID = (root["phoneId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
               !phoneID.isEmpty {
                lock.withLock { phoneIDByEnv[environmentID] = phoneID }
            }
            if let nodeID = (root["nodeId"] as? String) ?? (reportedEnv.isEmpty ? nil : reportedEnv),
               MobileWireRoutingBridge.isValidHostEnvironmentID(nodeID) {
                catalog.recordLocalNodeID(nodeID, forTransport: environmentID)
            }
            let helloObj = root["hello"] as? [String: Any]
            let capabilities = ((root["capabilities"] as? [String]) ?? (helloObj?["capabilities"] as? [String]) ?? [])
                .map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
            let supportsPush = capabilities.contains("push/1")
            lock.withLock {
                phoneAlertsSupportedByEnv[environmentID] = capabilities.contains("phone_alerts/1")
                pushCoalesceSupportedByEnv[environmentID] = supportsPush
            }
            fleetPages.updateCapabilitiesFromPhoneHello(capabilities, environmentID: environmentID)
            _ = catalog.updateBotChatTabsSupport(from: root, environmentID: environmentID)
            if let pushObj = root["push"] as? [String: Any],
               let baseURL = (pushObj["baseUrl"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyFrameValue,
               let accountID = (pushObj["accountId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyFrameValue {
                let entitlement = (pushObj["entitlement"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
                onPushTargetUpdated?(environmentID, HostPushTarget(baseURL: baseURL, accountID: accountID, entitlement: entitlement))
            }
            // Promote socketIDByEnv via onPhoneHello BEFORE notifying livePreview/memory consumers so
            // reconnect handlers never race against an unpromoted pendingSocketIDByEnv.
            onPhoneHello?(environmentID, socketID)
            if supportsPush {
                onPushCapabilityAdvertised?(environmentID, socketID)
            }
            memory.handle(frameType, root: root, environmentID: environmentID, socketID: socketID)
            livePreview.handleFrame(frameType, root: root, environmentID: environmentID)
            memory.notifyAccessChanged(environmentID)
            workspaceChanged = true
            workspaceUrgent = true

        case "projects":
            let cardsUpdated = handleProjectsFrame(root, environmentID: environmentID)
            let catalogUpdated = catalog.updateProjects(from: root, environmentID: environmentID)
            if cardsUpdated || catalogUpdated { workspaceChanged = true }

        case "providers":
            let catalogUpdated = catalog.updateProviders(from: root, environmentID: environmentID)
            let driversUpdated = threadList.updateProviders(from: root, environmentID: environmentID)
            let targetEnv = LiveHostCatalogStore.nonEmpty((root["machine"] as? [String: Any])?["nodeId"]) ?? environmentID
            if driversUpdated {
                backPatchProviderDrivers(for: targetEnv)
                if targetEnv != environmentID {
                    backPatchProviderDrivers(for: environmentID)
                }
            }
            receiveProviderAccounts(root, environmentID: environmentID, socketID: socketID, label: machineNameLookup(environmentID))
            if catalogUpdated {
                onProvidersUpdated?(targetEnv)
            }
            if catalogUpdated || driversUpdated { workspaceChanged = true }

        case "fleet":
            if catalog.updateFleet(from: root, transportEnvironmentID: environmentID) {
                onOfflineSummaryInvalidated?()
                onRemoteFleetChanged?(environmentID)
                workspaceChanged = true
            }

        case "fleet_summary":
            if catalog.updateFleetSummary(from: root, transportEnvironmentID: environmentID) {
                onRemoteFleetChanged?(environmentID)
                workspaceChanged = true
            }

        case "fleet_delta":
            if catalog.updateFleetDelta(from: root, transportEnvironmentID: environmentID) {
                onOfflineSummaryInvalidated?()
                onRemoteFleetChanged?(environmentID)
                workspaceChanged = true
            }

        case "bot_upsert":
            if botSettings.handleFrame("bot_changed", root: root, rawJSON: rawJSON, environmentID: environmentID) {
                workspaceChanged = true
                workspaceUrgent = true
            }

        case "bot_delete":
            if botSettings.handleFrame("bot_removed", root: root, rawJSON: rawJSON, environmentID: environmentID) {
                workspaceChanged = true
                workspaceUrgent = true
            }

        case "bot_profiles":
            let list = (root["bots"] as? [[String: Any]]) ?? (root["profiles"] as? [[String: Any]]) ?? []
            for botObj in list { botSettings.upsertBotProfileObject(environmentID: environmentID, botObject: botObj) }
            if !list.isEmpty {
                workspaceChanged = true
                workspaceUrgent = true
            }

        case "host_status":
            let capsChanged = threadList.updateHostStatus(from: root, environmentID: environmentID)
            let poolChanged = catalog.updatePoolOwner(from: root, environmentID: environmentID)
            let tabsChanged = catalog.updateBotChatTabsSupport(from: root, environmentID: environmentID)
            let fleetPagesChanged = fleetPages.updateCapabilitiesFromHostStatus(root, environmentID: environmentID)
            let remoteSettingsChanged = catalog.updateRemoteSettingsSupport(from: root, environmentID: environmentID)
            if (root["push"] as? Bool) == true {
                lock.withLock { pushCoalesceSupportedByEnv[environmentID] = true }
                onPushCapabilityAdvertised?(environmentID, socketID)
            }
            if poolChanged {
                onHostStatusPoolOwnerUpdated?(environmentID, catalog.poolOwner(for: environmentID))
            }
            if catalog.remoteSettingsCapability(for: environmentID) == true {
                onRemoteFleetChanged?(environmentID)
            }
            if capsChanged || poolChanged || tabsChanged || fleetPagesChanged || remoteSettingsChanged {
                workspaceChanged = true
            }

        case "cards_reset":
            let rawRemoteNode = ((root["machine"] as? [String: Any])?["nodeId"] as? String)?
                .trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
            let canonicalRemote = rawRemoteNode.isEmpty
                ? ""
                : (catalog.transportEnvironmentID(forLocalNodeID: rawRemoteNode) ?? rawRemoteNode)
            let (removedKeys, surviving, remainingRawCards): ([String], [(scopedID: String, record: LiveThreadCardLifecycleRecord)], [String]?) = lock.withLock {
                var removed: [String] = []
                if canonicalRemote.isEmpty {
                    removed = Array((cardsByEnv.removeValue(forKey: environmentID) ?? [:]).keys)
                    lifecyclesByTransportAndScoped.removeValue(forKey: environmentID)
                    baselineRawCardJSONByEnv.removeValue(forKey: environmentID)
                    baselineRawCardBytesByEnv.removeValue(forKey: environmentID)
                    baselineOverflowedEnvs.remove(environmentID)
                    cardsCaughtUpEnvs.remove(environmentID)
                } else {
                    if let current = cardsByEnv[environmentID] {
                        removed = current.compactMap { ($0.value.summary.machineID == canonicalRemote || $0.value.summary.machineID == rawRemoteNode) ? $0.key : nil }
                        cardsByEnv[environmentID] = current.filter {
                            $0.value.summary.machineID != canonicalRemote && $0.value.summary.machineID != rawRemoteNode
                        }
                    }
                    if var transportLife = lifecyclesByTransportAndScoped.removeValue(forKey: environmentID) {
                        for key in removed { transportLife.removeValue(forKey: key) }
                        lifecyclesByTransportAndScoped[environmentID] = transportLife
                    }
                    if !baselineOverflowedEnvs.contains(environmentID),
                       var rawMap = baselineRawCardJSONByEnv.removeValue(forKey: environmentID) {
                        var byteCount = baselineRawCardBytesByEnv[environmentID] ?? 0
                        for key in removed {
                            if let dropped = rawMap.removeValue(forKey: key) {
                                byteCount = max(0, byteCount - dropped.utf8.count)
                            }
                        }
                        baselineRawCardJSONByEnv[environmentID] = rawMap
                        baselineRawCardBytesByEnv[environmentID] = byteCount
                    }
                }
                let survivors = removed.compactMap { scoped in
                    winningLifecycleLocked(forScopedID: scoped).map { (scoped, $0.record) }
                }
                let rawSnapshot: [String]? = (canonicalRemote.isEmpty || baselineOverflowedEnvs.contains(environmentID))
                    ? nil
                    : Array((baselineRawCardJSONByEnv[environmentID] ?? [:]).values)
                return (removed, survivors, rawSnapshot)
            }
            if canonicalRemote.isEmpty {
                cardCursorStore.clear(environmentID: environmentID)
                fleetPages.reset(environmentID: environmentID, nodeID: nil)
                rpcSession.updateSubscriptionCursor(
                    environmentID: environmentID,
                    topic: "subscribe_cards",
                    cursor: nil
                )
            } else {
                fleetPages.reset(environmentID: environmentID, nodeID: rawRemoteNode)
                let updatedCursor = cardCursorStore.removeRemote(
                    environmentID: environmentID,
                    remoteNodeID: rawRemoteNode,
                    remainingRawCards: remainingRawCards
                )
                rpcSession.updateSubscriptionCursor(
                    environmentID: environmentID,
                    topic: "subscribe_cards",
                    cursor: updatedCursor
                )
            }
            let survivorKeys = Set(surviving.map(\.scopedID))
            for key in removedKeys where !survivorKeys.contains(key) {
                threadList.removeLifecycle(forScopedID: key)
            }
            for item in surviving {
                threadList.recordLifecycle(item.record, forScopedID: item.scopedID)
            }
            workspaceChanged = true

        case "card_changed":
            if let card = root["card"] as? [String: Any] {
                let outcome = upsertCardsWithChangeStatus([card], environmentID: environmentID, machineNameLookup: machineNameLookup)
                changedThreadsToNotify = outcome.changedThreads
                if outcome.didMutateWorkspace { workspaceChanged = true }
            }

        case "cards_changed":
            if let cards = root["cards"] as? [[String: Any]], !cards.isEmpty {
                let outcome = upsertCardsWithChangeStatus(cards, environmentID: environmentID, machineNameLookup: machineNameLookup)
                changedThreadsToNotify = outcome.changedThreads
                if outcome.didMutateWorkspace { workspaceChanged = true }
            }

        case "card_removed":
            if let threadID = (root["threadId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
               !threadID.isEmpty {
                let rawTargetEnv = ((root["machine"] as? [String: Any])?["nodeId"] as? String)?
                    .trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyFrameValue
                let canonicalEnv = rawTargetEnv.flatMap { catalog.transportEnvironmentID(forLocalNodeID: $0) }
                    ?? rawTargetEnv
                    ?? environmentID
                let scoped = HostScopedThreadID.format(environmentID: canonicalEnv, threadID: threadID)
                let survivingWinner: LiveThreadCardLifecycleRecord? = lock.withLock {
                    _ = cardsByEnv[environmentID]?.removeValue(forKey: scoped)
                    _ = lifecyclesByTransportAndScoped[environmentID]?.removeValue(forKey: scoped)
                    if !baselineOverflowedEnvs.contains(environmentID),
                       var rawMap = baselineRawCardJSONByEnv.removeValue(forKey: environmentID) {
                        var byteCount = baselineRawCardBytesByEnv[environmentID] ?? 0
                        if let dropped = rawMap.removeValue(forKey: scoped) {
                            byteCount = max(0, byteCount - dropped.utf8.count)
                        }
                        if let rawTargetEnv, rawTargetEnv != canonicalEnv {
                            let legacyScoped = HostScopedThreadID.format(environmentID: rawTargetEnv, threadID: threadID)
                            if let droppedLegacy = rawMap.removeValue(forKey: legacyScoped) {
                                byteCount = max(0, byteCount - droppedLegacy.utf8.count)
                            }
                        }
                        baselineRawCardJSONByEnv[environmentID] = rawMap
                        baselineRawCardBytesByEnv[environmentID] = byteCount
                    }
                    if let rawTargetEnv, rawTargetEnv != canonicalEnv {
                        let legacyScoped = HostScopedThreadID.format(environmentID: rawTargetEnv, threadID: threadID)
                        _ = cardsByEnv[environmentID]?.removeValue(forKey: legacyScoped)
                        _ = lifecyclesByTransportAndScoped[environmentID]?.removeValue(forKey: legacyScoped)
                    }
                    return winningLifecycleLocked(forScopedID: scoped)?.record
                }
                if let survivingWinner {
                    threadList.recordLifecycle(survivingWinner, forScopedID: scoped)
                } else {
                    threadList.removeLifecycle(forScopedID: scoped)
                    catalog.setComposerConfigBaseline(nil, forScopedThread: scoped)
                }
                workspaceChanged = true
            }

        case "card_page":
            let outcome = fleetPages.receiveCardPageFrame(root: root, environmentID: environmentID)
            if outcome.becamePartial {
                cardCursorStore.clear(environmentID: environmentID)
                rpcSession.updateSubscriptionCursor(
                    environmentID: environmentID,
                    topic: "subscribe_cards",
                    cursor: nil
                )
            }
            if let completedSubID = outcome.completedOneShotSubID {
                onFleetPageOneShotCompleted?(environmentID, socketID, completedSubID)
            }
            if outcome.changed {
                workspaceChanged = true
            }

        case "cards_caught_up":
            let (count, rawBaselineCards, wasAlreadyCaughtUp): (Int, [String]?, Bool) = lock.withLock {
                let inserted = cardsCaughtUpEnvs.insert(environmentID).inserted
                let cardCount = cardsByEnv[environmentID]?.count ?? 0
                let rawCards: [String]? = baselineOverflowedEnvs.contains(environmentID)
                    ? nil
                    : Array((baselineRawCardJSONByEnv[environmentID] ?? [:]).values)
                return (cardCount, rawCards, !inserted)
            }
            if fleetPages.hasPartialCoverage(for: environmentID) {
                // RN `shellMethod.ts`: partial `card_page` coverage must never persist a full-sync cursor.
                cardCursorStore.clear(environmentID: environmentID)
                rpcSession.updateSubscriptionCursor(
                    environmentID: environmentID,
                    topic: "subscribe_cards",
                    cursor: nil
                )
            } else if let cursorObj = root["cursor"] as? [String: Any] {
                let isDelta = (root["delta"] as? Bool) == true
                if let nextCursor = cardCursorStore.recordCaughtUp(
                    environmentID: environmentID,
                    cursorObject: cursorObj,
                    isDelta: isDelta,
                    rawCardsForAtomicBaseline: rawBaselineCards
                ) {
                    rpcSession.updateSubscriptionCursor(
                        environmentID: environmentID,
                        topic: "subscribe_cards",
                        cursor: nextCursor
                    )
                }
            }
            // RN `shellMethod.ts:1076-1091` parity: under `push/1` (`set_push`), the host emits an
            // incremental `cards_caught_up(delta: true)` after EVERY coalesced live batch (every 6-15s
            // on 21-host traffic). Only the initial catch-up (or first catch-up after full `cards_reset`)
            // logs, invalidates offline shell summary, and triggers an urgent workspace refresh;
            // steady-state incremental catch-ups only advance the cursor so 0-change ticks never
            // spam logs, bust `workspaceDataRevision`, or trigger 9,630-card rebuild storms.
            if !wasAlreadyCaughtUp {
                GoatCoreLog.info("Cards caught up env=\(environmentID) count=\(count)")
                onOfflineSummaryInvalidated?()
                workspaceChanged = true
                workspaceUrgent = true
                cardsCaughtUpEnv = environmentID
            }

        case "inbox":
            if handleInboxFrame(root, environmentID: environmentID, machineNameLookup: machineNameLookup) {
                workspaceChanged = true
                workspaceUrgent = true
            }

        case "thread_event", "thread_event_batch", "thread_reset", "thread_caught_up", "item_started":
            if let (targetEnv, rawThreadID) = Self.extractThreadFrameTarget(from: root, environmentID: environmentID) {
                if frameType == "thread_event", let line = root["line"] as? [String: Any] {
                    registerInlineRequestTargets(in: [line], environmentID: targetEnv, rawThreadID: rawThreadID)
                } else if frameType == "thread_event_batch", let lines = root["lines"] as? [[String: Any]] {
                    registerInlineRequestTargets(in: lines, environmentID: targetEnv, rawThreadID: rawThreadID)
                }
                onThreadChanged?(targetEnv, rawThreadID)
            }

        case "notification_dismissed":
            if let threadID = (root["threadId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
               !threadID.isEmpty,
               let seq = LiveGoatCoreClientProjections.uint64Value(root["sequence"]),
               let rawReason = (root["reason"] as? String)?.lowercased(),
               let reason = HostNotificationDismissEvent.Reason(rawValue: rawReason) {
                let requestID = (root["requestId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyFrameValue
                let openAsks = UInt32(clamping: LiveGoatCoreClientProjections.uint64Value(root["threadOpenAsks"]) ?? 0)
                let badgeCount = LiveGoatCoreClientProjections.uint64Value(root["badgeCount"]).map { UInt32(clamping: $0) }
                let event = HostNotificationDismissEvent(
                    environmentID: environmentID,
                    sequence: seq,
                    threadID: threadID,
                    requestID: requestID,
                    reason: reason,
                    threadOpenAsks: openAsks,
                    badgeCount: badgeCount
                )
                onNotificationDismissed?(environmentID, socketID, event)
            }

        case "phone_alert":
            handlePhoneAlertFrame(root, environmentID: environmentID, socketID: socketID)

        case "temporary_web_session_alert":
            handleTemporaryWebSessionAlertFrame(root, environmentID: environmentID)

        case "error":
            let code = (root["code"] as? String) ?? "unknown"
            let msg = (root["message"] as? String) ?? ""
            let reqID = (root["reqId"] as? String) ?? ""
            let subID = (root["subId"] as? String) ?? ""
            if !subID.isEmpty, fleetPages.removeOneShotRead(environmentID: environmentID, subID: subID) {
                onFleetPageOneShotCompleted?(environmentID, socketID, subID)
            }
            GoatCoreLog.warning("Host error frame env=\(environmentID) code=\(code) reqId=\(reqID) subId=\(subID) msg=\(msg)")

        default:
            break
        }
        if workspaceChanged {
            bumpWorkspaceDataRevision()
            if workspaceUrgent, let urgent = onWorkspaceChangedUrgent {
                urgent()
            } else if let burst = onWorkspaceChangedBurst {
                burst()
            } else {
                onWorkspaceChanged?()
            }
        }
        if let cardsCaughtUpEnv {
            onCardsCaughtUp?(cardsCaughtUpEnv)
        }
        for changed in changedThreadsToNotify {
            if shouldNotifyCardThreadChanged?(changed.environmentID, changed.rawThreadID) ?? true {
                onThreadChanged?(changed.environmentID, changed.rawThreadID)
            }
        }
    }

    private static func extractThreadFrameTarget(
        from root: [String: Any],
        environmentID: String
    ) -> (environmentID: String, rawThreadID: String)? {
        guard let rawThreadID = (root["threadId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
              !rawThreadID.isEmpty else {
            return nil
        }
        let remoteNode = ((root["machine"] as? [String: Any])?["nodeId"] as? String)?
            .trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyFrameValue
        let targetEnv = remoteNode.flatMap { MobileWireRoutingBridge.isValidHostEnvironmentID($0) ? $0 : nil } ?? environmentID
        return (targetEnv, rawThreadID)
    }

    private func handlePhoneAlertFrame(_ root: [String: Any], environmentID: String, socketID: String) {
        guard let event = HostPhoneAlertEvent.parse(from: root, environmentID: environmentID) else {
            return
        }
        let dedupKey = "\(environmentID)\u{0000}\(event.eventID)"
        let (accepted, handler): (Bool, (@Sendable (_ environmentID: String, _ socketID: String, _ event: HostPhoneAlertEvent) -> Void)?) = lock.withLock {
            guard seenPhoneAlertKeys.insert(dedupKey).inserted else { return (false, nil) }
            seenPhoneAlertOrder.append(dedupKey)
            if seenPhoneAlertOrder.count > Self.maxAlertDedupEntries {
                let evicted = seenPhoneAlertOrder.removeFirst()
                seenPhoneAlertKeys.remove(evicted)
            }
            if let existing = _onPhoneAlert {
                return (true, existing)
            }
            bufferedPhoneAlerts.append((environmentID, socketID, event))
            if bufferedPhoneAlerts.count > Self.maxBufferedPhoneAlerts {
                bufferedPhoneAlerts.removeFirst(bufferedPhoneAlerts.count - Self.maxBufferedPhoneAlerts)
            }
            return (true, nil)
        }
        guard accepted else { return }
        handler?(environmentID, socketID, event)
        NotificationCenter.default.post(
            name: .goatLivePhoneAlert,
            object: nil,
            userInfo: ["event": event]
        )
    }

    private func handleTemporaryWebSessionAlertFrame(_ root: [String: Any], environmentID: String) {
        let payload = (root["alert"] as? [String: Any]) ?? root
        guard let sessionID = (payload["sessionId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyFrameValue,
              let origin = (payload["origin"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyFrameValue,
              let createdAt = (payload["createdAt"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyFrameValue,
              let expiresAt = (payload["expiresAt"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyFrameValue else {
            return
        }
        let dedupKey = "\(environmentID)\u{0000}\(sessionID)"
        let accepted: Bool = lock.withLock {
            guard seenTempWebAlertKeys.insert(dedupKey).inserted else { return false }
            seenTempWebAlertOrder.append(dedupKey)
            if seenTempWebAlertOrder.count > Self.maxAlertDedupEntries {
                let evicted = seenTempWebAlertOrder.removeFirst()
                seenTempWebAlertKeys.remove(evicted)
            }
            return true
        }
        guard accepted else { return }
        let browserLabel = (payload["browserLabel"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyFrameValue
        let ipRegion = (payload["ipRegion"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyFrameValue
        let alert = HostTemporaryWebSessionAlertEvent(
            environmentID: environmentID,
            sessionID: sessionID,
            origin: origin,
            browserLabel: browserLabel,
            ipRegion: ipRegion,
            createdAt: createdAt,
            expiresAt: expiresAt
        )
        let handler: (@Sendable (_ environmentID: String, _ alert: HostTemporaryWebSessionAlertEvent) -> Void)? = lock.withLock {
            if let existing = _onTemporaryWebSessionAlert {
                return existing
            }
            bufferedTemporaryWebSessionAlerts.append((environmentID, alert))
            if bufferedTemporaryWebSessionAlerts.count > Self.maxBufferedPhoneAlerts {
                bufferedTemporaryWebSessionAlerts.removeFirst(bufferedTemporaryWebSessionAlerts.count - Self.maxBufferedPhoneAlerts)
            }
            return nil
        }
        handler?(environmentID, alert)
        NotificationCenter.default.post(
            name: .goatLiveTemporaryWebSessionAlert,
            object: nil,
            userInfo: ["alert": alert]
        )
    }

    private func registerInlineRequestTargets(in lines: [[String: Any]], environmentID: String, rawThreadID: String) {
        for line in lines {
            if let reqID = (line["requestId"] as? String)?.nonEmptyFrameValue {
                recordThreadRequestTarget(requestID: reqID, environmentID: environmentID, threadID: rawThreadID)
            }
            if let nested = line["item"] as? [String: Any],
               let reqID = (nested["requestId"] as? String)?.nonEmptyFrameValue {
                recordThreadRequestTarget(requestID: reqID, environmentID: environmentID, threadID: rawThreadID)
            }
        }
    }

    @discardableResult
    private func handleProjectsFrame(_ root: [String: Any], environmentID: String) -> Bool {
        guard let projects = root["projects"] as? [[String: Any]] else { return false }
        var map: [String: LiveProjectRecord] = [:]
        for project in projects {
            guard let id = (project["id"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyFrameValue else { continue }
            let rawTitle = (project["title"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyFrameValue
                ?? (project["name"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyFrameValue
            let cleanTitle = rawTitle.flatMap { Self.looksLikeUUID($0) ? nil : $0 }
            let rootPath = (project["workspaceRoot"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyFrameValue
                ?? (project["root"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyFrameValue
            map[id] = LiveProjectRecord(title: cleanTitle, workspaceRoot: rootPath)
        }
        return lock.withLock {
            projectsByEnv[environmentID] = map
            guard var envCards = cardsByEnv.removeValue(forKey: environmentID) else { return false }
            defer { cardsByEnv[environmentID] = envCards }
            var anyCardChanged = false
            for (key, entry) in envCards {
                guard let pid = entry.metadata.projectID, let proj = map[pid] else { continue }
                let s = entry.summary
                let joinedTitle = proj.title ?? s.projectTitle
                let joinedRoot = proj.workspaceRoot ?? s.projectWorkspaceRoot
                guard joinedTitle != s.projectTitle || joinedRoot != s.projectWorkspaceRoot else { continue }
                anyCardChanged = true
                let updated = s.copying(
                    projectName: joinedTitle ?? "",
                    projectTitle: joinedTitle,
                    projectWorkspaceRoot: joinedRoot
                )
                let nextMeta = LiveThreadCardMetadata(
                    projectID: entry.metadata.projectID,
                    workspaceRoot: entry.metadata.workspaceRoot ?? joinedRoot,
                    currentBranch: entry.metadata.currentBranch,
                    sideChatOfThreadID: entry.metadata.sideChatOfThreadID,
                    latestAnswerExcerpt: entry.metadata.latestAnswerExcerpt,
                    activeRunStartedAt: entry.metadata.activeRunStartedAt,
                    engine: entry.metadata.engine
                )
                envCards[key] = CardEntry(
                    summary: updated,
                    updatedMs: entry.updatedMs,
                    appliedSeq: entry.appliedSeq,
                    activeRunID: entry.activeRunID,
                    metadata: nextMeta,
                    isDirect: entry.isDirect,
                    transportEnvironmentID: entry.transportEnvironmentID,
                    pinOrderKey: entry.pinOrderKey
                )
            }
            return anyCardChanged
        }
    }

    @discardableResult
    func upsertCards(
        _ cards: [[String: Any]],
        environmentID: String,
        machineNameLookup: (String) -> String
    ) -> [(environmentID: String, rawThreadID: String)] {
        upsertCardsWithChangeStatus(cards, environmentID: environmentID, machineNameLookup: machineNameLookup).changedThreads
    }

    func upsertCardsWithChangeStatus(
        _ cards: [[String: Any]],
        environmentID: String,
        machineNameLookup: (String) -> String
    ) -> (changedThreads: [(environmentID: String, rawThreadID: String)], didMutateWorkspace: Bool) {
        let (cachedLabel, projects, trackAtomicBaseline) = lock.withLock {
            (hostLabelsByEnv[environmentID], projectsByEnv[environmentID] ?? [:], !baselineOverflowedEnvs.contains(environmentID))
        }
        let defaultName = cachedLabel ?? machineNameLookup(environmentID)
        var parsed: [(key: String, entry: CardEntry, lifecycle: LiveThreadCardLifecycleRecord, rawJSON: String?)] = []
        parsed.reserveCapacity(cards.count)
        // Skip encoding raw card JSONs as soon as this batch alone exceeds the 512 KiB atomic baseline cap.
        var batchStillWithinBaselineBudget = trackAtomicBaseline
        var batchRawBytes = 0
        for obj in cards {
            if let item = parseThreadCard(
                obj, environmentID: environmentID, defaultEnvName: defaultName, projects: projects
            ) {
                let rawJSON: String?
                if batchStillWithinBaselineBudget {
                    let encoded = LiveGoatCoreClientProjections.encodeJSON(obj)
                    batchRawBytes += encoded.utf8.count
                    if batchRawBytes > LiveCardCursorStore.maxBaselineBytes {
                        batchStillWithinBaselineBudget = false
                        rawJSON = nil
                    } else {
                        rawJSON = encoded
                    }
                } else {
                    rawJSON = nil
                }
                parsed.append((item.key, item.entry, item.lifecycle, rawJSON))
            }
        }
        guard !parsed.isEmpty else { return ([], false) }
        let (changedThreads, winningLifecycles, didMutateWorkspace) = lock.withLock {
            () -> ([(environmentID: String, rawThreadID: String)], [(scopedID: String, record: LiveThreadCardLifecycleRecord)], Bool) in
            // Detach dictionaries before mutating so refcount == 1 (true O(1) in-place mutation, zero CoW copies).
            var envCards = cardsByEnv.removeValue(forKey: environmentID) ?? [:]
            var transportLifecycles = lifecyclesByTransportAndScoped.removeValue(forKey: environmentID) ?? [:]
            var activeRawMap: [String: String] = [:]
            var rawBytes = baselineRawCardBytesByEnv[environmentID] ?? 0
            var trackingBaseline = false
            if !batchStillWithinBaselineBudget {
                baselineOverflowedEnvs.insert(environmentID)
                baselineRawCardJSONByEnv.removeValue(forKey: environmentID)
                baselineRawCardBytesByEnv.removeValue(forKey: environmentID)
            } else if !baselineOverflowedEnvs.contains(environmentID) {
                activeRawMap = baselineRawCardJSONByEnv.removeValue(forKey: environmentID) ?? [:]
                trackingBaseline = true
            }
            var changed: [(environmentID: String, rawThreadID: String)] = []
            var winners: [(scopedID: String, record: LiveThreadCardLifecycleRecord)] = []
            winners.reserveCapacity(parsed.count)
            var relayedKeysToResolve: [String] = []
            var anyMutated = false
            for item in parsed {
                let previous = envCards[item.key]
                let entryChanged = (previous != item.entry)
                if entryChanged {
                    anyMutated = true
                    envCards[item.key] = item.entry
                }
                let prevLifecycle = transportLifecycles[item.key]
                let lifecycleChanged = prevLifecycle == nil
                    || prevLifecycle?.appliedSeq != item.entry.appliedSeq
                    || prevLifecycle?.updatedMs != item.entry.updatedMs
                    || prevLifecycle?.isDirect != item.entry.isDirect
                    || entryChanged
                if lifecycleChanged {
                    transportLifecycles[item.key] = TransportLifecycleEntry(
                        record: item.lifecycle,
                        isDirect: item.entry.isDirect,
                        appliedSeq: item.entry.appliedSeq,
                        updatedMs: item.entry.updatedMs,
                        transportEnvironmentID: environmentID
                    )
                    if item.entry.isDirect {
                        // Direct paired transport uniquely and unconditionally beats every relayed copy.
                        winners.append((item.key, item.lifecycle))
                    } else {
                        relayedKeysToResolve.append(item.key)
                    }
                }
                if trackingBaseline, let rawJSON = item.rawJSON, activeRawMap[item.key] != rawJSON {
                    if let old = activeRawMap[item.key] {
                        rawBytes = max(0, rawBytes - old.utf8.count)
                    }
                    rawBytes += rawJSON.utf8.count
                    if rawBytes > LiveCardCursorStore.maxBaselineBytes {
                        baselineOverflowedEnvs.insert(environmentID)
                        baselineRawCardJSONByEnv.removeValue(forKey: environmentID)
                        baselineRawCardBytesByEnv.removeValue(forKey: environmentID)
                        activeRawMap.removeAll()
                        trackingBaseline = false
                    } else {
                        activeRawMap[item.key] = rawJSON
                    }
                }
                let progressed = previous == nil
                    || item.entry.appliedSeq != previous?.appliedSeq
                    || item.entry.summary.runState != previous?.summary.runState
                    || item.entry.summary.status != previous?.summary.status
                    || item.entry.activeRunID != previous?.activeRunID
                    || item.entry.updatedMs > (previous?.updatedMs ?? 0)
                if progressed {
                    let rawID = HostScopedThreadID.rawThreadID(from: item.key)
                    let targetEnv = item.entry.summary.machineID.isEmpty ? environmentID : item.entry.summary.machineID
                    changed.append((environmentID: targetEnv, rawThreadID: rawID))
                }
            }
            cardsByEnv[environmentID] = envCards
            lifecyclesByTransportAndScoped[environmentID] = transportLifecycles
            if trackingBaseline {
                baselineRawCardJSONByEnv[environmentID] = activeRawMap
                baselineRawCardBytesByEnv[environmentID] = rawBytes
            }
            for key in relayedKeysToResolve {
                if let winner = winningLifecycleLocked(forScopedID: key) {
                    winners.append((key, winner.record))
                }
            }
            return (changed, winners, anyMutated)
        }
        for winner in winningLifecycles {
            threadList.recordLifecycle(winner.record, forScopedID: winner.scopedID)
        }
        return (changedThreads, didMutateWorkspace)
    }

    @discardableResult
    private func handleInboxFrame(
        _ root: [String: Any],
        environmentID: String,
        machineNameLookup: (String) -> String
    ) -> Bool {
        let itemsArr = (root["items"] as? [[String: Any]]) ?? []
        let completedItems: [[String: Any]]? = lock.withLock {
            guard let part = root["part"] as? [String: Any] else {
                pendingInboxParts.removeValue(forKey: environmentID)
                return itemsArr
            }
            let snapshotID = (part["snapshotId"] as? String) ?? ""
            let index = (part["index"] as? Int) ?? -1
            let last = (part["last"] as? Bool) ?? false
            var accumulator: PendingInboxParts
            if index == 0 {
                accumulator = PendingInboxParts(snapshotID: snapshotID, nextIndex: 1, items: itemsArr)
            } else if var existing = pendingInboxParts[environmentID],
                      existing.snapshotID == snapshotID,
                      existing.nextIndex == index {
                existing.items.append(contentsOf: itemsArr)
                existing.nextIndex = index + 1
                accumulator = existing
            } else {
                pendingInboxParts.removeValue(forKey: environmentID)
                return nil
            }
            if last {
                pendingInboxParts.removeValue(forKey: environmentID)
                return accumulator.items
            }
            pendingInboxParts[environmentID] = accumulator
            return nil
        }

        guard let completedItems else { return false }
        let envName = lock.withLock { hostLabelsByEnv[environmentID] } ?? machineNameLookup(environmentID)
        let nowMs = Int64(Date().timeIntervalSince1970 * 1000.0)
        var projected: [InboxDecisionItem] = []
        var metas: [InboxResolutionMeta] = []
        for obj in completedItems {
            let status = ((obj["status"] as? String) ?? "open").lowercased()
            guard status == "open" else { continue }
            if let (item, meta) = parseDecisionItem(obj, environmentID: environmentID, envName: envName, nowMs: nowMs) {
                projected.append(item)
                metas.append(meta)
            }
        }
        let changed: Bool = lock.withLock {
            let previous = inboxByEnv[environmentID]
            let didChange = (previous != projected)
            inboxByEnv[environmentID] = projected
            inboxMetaByID = inboxMetaByID.filter { $0.value.environmentID != environmentID }
            for meta in metas {
                inboxMetaByID[meta.itemID] = meta
                if !meta.requestID.isEmpty {
                    inboxMetaByID[meta.requestID] = meta
                }
            }
            return didChange
        }
        if changed {
            GoatCoreLog.info("Inbox updated env=\(environmentID) openItems=\(projected.count)")
        }
        return changed
    }
}
