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
        guard let frameType = root["type"] as? String else { return }
        onInboundActivity?(environmentID)
        if groupsAndJobs.takeSheetFrame(frameType, root: root, environmentID: environmentID) { return }
        if mainListFills.reads.take(frameType, root: root) { return }
        if let subID = root["subId"] as? String, subID.hasPrefix(Self.upgradeSubIDPrefix) { beginUpgradeAnswer(subID: subID, environmentID: environmentID) }
        if let stale = fleetPages.checkStaleCardsSubID(frameType: frameType, root: root, environmentID: environmentID), stale.shouldIgnore {
            if let subToUnsub = stale.subIDToUnsubscribe { onFleetPageOneShotCompleted?(environmentID, socketID, subToUnsub) }
            return
        }
        let routed = HostFrameRouter.route(rawJSON: rawJSON, preParsedRoot: root, environmentID: environmentID, socketID: socketID)
        if frameType != "phone_hello" {
            memory.handle(frameType, root: root, environmentID: environmentID, socketID: socketID)
            livePreview.handleFrame(frameType, root: root, environmentID: environmentID, routed: routed)
        }
        threadList.facts.record(frameType: frameType, root: root, environmentID: environmentID,
                                terminalNodeID: botSettings.terminalOutput.remoteNodeID(forSubID: root["subId"] as? String))
        var workspaceChanged = botSettings.handleFrame(frameType, root: root, rawJSON: rawJSON, environmentID: environmentID)
        var workspaceUrgent = (frameType == "bot_changed" || frameType == "bot_removed") && workspaceChanged
        var changedThreadsToNotify: [(environmentID: String, rawThreadID: String)] = []
        var cardsCaughtUpEnv: String?
        if frameType == "settings" {
            threadList.updateSettings(from: root, environmentID: environmentID)
            if catalog.updateAccountSettings(from: root, environmentID: environmentID) { workspaceChanged = true }
        }

        switch frameType {
        case "phone_hello":
            handlePhoneHelloFrame(root, environmentID: environmentID, socketID: socketID)
            threadList.beginConnection(environmentID: environmentID, socketID: socketID)
            workspaceChanged = true; workspaceUrgent = true
        case "projects":
            let cardsUpdated = handleProjectsFrame(root, environmentID: environmentID)
            if cardsUpdated || catalog.updateProjects(from: root, environmentID: environmentID) { workspaceChanged = true }
        case "providers":
            let catalogUpdated = catalog.updateProviders(from: root, environmentID: environmentID)
            let driversUpdated = threadList.updateProviders(from: root, environmentID: environmentID)
            let targetEnv = LiveHostCatalogStore.nonEmpty((root["machine"] as? [String: Any])?["nodeId"]) ?? environmentID
            if driversUpdated {
                backPatchProviderDrivers(for: targetEnv)
                if targetEnv != environmentID { backPatchProviderDrivers(for: environmentID) }
            }
            if targetEnv == environmentID {
                receiveProviderAccounts(root, environmentID: environmentID, socketID: socketID, label: machineNameLookup(environmentID))
            }
            if catalogUpdated { onProvidersUpdated?(targetEnv) }
            if catalogUpdated || driversUpdated { workspaceChanged = true }
        case "fleet":
            if catalog.updateFleet(from: root, transportEnvironmentID: environmentID) { onOfflineSummaryInvalidated?(); workspaceChanged = true }
        case "fleet_summary":
            if catalog.updateFleetSummary(from: root, transportEnvironmentID: environmentID) { workspaceChanged = true }
        case "fleet_delta":
            if catalog.updateFleetDelta(from: root, transportEnvironmentID: environmentID) { onOfflineSummaryInvalidated?(); workspaceChanged = true }
        case "bot_upsert":
            if botSettings.handleFrame("bot_changed", root: root, rawJSON: rawJSON, environmentID: environmentID) {
                workspaceChanged = true; workspaceUrgent = true
            }
        case "bot_delete":
            if botSettings.handleFrame("bot_removed", root: root, rawJSON: rawJSON, environmentID: environmentID) {
                workspaceChanged = true; workspaceUrgent = true
            }
        case "bot_profiles":
            let list = (root["bots"] as? [[String: Any]]) ?? (root["profiles"] as? [[String: Any]]) ?? []
            for botObj in list { botSettings.upsertBotProfileObject(environmentID: environmentID, botObject: botObj) }
            if !list.isEmpty { workspaceChanged = true; workspaceUrgent = true }
        case "host_status":
            let caps = threadList.updateHostStatus(from: root, environmentID: environmentID)
            let pool = catalog.updatePoolOwner(from: root, environmentID: environmentID)
            let tabs = catalog.updateBotChatTabsSupport(from: root, environmentID: environmentID)
            let pages = fleetPages.updateCapabilitiesFromHostStatus(root, environmentID: environmentID)
            if (root["push"] as? Bool) == true {
                lock.withLock { pushCoalesceSupportedByEnv[environmentID] = true }
                onPushCapabilityAdvertised?(environmentID, socketID)
            }
            if pool { onHostStatusPoolOwnerUpdated?(environmentID, catalog.poolOwner(for: environmentID)) }
            let jobs = groupsAndJobs.updateJobSupport(root, environmentID: environmentID, socketID: socketID)
            if caps || pool || tabs || pages || jobs { workspaceChanged = true }
            readsReady(environmentID: environmentID, socketID: socketID)
        case "group_rollups":
            if fleetPages.mayCountGroups(for: environmentID), groupsAndJobs.applyRollups(root, rawJSON: rawJSON, environmentID: environmentID, catalog: catalog) { groupCountsChanged(); workspaceChanged = true }
        case "external_jobs":
            if groupsAndJobs.applyJobs(rawJSON: rawJSON, environmentID: environmentID) { workspaceChanged = true }
        case "cards_reset":
            handleCardsResetFrame(root, environmentID: environmentID); workspaceChanged = true
        case "card_changed":
            if let card = root["card"] as? [String: Any] {
                groupsAndJobs.noteAnswered(scopedCardIDs([card], environmentID: environmentID), environmentID: environmentID)
                let cards = mainListFills.reads.note([card], subID: root["subId"] as? String, environmentID: environmentID,
                                                     scopedIDs: scopedCardIDs([card], environmentID: environmentID))
                let outcome = upsertCardsWithChangeStatus(cards, environmentID: environmentID, machineNameLookup: machineNameLookup)
                changedThreadsToNotify = outcome.changedThreads
                if outcome.didMutateWorkspace { workspaceChanged = true }
            }
        case "cards_changed":
            if let cards = root["cards"] as? [[String: Any]], !cards.isEmpty {
                groupsAndJobs.noteAnswered(scopedCardIDs(cards, environmentID: environmentID), environmentID: environmentID)
                let current = mainListFills.reads.note(cards, subID: root["subId"] as? String, environmentID: environmentID,
                                                       scopedIDs: scopedCardIDs(cards, environmentID: environmentID))
                let outcome = upsertCardsWithChangeStatus(current, environmentID: environmentID, machineNameLookup: machineNameLookup)
                changedThreadsToNotify = outcome.changedThreads
                if outcome.didMutateWorkspace { workspaceChanged = true }
            }
        case "card_removed":
            if handleCardRemovedFrame(root, environmentID: environmentID) { workspaceChanged = true }
        case "card_page":
            let outcome = fleetPages.receiveCardPageFrame(root: root, environmentID: environmentID)
            if outcome.becamePartial {
                cardCursorStore.clear(environmentID: environmentID)
                rpcSession.updateSubscriptionCursor(environmentID: environmentID, topic: "subscribe_cards", cursor: nil)
            }
            if let completedSubID = outcome.completedOneShotSubID { onFleetPageOneShotCompleted?(environmentID, socketID, completedSubID) }
            if outcome.changed { workspaceChanged = true }
        case "cards_caught_up":
            if threadList.finishCatchUp(environmentID: environmentID) { workspaceChanged = true }
            // An old host may never send its status.
            if !waitingReads.isReady(environmentID, socketID: socketID) { readsReady(environmentID: environmentID, socketID: socketID) }
            if dropUnansweredCards(root, environmentID: environmentID) { workspaceChanged = true }
            if handleCardsCaughtUpFrame(root, environmentID: environmentID) {
                workspaceChanged = true; workspaceUrgent = true; cardsCaughtUpEnv = environmentID
            }
        case "inbox":
            if handleInboxFrame(root, environmentID: environmentID, machineNameLookup: machineNameLookup) {
                workspaceChanged = true; workspaceUrgent = true
            }
        case "thread_event", "thread_event_batch", "thread_reset", "thread_caught_up", "item_started":
            if let (targetEnv, rawThreadID) = Self.extractThreadFrameTarget(from: root, environmentID: environmentID) {
                if frameType == "thread_event", let line = root["line"] as? [String: Any] {
                    registerInlineRequestTargets(in: [line], environmentID: targetEnv, rawThreadID: rawThreadID)
                } else if frameType == "thread_event_batch", let lines = root["lines"] as? [[String: Any]] {
                    registerInlineRequestTargets(in: lines, environmentID: targetEnv, rawThreadID: rawThreadID)
                } else if frameType == "thread_reset" {
                    promptSuggestionStore.update(environmentID: targetEnv, threadID: rawThreadID, suggestion: nil)
                } else if frameType == "thread_caught_up", let subID = root["subId"] as? String {
                    threadWork.caughtUp(environmentID: targetEnv, transportID: environmentID, threadID: rawThreadID, subID: subID)
                }
                onThreadChanged?(targetEnv, rawThreadID)
            }
        case "thread_live_work":
            if let (targetEnv, rawThreadID) = Self.extractThreadFrameTarget(from: root, environmentID: environmentID) {
                threadWork.apply(frameJSON: rawJSON, environmentID: targetEnv, threadID: rawThreadID)
            }
        case "notification_dismissed":
            handleNotificationDismissedFrame(root, environmentID: environmentID, socketID: socketID)
        case "phone_alert":
            handlePhoneAlertFrame(root, environmentID: environmentID, socketID: socketID)
        case "push_seal_key":
            if let answer = HostPushSealKeyAnswer(root: root) { onPushSealKey?(environmentID, socketID, answer) }
        case "temporary_web_session_alert":
            handleTemporaryWebSessionAlertFrame(root, environmentID: environmentID)
        case "prompt_suggestion":
            if let (targetEnv, rawThreadID) = Self.extractThreadFrameTarget(from: root, environmentID: environmentID) {
                let before = promptSuggestionStore.suggestion(environmentID: targetEnv, threadID: rawThreadID)
                handlePromptSuggestionFrame(root, environmentID: environmentID)
                let after = promptSuggestionStore.suggestion(environmentID: targetEnv, threadID: rawThreadID)
                if after != before {
                    onPromptSuggestionUpdated?(targetEnv, rawThreadID, after)
                }
            } else {
                handlePromptSuggestionFrame(root, environmentID: environmentID)
            }
        case "error":
            let code = (root["code"] as? String) ?? "unknown", msg = (root["message"] as? String) ?? ""
            let reqID = (root["reqId"] as? String) ?? "", subID = (root["subId"] as? String) ?? ""
            if !subID.isEmpty, fleetPages.removeOneShotRead(environmentID: environmentID, subID: subID) {
                onFleetPageOneShotCompleted?(environmentID, socketID, subID)
            }
            GoatCoreLog.warning("Host error frame env=\(environmentID) code=\(code) reqId=\(reqID) subId=\(subID) msg=\(msg)")
        default:
            if let routed { dispatchExtendedLiveHostFrame(routed: routed, root: root, environmentID: environmentID) }
        }

        if let routed { onHostFrameRouted?(routed) }
        if workspaceChanged {
            bumpWorkspaceDataRevision()
            if workspaceUrgent, let urgent = onWorkspaceChangedUrgent { urgent() }
            else if let burst = onWorkspaceChangedBurst { burst() }
            else { onWorkspaceChanged?() }
        }
        if let cardsCaughtUpEnv { onCardsCaughtUp?(cardsCaughtUpEnv) }
        if ["fleet", "fleet_delta", "fleet_summary", "card_changed", "cards_changed"].contains(frameType) { wakeWaitingReads(environmentID: environmentID) }
        if ["cards_caught_up", "group_rollups", "fleet", "fleet_delta"].contains(frameType) { onMainListDue?(environmentID, frameType == "cards_caught_up") }
        for changed in changedThreadsToNotify where shouldNotifyCardThreadChanged?(changed.environmentID, changed.rawThreadID) ?? true {
            onThreadChanged?(changed.environmentID, changed.rawThreadID)
        }
    }

    private func handlePhoneHelloFrame(_ root: [String: Any], environmentID: String, socketID: String) {
        let reportedEnv = (root["environmentId"] as? String) ?? ""
        let label = (root["label"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        GoatCoreLog.info("Received phone_hello env=\(environmentID) reportedEnv=\(reportedEnv) label=\(label)")
        if !label.isEmpty { lock.withLock { hostLabelsByEnv[environmentID] = label } }
        if let phoneID = (root["phoneId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), !phoneID.isEmpty {
            lock.withLock { phoneIDByEnv[environmentID] = phoneID }
        }
        if let nodeID = (root["nodeId"] as? String) ?? (reportedEnv.isEmpty ? nil : reportedEnv),
           MobileWireRoutingBridge.isValidHostEnvironmentID(nodeID) {
            catalog.recordLocalNodeID(nodeID, forTransport: environmentID)
            botSettings.runtimeStore.recordLocalNodeID(nodeID, forTransport: environmentID)
        }
        let helloObj = root["hello"] as? [String: Any]
        let capabilities = ((root["capabilities"] as? [String]) ?? (helloObj?["capabilities"] as? [String]) ?? [])
            .map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
        let supportsPush = capabilities.contains("push/1")
        lock.withLock {
            phoneAlertsSupportedByEnv[environmentID] = capabilities.contains("phone_alerts/1")
            if capabilities.contains(SealedPushProvisioner.capability) { pushSealSupportedEnvs.insert(environmentID) }
            else { pushSealSupportedEnvs.remove(environmentID) }
            pushCoalesceSupportedByEnv[environmentID] = supportsPush
        }
        fleetPages.updateCapabilitiesFromPhoneHello(capabilities, environmentID: environmentID, socketID: socketID)
        _ = catalog.updateBotChatTabsSupport(from: root, environmentID: environmentID)
        if let pushObj = root["push"] as? [String: Any],
           let baseURL = (pushObj["baseUrl"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyFrameValue,
           let accountID = (pushObj["accountId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyFrameValue {
            let entitlement = (pushObj["entitlement"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
            onPushTargetUpdated?(environmentID, HostPushTarget(baseURL: baseURL, accountID: accountID, entitlement: entitlement))
        }
        // What a host counted before means nothing once it says that it does not count.
        if fleetPages.mayCountGroups(for: environmentID) { groupsAndJobs.refreshGroups(catalog: catalog) }
        else { groupsAndJobs.resetRollups(environmentID: environmentID, nodeID: nil, catalog: catalog) }
        groupCountsChanged()
        onPhoneHello?(environmentID, socketID)
        if supportsPush { onPushCapabilityAdvertised?(environmentID, socketID) }
        memory.handle("phone_hello", root: root, environmentID: environmentID, socketID: socketID)
        livePreview.handleFrame("phone_hello", root: root, environmentID: environmentID)
        memory.notifyAccessChanged(environmentID)
    }

    private func handleCardsResetFrame(_ root: [String: Any], environmentID: String) {
        groupsAndJobs.noteListReset(environmentID: environmentID)
        let rawRemoteNode = ((root["machine"] as? [String: Any])?["nodeId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        if rawRemoteNode.isEmpty {
            mainListFills.stop(environmentID: environmentID)
            mainListFills.forgetRead(environmentID: environmentID)
        }
        let kept = rowsToKeep(root, environmentID: environmentID)
        let canonicalRemote = rawRemoteNode.isEmpty ? "" : (catalog.transportEnvironmentID(forLocalNodeID: rawRemoteNode) ?? rawRemoteNode)
        if !canonicalRemote.isEmpty, root["reason"] as? String == "thread_missing" { mainListFills.forgetMachine(canonicalRemote) }
        let (removedKeys, surviving, remainingRawCards): ([String], [(scopedID: String, record: LiveThreadCardLifecycleRecord)], [String]?) = lock.withLock {
            var removed: [String] = []
            if canonicalRemote.isEmpty {
                let cards = cardsByEnv.removeValue(forKey: environmentID) ?? [:]
                removed = cards.keys.filter { !kept.contains($0) }
                if !kept.isEmpty { cardsByEnv[environmentID] = cards.filter { kept.contains($0.key) } }
                lifecyclesByTransportAndScoped[environmentID] = lifecyclesByTransportAndScoped[environmentID]?.filter { kept.contains($0.key) }
                baselineRawCardJSONByEnv.removeValue(forKey: environmentID)
                baselineRawCardBytesByEnv.removeValue(forKey: environmentID)
                baselineOverflowedEnvs.remove(environmentID)
                cardsCaughtUpEnvs.remove(environmentID)
            } else {
                if let current = cardsByEnv[environmentID] {
                    removed = current.filter { [canonicalRemote, rawRemoteNode].contains($0.value.summary.machineID) && !kept.contains($0.key) }.map(\.key)
                    for key in removed { cardsByEnv[environmentID]?[key] = nil }
                }
                if var transportLife = lifecyclesByTransportAndScoped.removeValue(forKey: environmentID) {
                    for key in removed { transportLife.removeValue(forKey: key) }
                    lifecyclesByTransportAndScoped[environmentID] = transportLife
                }
                if !baselineOverflowedEnvs.contains(environmentID), var rawMap = baselineRawCardJSONByEnv.removeValue(forKey: environmentID) {
                    var byteCount = baselineRawCardBytesByEnv[environmentID] ?? 0
                    for key in removed { if let dropped = rawMap.removeValue(forKey: key) { byteCount = max(0, byteCount - dropped.utf8.count) } }
                    baselineRawCardJSONByEnv[environmentID] = rawMap; baselineRawCardBytesByEnv[environmentID] = byteCount
                }
            }
            let survivors = removed.compactMap { scoped in winningLifecycleLocked(forScopedID: scoped).map { (scoped, $0.record) } }
            let rawSnap: [String]? = (canonicalRemote.isEmpty || baselineOverflowedEnvs.contains(environmentID)) ? nil : Array((baselineRawCardJSONByEnv[environmentID] ?? [:]).values)
            return (removed, survivors, rawSnap)
        }
        if canonicalRemote.isEmpty {
            cardCursorStore.clear(environmentID: environmentID)
            fleetPages.reset(environmentID: environmentID, nodeID: nil)
            rpcSession.updateSubscriptionCursor(environmentID: environmentID, topic: "subscribe_cards", cursor: nil)
        } else {
            fleetPages.reset(environmentID: environmentID, nodeID: rawRemoteNode)
            let updatedCursor = cardCursorStore.removeRemote(environmentID: environmentID, remoteNodeID: rawRemoteNode, remainingRawCards: remainingRawCards)
            rpcSession.updateSubscriptionCursor(environmentID: environmentID, topic: "subscribe_cards", cursor: updatedCursor)
        }
        groupsAndJobs.resetRollups(environmentID: environmentID, nodeID: rawRemoteNode.nonEmptyFrameValue, catalog: catalog)
        groupCountsChanged()
        let survivorKeys = Set(surviving.map(\.scopedID))
        for key in removedKeys where !survivorKeys.contains(key) { threadList.removeLifecycle(forScopedID: key) }
        for item in surviving { threadList.recordLifecycle(item.record, forScopedID: item.scopedID) }
        if !rawRemoteNode.isEmpty { mainListFills.restart(environmentID: environmentID, nodeID: rawRemoteNode, machineID: canonicalRemote) }
    }

    private func handleCardRemovedFrame(_ root: [String: Any], environmentID: String) -> Bool {
        guard let threadID = (root["threadId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), !threadID.isEmpty else { return false }
        let rawTargetEnv = ((root["machine"] as? [String: Any])?["nodeId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyFrameValue
        let canonicalEnv = rawTargetEnv.flatMap { catalog.transportEnvironmentID(forLocalNodeID: $0) } ?? rawTargetEnv ?? environmentID
        let scoped = HostScopedThreadID.format(environmentID: canonicalEnv, threadID: threadID)
        mainListFills.reads.noteRemoved(scoped, environmentID: environmentID)
        mainListFills.forgetUnreported([scoped])
        defer { if lock.withLock({ !cardsByEnv.values.contains { $0[scoped] != nil } }) { onCardsRemoved?([scoped]) } }
        let survivingWinner: LiveThreadCardLifecycleRecord? = lock.withLock {
            _ = cardsByEnv[environmentID]?.removeValue(forKey: scoped)
            _ = lifecyclesByTransportAndScoped[environmentID]?.removeValue(forKey: scoped)
            if !baselineOverflowedEnvs.contains(environmentID), var rawMap = baselineRawCardJSONByEnv.removeValue(forKey: environmentID) {
                var byteCount = baselineRawCardBytesByEnv[environmentID] ?? 0
                if let dropped = rawMap.removeValue(forKey: scoped) { byteCount = max(0, byteCount - dropped.utf8.count) }
                if let rawTargetEnv, rawTargetEnv != canonicalEnv, let droppedLegacy = rawMap.removeValue(forKey: HostScopedThreadID.format(environmentID: rawTargetEnv, threadID: threadID)) {
                    byteCount = max(0, byteCount - droppedLegacy.utf8.count)
                }
                baselineRawCardJSONByEnv[environmentID] = rawMap; baselineRawCardBytesByEnv[environmentID] = byteCount
            }
            if let rawTargetEnv, rawTargetEnv != canonicalEnv {
                let legacyScoped = HostScopedThreadID.format(environmentID: rawTargetEnv, threadID: threadID)
                _ = cardsByEnv[environmentID]?.removeValue(forKey: legacyScoped)
                _ = lifecyclesByTransportAndScoped[environmentID]?.removeValue(forKey: legacyScoped)
            }
            return winningLifecycleLocked(forScopedID: scoped)?.record
        }
        if let survivingWinner { threadList.recordLifecycle(survivingWinner, forScopedID: scoped) }
        else { threadList.removeLifecycle(forScopedID: scoped); catalog.setComposerConfigBaseline(nil, forScopedThread: scoped) }
        return true
    }

    private func handleCardsCaughtUpFrame(_ root: [String: Any], environmentID: String) -> Bool {
        let (count, rawBaselineCards, wasAlreadyCaughtUp): (Int, [String]?, Bool) = lock.withLock {
            let inserted = cardsCaughtUpEnvs.insert(environmentID).inserted
            let cardCount = cardsByEnv[environmentID]?.count ?? 0
            let rawCards: [String]? = baselineOverflowedEnvs.contains(environmentID) ? nil : Array((baselineRawCardJSONByEnv[environmentID] ?? [:]).values)
            return (cardCount, rawCards, !inserted)
        }
        if fleetPages.hasPartialCoverage(for: environmentID) || fleetPages.supportsZeroIdle(for: environmentID) {
            cardCursorStore.clear(environmentID: environmentID)
            rpcSession.updateSubscriptionCursor(environmentID: environmentID, topic: "subscribe_cards", cursor: nil)
        } else if let cursorObj = root["cursor"] as? [String: Any],
                  let nextCursor = cardCursorStore.recordCaughtUp(
                      environmentID: environmentID, cursorObject: cursorObj,
                      isDelta: (root["delta"] as? Bool) == true, rawCardsForAtomicBaseline: rawBaselineCards
                  ) {
            rpcSession.updateSubscriptionCursor(environmentID: environmentID, topic: "subscribe_cards", cursor: nextCursor)
        }
        guard !wasAlreadyCaughtUp else { return false }
        GoatCoreLog.info("Cards caught up env=\(environmentID) count=\(count)")
        onOfflineSummaryInvalidated?()
        return true
    }

    private func handleNotificationDismissedFrame(_ root: [String: Any], environmentID: String, socketID: String) {
        guard let threadID = (root["threadId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), !threadID.isEmpty,
              let seq = LiveGoatCoreClientProjections.uint64Value(root["sequence"]),
              let rawReason = (root["reason"] as? String)?.lowercased(),
              let reason = HostNotificationDismissEvent.Reason(rawValue: rawReason) else { return }
        let requestID = (root["requestId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyFrameValue
        let openAsks = UInt32(clamping: LiveGoatCoreClientProjections.uint64Value(root["threadOpenAsks"]) ?? 0)
        let badgeCount = LiveGoatCoreClientProjections.uint64Value(root["badgeCount"]).map { UInt32(clamping: $0) }
        onNotificationDismissed?(environmentID, socketID, HostNotificationDismissEvent(
            environmentID: environmentID, sequence: seq, threadID: threadID, requestID: requestID,
            reason: reason, threadOpenAsks: openAsks, badgeCount: badgeCount
        ))
    }

    private static func extractThreadFrameTarget(from root: [String: Any], environmentID: String) -> (environmentID: String, rawThreadID: String)? {
        guard let rawThreadID = (root["threadId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), !rawThreadID.isEmpty else { return nil }
        let remoteNode = ((root["machine"] as? [String: Any])?["nodeId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyFrameValue
        let targetEnv = remoteNode.flatMap { MobileWireRoutingBridge.isValidHostEnvironmentID($0) ? $0 : nil } ?? environmentID
        return (targetEnv, rawThreadID)
    }

    private func handlePhoneAlertFrame(_ root: [String: Any], environmentID: String, socketID: String) {
        guard let event = HostPhoneAlertEvent.parse(from: root, environmentID: environmentID) else { return }
        // A copy for the phone itself follows a push that failed, under the same event id.
        let dedupKey = "\(environmentID)\u{0000}\(event.eventID)\u{0000}\(event.viaPush)"
        let (accepted, handler): (Bool, (@Sendable (String, String, HostPhoneAlertEvent) -> Void)?) = lock.withLock {
            guard seenPhoneAlertKeys.insert(dedupKey).inserted else { return (false, nil) }
            seenPhoneAlertOrder.append(dedupKey)
            if seenPhoneAlertOrder.count > Self.maxAlertDedupEntries { seenPhoneAlertKeys.remove(seenPhoneAlertOrder.removeFirst()) }
            if let existing = _onPhoneAlert { return (true, existing) }
            bufferedPhoneAlerts.append((environmentID, socketID, event))
            if bufferedPhoneAlerts.count > Self.maxBufferedPhoneAlerts { bufferedPhoneAlerts.removeFirst(bufferedPhoneAlerts.count - Self.maxBufferedPhoneAlerts) }
            return (true, nil)
        }
        guard accepted else { return }
        handler?(environmentID, socketID, event)
        NotificationCenter.default.post(name: .goatLivePhoneAlert, object: nil, userInfo: ["event": event])
    }

    private func handleTemporaryWebSessionAlertFrame(_ root: [String: Any], environmentID: String) {
        let payload = (root["alert"] as? [String: Any]) ?? root
        let str: (String) -> String? = { (payload[$0] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyFrameValue }
        guard let sessionID = str("sessionId"), let origin = str("origin"), let createdAt = str("createdAt"), let expiresAt = str("expiresAt") else { return }
        let dedupKey = "\(environmentID)\u{0000}\(sessionID)"
        let accepted: Bool = lock.withLock {
            guard seenTempWebAlertKeys.insert(dedupKey).inserted else { return false }
            seenTempWebAlertOrder.append(dedupKey)
            if seenTempWebAlertOrder.count > Self.maxAlertDedupEntries { seenTempWebAlertKeys.remove(seenTempWebAlertOrder.removeFirst()) }
            return true
        }
        guard accepted else { return }
        let alert = HostTemporaryWebSessionAlertEvent(
            environmentID: environmentID, sessionID: sessionID, origin: origin,
            browserLabel: str("browserLabel"), ipRegion: str("ipRegion"), createdAt: createdAt, expiresAt: expiresAt
        )
        let handler: (@Sendable (String, HostTemporaryWebSessionAlertEvent) -> Void)? = lock.withLock {
            if let existing = _onTemporaryWebSessionAlert { return existing }
            bufferedTemporaryWebSessionAlerts.append((environmentID, alert))
            if bufferedTemporaryWebSessionAlerts.count > Self.maxBufferedPhoneAlerts {
                bufferedTemporaryWebSessionAlerts.removeFirst(bufferedTemporaryWebSessionAlerts.count - Self.maxBufferedPhoneAlerts)
            }
            return nil
        }
        handler?(environmentID, alert)
        NotificationCenter.default.post(name: .goatLiveTemporaryWebSessionAlert, object: nil, userInfo: ["alert": alert])
    }

    private func registerInlineRequestTargets(in lines: [[String: Any]], environmentID: String, rawThreadID: String) {
        for line in lines {
            if let reqID = (line["requestId"] as? String)?.nonEmptyFrameValue {
                recordThreadRequestTarget(requestID: reqID, environmentID: environmentID, threadID: rawThreadID)
            }
            if let nested = line["item"] as? [String: Any], let reqID = (nested["requestId"] as? String)?.nonEmptyFrameValue {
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
                let joinedTitle = proj.title ?? s.projectTitle, joinedRoot = proj.workspaceRoot ?? s.projectWorkspaceRoot
                guard joinedTitle != s.projectTitle || joinedRoot != s.projectWorkspaceRoot else { continue }
                anyCardChanged = true
                let updated = s.copying(projectName: joinedTitle ?? "", projectTitle: joinedTitle, projectWorkspaceRoot: joinedRoot)
                let nextMeta = LiveThreadCardMetadata(
                    projectID: entry.metadata.projectID, workspaceRoot: entry.metadata.workspaceRoot ?? joinedRoot,
                    currentBranch: entry.metadata.currentBranch, sideChatOfThreadID: entry.metadata.sideChatOfThreadID,
                    latestAnswerExcerpt: entry.metadata.latestAnswerExcerpt, activeRunStartedAt: entry.metadata.activeRunStartedAt,
                    engine: entry.metadata.engine, face: entry.metadata.face, workerOf: entry.metadata.workerOf
                )
                envCards[key] = CardEntry(
                    summary: updated, updatedMs: entry.updatedMs, appliedSeq: entry.appliedSeq, activeRunID: entry.activeRunID,
                    metadata: nextMeta, isDirect: entry.isDirect, transportEnvironmentID: entry.transportEnvironmentID, pinOrderKey: entry.pinOrderKey
                )
            }
            return anyCardChanged
        }
    }

    @discardableResult
    func upsertCards(_ cards: [[String: Any]], environmentID: String, machineNameLookup: (String) -> String) -> [(environmentID: String, rawThreadID: String)] {
        upsertCardsWithChangeStatus(cards, environmentID: environmentID, machineNameLookup: machineNameLookup).changedThreads
    }

    func upsertCardsWithChangeStatus(
        _ cards: [[String: Any]], environmentID: String, machineNameLookup: (String) -> String
    ) -> (changedThreads: [(environmentID: String, rawThreadID: String)], didMutateWorkspace: Bool) {
        let (cachedLabel, projects, trackAtomicBaseline) = lock.withLock {
            (hostLabelsByEnv[environmentID], projectsByEnv[environmentID] ?? [:], !baselineOverflowedEnvs.contains(environmentID))
        }
        let defaultName = cachedLabel ?? machineNameLookup(environmentID)
        var parsed: [(key: String, entry: CardEntry, lifecycle: LiveThreadCardLifecycleRecord, rawJSON: String?)] = []
        parsed.reserveCapacity(cards.count)
        var batchWithinBudget = trackAtomicBaseline, batchRawBytes = 0
        for obj in cards {
            guard let item = parseThreadCard(obj, environmentID: environmentID, defaultEnvName: defaultName, projects: projects) else { continue }
            var rawJSON: String?
            if batchWithinBudget {
                let encoded = LiveGoatCoreClientProjections.encodeJSON(obj)
                batchRawBytes += encoded.utf8.count
                if batchRawBytes > LiveCardCursorStore.maxBaselineBytes { batchWithinBudget = false } else { rawJSON = encoded }
            }
            parsed.append((item.key, item.entry, item.lifecycle, rawJSON))
        }
        guard !parsed.isEmpty else { return ([], false) }
        let (changedThreads, winningLifecycles, didMutateWorkspace) = lock.withLock {
            () -> ([(environmentID: String, rawThreadID: String)], [(scopedID: String, record: LiveThreadCardLifecycleRecord)], Bool) in
            var envCards = cardsByEnv.removeValue(forKey: environmentID) ?? [:]
            var transportLifecycles = lifecyclesByTransportAndScoped.removeValue(forKey: environmentID) ?? [:]
            var activeRawMap: [String: String] = [:], rawBytes = baselineRawCardBytesByEnv[environmentID] ?? 0, trackingBaseline = false
            if !batchWithinBudget {
                baselineOverflowedEnvs.insert(environmentID)
                baselineRawCardJSONByEnv.removeValue(forKey: environmentID)
                baselineRawCardBytesByEnv.removeValue(forKey: environmentID)
            } else if !baselineOverflowedEnvs.contains(environmentID) {
                activeRawMap = baselineRawCardJSONByEnv.removeValue(forKey: environmentID) ?? [:]
                trackingBaseline = true
            }
            var changed: [(environmentID: String, rawThreadID: String)] = []
            var winners: [(scopedID: String, record: LiveThreadCardLifecycleRecord)] = []; winners.reserveCapacity(parsed.count)
            var relayedKeys: [String] = [], anyMutated = false
            for item in parsed {
                let previous = envCards[item.key]
                let entryChanged = (previous != item.entry)
                if entryChanged { anyMutated = true; envCards[item.key] = item.entry }
                let prevLife = transportLifecycles[item.key]
                if prevLife == nil || prevLife?.appliedSeq != item.entry.appliedSeq || prevLife?.updatedMs != item.entry.updatedMs || prevLife?.isDirect != item.entry.isDirect || entryChanged {
                    transportLifecycles[item.key] = TransportLifecycleEntry(
                        record: item.lifecycle, isDirect: item.entry.isDirect, appliedSeq: item.entry.appliedSeq,
                        updatedMs: item.entry.updatedMs, transportEnvironmentID: environmentID
                    )
                    if item.entry.isDirect { winners.append((item.key, item.lifecycle)) } else { relayedKeys.append(item.key) }
                }
                if trackingBaseline, let rawJSON = item.rawJSON, activeRawMap[item.key] != rawJSON {
                    if let old = activeRawMap[item.key] { rawBytes = max(0, rawBytes - old.utf8.count) }
                    rawBytes += rawJSON.utf8.count
                    if rawBytes > LiveCardCursorStore.maxBaselineBytes {
                        baselineOverflowedEnvs.insert(environmentID)
                        baselineRawCardJSONByEnv.removeValue(forKey: environmentID); baselineRawCardBytesByEnv.removeValue(forKey: environmentID)
                        activeRawMap.removeAll(); trackingBaseline = false
                    } else { activeRawMap[item.key] = rawJSON }
                }
                if previous == nil || item.entry.appliedSeq != previous?.appliedSeq || item.entry.summary.runState != previous?.summary.runState
                    || item.entry.summary.status != previous?.summary.status || item.entry.activeRunID != previous?.activeRunID
                    || item.entry.updatedMs > (previous?.updatedMs ?? 0) {
                    let targetEnv = item.entry.summary.machineID.isEmpty ? environmentID : item.entry.summary.machineID
                    changed.append((environmentID: targetEnv, rawThreadID: HostScopedThreadID.rawThreadID(from: item.key)))
                }
            }
            cardsByEnv[environmentID] = envCards
            lifecyclesByTransportAndScoped[environmentID] = transportLifecycles
            if trackingBaseline { baselineRawCardJSONByEnv[environmentID] = activeRawMap; baselineRawCardBytesByEnv[environmentID] = rawBytes }
            for key in relayedKeys { if let winner = winningLifecycleLocked(forScopedID: key) { winners.append((key, winner.record)) } }
            return (changed, winners, anyMutated)
        }
        for winner in winningLifecycles { threadList.recordLifecycle(winner.record, forScopedID: winner.scopedID) }
        return (changedThreads, didMutateWorkspace)
    }

    @discardableResult
    private func handleInboxFrame(_ root: [String: Any], environmentID: String, machineNameLookup: (String) -> String) -> Bool {
        let itemsArr = (root["items"] as? [[String: Any]]) ?? []
        let unreadable = root["unreadable"] as? [String: Any]
        // Two subscriptions can send their parts at the same time.
        let partsKey = InboxClientMemory.isFreshList(root["subId"] as? String) ? InboxClientMemory.freshPartsKey(environmentID) : environmentID
        let completedItems: [[String: Any]]? = lock.withLock {
            guard let part = root["part"] as? [String: Any] else { pendingInboxParts.removeValue(forKey: partsKey); return itemsArr }
            let snapshotID = (part["snapshotId"] as? String) ?? "", index = (part["index"] as? Int) ?? -1, last = (part["last"] as? Bool) ?? false
            // Only a whole list or the last part may carry `unreadable` (C5-31); anything else is a broken snapshot.
            guard last || unreadable == nil else { pendingInboxParts.removeValue(forKey: partsKey); return nil }
            let acc: PendingInboxParts
            if index == 0 { acc = PendingInboxParts(snapshotID: snapshotID, nextIndex: 1, items: itemsArr) }
            else if var existing = pendingInboxParts[partsKey], existing.snapshotID == snapshotID, existing.nextIndex == index {
                existing.items.append(contentsOf: itemsArr); existing.nextIndex = index + 1; acc = existing
            } else { pendingInboxParts.removeValue(forKey: partsKey); return nil }
            if last { pendingInboxParts.removeValue(forKey: partsKey); return acc.items }
            pendingInboxParts[partsKey] = acc; return nil
        }
        guard let completedItems, let report = applyInboxList(completedItems, environmentID: environmentID) else { return false }
        let envName = lock.withLock { hostLabelsByEnv[environmentID] } ?? machineNameLookup(environmentID)
        let nowMs = Int64(Date().timeIntervalSince1970 * 1000.0)
        var projected: [InboxDecisionItem] = [], metas: [InboxResolutionMeta] = [], dismissible: Set<String> = []
        for obj in completedItems where ((obj["status"] as? String) ?? "open").lowercased() == "open" {
            if let (item, meta) = parseDecisionItem(obj, environmentID: environmentID, envName: envName, nowMs: nowMs) {
                projected.append(item); metas.append(meta)
                if LiveThreadListFacts.canDismiss(item, wire: obj) { dismissible.insert(item.id) }
            }
        }
        let changed: Bool = lock.withLock {
            let didChange = (inboxByEnv[environmentID] != projected)
            inboxByEnv[environmentID] = projected
            inboxMetasByEnv[environmentID] = Dictionary(metas.map { ($0.itemID, $0) }) { _, last in last }
            return didChange || report.changed
        }
        threadList.facts.recordInbox(dismissible: dismissible, environmentID: environmentID)
        let feedChanged = threadList.recordInboxFeed(LiveInboxFeedRecord(unreadable: unreadable, metas: metas), environmentID: environmentID)
        if let subID = root["subId"] as? String { InboxClientMemory.of(self).noteList(subID: subID) }
        if changed { GoatCoreLog.info("Inbox updated env=\(environmentID) openItems=\(projected.count)") }
        return changed || feedChanged
    }
}
