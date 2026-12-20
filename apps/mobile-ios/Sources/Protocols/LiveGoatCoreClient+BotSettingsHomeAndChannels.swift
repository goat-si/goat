import Foundation

/// Live `GoatCoreBotSettingsCalling` bindings for Home, Alerts, and Channels
/// (`subscribe_settings`, `update_settings`, `pool_primary_set`, `bot_channel`, `slack_channel`).
extension LiveGoatCoreClient {
    struct ResolvedBotSettingsHomeState {
        let supported: Bool
        let hasClaimCapableHost: Bool
        let resolutionKnown: Bool
        let homeID: String?
        let channelsTargetID: String?
        let channelsTargetHostStatusReceived: Bool
        let proactiveEnvironmentID: String?
        let targets: [SettingsBotHomeTarget]
    }

    func botSettingsMachineSnapshot() -> (
        order: [String],
        records: [String: PersistedPairedMachineRecord],
        activeID: String?,
        statuses: [String: MachineConnectionStatus]
    ) {
        lock.withLock {
            (machineOrder, pairedMachines, activeMachineID, connectionStatusByEnv)
        }
    }

    func botSettingsDisplayName(for environmentID: String, record: PersistedPairedMachineRecord?) -> String {
        if let hostLabel = frames.hostLabel(for: environmentID), !hostLabel.isEmpty {
            return hostLabel
        }
        if let display = record?.displayName.trimmingCharacters(in: .whitespacesAndNewlines), !display.isEmpty {
            return display
        }
        return environmentID
    }

    func requireConnectedBotSettingsEnvironment(_ environmentID: String) throws -> String {
        let state = botSettingsMachineSnapshot()
        guard state.records[environmentID] != nil, state.statuses[environmentID] == .online else {
            let label = botSettingsDisplayName(for: environmentID, record: state.records[environmentID])
            throw GoatCoreError.environmentOffline(environmentID: label)
        }
        return environmentID
    }

    func requireWritableBotSettingsEnvironment(_ environmentID: String, message: String) throws -> String {
        let state = botSettingsMachineSnapshot()
        let connected = state.records[environmentID] != nil && state.statuses[environmentID] == .online
        guard connected else {
            let label = botSettingsDisplayName(for: environmentID, record: state.records[environmentID])
            throw GoatCoreError.environmentOffline(environmentID: label)
        }
        let envSnap = frames.botSettings.snapshot(for: environmentID)
        guard envSnap.canWriteSettings(connected: connected) else {
            throw GoatCoreError.rpcFailure(message: message)
        }
        return environmentID
    }

    func requireOperableBotSettingsEnvironment(_ environmentID: String, message: String) throws -> String {
        let state = botSettingsMachineSnapshot()
        let connected = state.records[environmentID] != nil && state.statuses[environmentID] == .online
        guard connected else {
            let label = botSettingsDisplayName(for: environmentID, record: state.records[environmentID])
            throw GoatCoreError.environmentOffline(environmentID: label)
        }
        let envSnap = frames.botSettings.snapshot(for: environmentID)
        guard envSnap.canOperate(connected: connected) else {
            throw GoatCoreError.rpcFailure(message: message)
        }
        return environmentID
    }

    private func matchPairedEnvironmentID(
        _ candidate: String?,
        state: (order: [String], records: [String: PersistedPairedMachineRecord], activeID: String?, statuses: [String: MachineConnectionStatus])
    ) -> String? {
        guard let candidate = candidate?.trimmingCharacters(in: .whitespacesAndNewlines), !candidate.isEmpty else {
            return nil
        }
        if state.records[candidate] != nil {
            return candidate
        }
        return state.order.first(where: { state.records[$0]?.nodeID == candidate })
    }

    /// Single source of truth for GOAT Bot Home targeting across `loadBotSettingsHome`,
    /// `loadBotSettingsChannels`, and `performBotChannelOperation`. Never consults `activeMachineID`.
    func resolveBotSettingsHomeState() -> ResolvedBotSettingsHomeState {
        let state = botSettingsMachineSnapshot()
        var snapshotsByEnv: [String: LiveGoatCoreClientBotSettingsStore.EnvironmentSnapshot] = [:]
        var targets: [SettingsBotHomeTarget] = []
        targets.reserveCapacity(state.order.count)

        for envID in state.order {
            guard let rec = state.records[envID] else { continue }
            let connected = state.statuses[envID] == .online
            let envSnap = frames.botSettings.snapshot(for: envID)
            snapshotsByEnv[envID] = envSnap
            targets.append(SettingsBotHomeTarget(
                id: envID,
                label: botSettingsDisplayName(for: envID, record: rec),
                connected: connected,
                supportsHome: envSnap.supportsHome,
                supportsBot: envSnap.supportsBot,
                writable: envSnap.canWriteSettings(connected: connected)
            ))
        }

        guard !targets.isEmpty else {
            return ResolvedBotSettingsHomeState(
                supported: false,
                hasClaimCapableHost: false,
                resolutionKnown: true,
                homeID: nil,
                channelsTargetID: nil,
                channelsTargetHostStatusReceived: false,
                proactiveEnvironmentID: nil,
                targets: []
            )
        }

        let sortedByLabel: ([SettingsBotHomeTarget]) -> [SettingsBotHomeTarget] = { list in
            list.sorted { lhs, rhs in
                let cmp = lhs.label.localizedCaseInsensitiveCompare(rhs.label)
                if cmp != .orderedSame { return cmp == .orderedAscending }
                return lhs.id < rhs.id
            }
        }

        let claimTargets = targets.filter { snapshotsByEnv[$0.id]?.goatBotHomeCapability == true }
        let poolTargets = targets.filter { snapshotsByEnv[$0.id]?.poolBrainSupported == true }

        // 1. `goatBotHome` capability claims (RN `resolveGoatBotHome` + `pickGoatBotEnvironment`).
        if !claimTargets.isEmpty {
            let waitingOnSettings = claimTargets.contains { target in
                target.connected && snapshotsByEnv[target.id]?.settingsReceived != true
            }
            if waitingOnSettings {
                return ResolvedBotSettingsHomeState(
                    supported: true,
                    hasClaimCapableHost: true,
                    resolutionKnown: false,
                    homeID: nil,
                    channelsTargetID: nil,
                    channelsTargetHostStatusReceived: false,
                    proactiveEnvironmentID: nil,
                    targets: targets
                )
            }
            var winningClaim: GoatBotHomeClaim?
            for target in claimTargets {
                guard let snap = snapshotsByEnv[target.id], snap.settingsReceived, let claim = snap.goatBotHomeClaim else {
                    continue
                }
                if let current = winningClaim {
                    if GoatBotHomeClaim.compare(claim, current) > 0 {
                        winningClaim = claim
                    }
                } else {
                    winningClaim = claim
                }
            }
            if let winningClaim {
                let homeID = matchPairedEnvironmentID(winningClaim.environmentID, state: state) ?? winningClaim.environmentID
                let homeKnown = targets.contains(where: { $0.id == homeID })
                let channelsTargetID = homeKnown ? homeID : nil
                return ResolvedBotSettingsHomeState(
                    supported: true,
                    hasClaimCapableHost: true,
                    resolutionKnown: true,
                    homeID: homeID,
                    channelsTargetID: channelsTargetID,
                    channelsTargetHostStatusReceived: channelsTargetID.flatMap { snapshotsByEnv[$0]?.hostStatusReceived } ?? false,
                    proactiveEnvironmentID: homeKnown ? homeID : nil,
                    targets: targets
                )
            }
            // Unclaimed `goatBotHome` cluster: home is not chosen yet, candidate is first connected bot target by label.
            let candidate = sortedByLabel(claimTargets.filter { $0.connected && $0.supportsBot }).first?.id
            return ResolvedBotSettingsHomeState(
                supported: true,
                hasClaimCapableHost: true,
                resolutionKnown: true,
                homeID: nil,
                channelsTargetID: candidate,
                channelsTargetHostStatusReceived: candidate.flatMap { snapshotsByEnv[$0]?.hostStatusReceived } ?? false,
                proactiveEnvironmentID: nil,
                targets: targets
            )
        }

        // 2. Pool Brain (`host_status.poolBrain`, `crates/goat2-contracts/src/pool_brain.rs`).
        if !poolTargets.isEmpty {
            let orderedPool = poolTargets.filter(\.connected) + poolTargets.filter { !$0.connected }
            let rawPoolHome: String? = orderedPool.compactMap { target in
                let snap = snapshotsByEnv[target.id]
                return snap?.poolBrainPrimaryNodeID ?? snap?.poolBrainPrimarySetNodeID ?? snap?.fleetHomeNodeID
            }.first
            if let rawPoolHome {
                let matched = matchPairedEnvironmentID(rawPoolHome, state: state)
                let homeID = matched ?? rawPoolHome
                let homeKnown = matched != nil
                let channelsTargetID = homeKnown ? homeID : nil
                return ResolvedBotSettingsHomeState(
                    supported: true,
                    hasClaimCapableHost: false,
                    resolutionKnown: true,
                    homeID: homeID,
                    channelsTargetID: channelsTargetID,
                    channelsTargetHostStatusReceived: channelsTargetID.flatMap { snapshotsByEnv[$0]?.hostStatusReceived } ?? false,
                    proactiveEnvironmentID: homeKnown ? homeID : nil,
                    targets: targets
                )
            }
            let poolAnswering: String? = orderedPool.compactMap { target in
                matchPairedEnvironmentID(snapshotsByEnv[target.id]?.poolBrainAnsweringNodeID, state: state)
            }.first
            // No Pool primary: the device's saved or picked computer comes before the answering brain (P19K-02).
            if let chosen = goatBotSelection().chosenEnvironmentID {
                return deviceChosenHomeState(chosen, supported: true, state: state, snapshotsByEnv: snapshotsByEnv, targets: targets)
            }
            let channelsFallback = poolAnswering
                ?? sortedByLabel(poolTargets.filter { $0.connected && $0.supportsBot }).first?.id
            return ResolvedBotSettingsHomeState(
                supported: true,
                hasClaimCapableHost: false,
                resolutionKnown: true,
                homeID: nil,
                channelsTargetID: channelsFallback,
                channelsTargetHostStatusReceived: channelsFallback.flatMap { snapshotsByEnv[$0]?.hostStatusReceived } ?? false,
                proactiveEnvironmentID: nil,
                targets: targets
            )
        }

        // 3. Standard non-pool GOAT 2 hosts without `goatBotHome` capability: picker is unsupported (`supported: false`),
        //    but Fleet home (`fleetHomeNodeID`) or first connected bot machine by label governs Channels & Proactive.
        //    The device's saved or picked computer comes first (P19K-02).
        if let chosen = goatBotSelection().chosenEnvironmentID {
            return deviceChosenHomeState(chosen, supported: false, state: state, snapshotsByEnv: snapshotsByEnv, targets: targets)
        }
        let orderedAll = targets.filter(\.connected) + targets.filter { !$0.connected }
        let rawFleetHome: String? = orderedAll.compactMap { target in
            snapshotsByEnv[target.id]?.fleetHomeNodeID
        }.first
        if let rawFleetHome {
            let matched = matchPairedEnvironmentID(rawFleetHome, state: state)
            let homeID = matched ?? rawFleetHome
            let homeKnown = matched != nil
            let channelsTargetID = homeKnown ? homeID : nil
            return ResolvedBotSettingsHomeState(
                supported: false,
                hasClaimCapableHost: false,
                resolutionKnown: true,
                homeID: homeID,
                channelsTargetID: channelsTargetID,
                channelsTargetHostStatusReceived: channelsTargetID.flatMap { snapshotsByEnv[$0]?.hostStatusReceived } ?? false,
                proactiveEnvironmentID: homeKnown ? homeID : nil,
                targets: targets
            )
        }
        let fallbackHome = sortedByLabel(targets.filter { $0.connected && $0.supportsBot }).first?.id
            ?? sortedByLabel(targets.filter(\.connected)).first?.id
            ?? targets.first?.id
        return ResolvedBotSettingsHomeState(
            supported: false,
            hasClaimCapableHost: false,
            resolutionKnown: true,
            homeID: fallbackHome,
            channelsTargetID: fallbackHome,
            channelsTargetHostStatusReceived: fallbackHome.flatMap { snapshotsByEnv[$0]?.hostStatusReceived } ?? false,
            proactiveEnvironmentID: fallbackHome,
            targets: targets
        )
    }

    // MARK: - Home & Alerts

    /// RN pickMobileGoatBotEnvironment (goatBotHomeMode.ts:117-137): on hosts without Home claims the saved bot's
    /// computer, else the computer picked by hand, owns GOAT Bot even while it is offline. Nothing moves to another
    /// machine by itself: an offline choice shows as offline (Channels fail closed on it) and a choice that is not
    /// paired here resolves to no computer, as RN's lookup returns null. [supported] is the Pool case: its picker stays,
    /// and with no Pool primary set no computer is the current Home or the Proactive target; only Channels follow the
    /// device choice.
    private func deviceChosenHomeState(
        _ chosen: String,
        supported: Bool,
        state: (order: [String], records: [String: PersistedPairedMachineRecord], activeID: String?, statuses: [String: MachineConnectionStatus]),
        snapshotsByEnv: [String: LiveGoatCoreClientBotSettingsStore.EnvironmentSnapshot],
        targets: [SettingsBotHomeTarget]
    ) -> ResolvedBotSettingsHomeState {
        let matched = matchPairedEnvironmentID(chosen, state: state)
        return ResolvedBotSettingsHomeState(
            supported: supported,
            hasClaimCapableHost: false,
            resolutionKnown: true,
            homeID: supported ? nil : matched,
            channelsTargetID: matched,
            channelsTargetHostStatusReceived: matched.flatMap { snapshotsByEnv[$0]?.hostStatusReceived } ?? false,
            proactiveEnvironmentID: supported ? nil : matched,
            targets: targets
        )
    }

    public func loadBotSettingsHome() async throws -> SettingsBotHomeSnapshot {
        let resolved = resolveBotSettingsHomeState()
        return SettingsBotHomeSnapshot(
            supported: resolved.supported,
            homeID: resolved.homeID,
            targets: resolved.targets,
            resolutionKnown: resolved.resolutionKnown,
            proactiveEnvironmentID: resolved.proactiveEnvironmentID
        )
    }

    public func changeBotSettingsHome(environmentID: String) async throws {
        let envID = try requireWritableBotSettingsEnvironment(
            environmentID,
            message: "Permission required to change GOAT Bot home."
        )
        let state = botSettingsMachineSnapshot()
        let envSnap = frames.botSettings.snapshot(for: envID)
        guard envSnap.supportsHome else {
            throw GoatCoreError.rpcFailure(message: "This computer does not support changing GOAT Bot home.")
        }

        if envSnap.poolBrainSupported {
            let targetNodeID = state.records[envID]?.nodeID ?? envID
            let raw = try await performCanonicalRPC(
                environmentID: envID,
                method: "pool_primary_set",
                paramsJSON: LiveGoatCoreClientProjections.encodeJSON(["primary": targetNodeID]),
                clientRequestID: UUID().uuidString
            )
            if let root = LiveGoatCoreClientProjections.parseJSONObject(raw),
               let poolPrimary = root["poolPrimary"] as? [String: Any] {
                let reportedPrimary = LiveGoatCoreClientBotSettingsStore.parseNodeID(poolPrimary["primarySet"])
                let poolEnvIDs = state.order.filter { frames.botSettings.snapshot(for: $0).poolBrainSupported }
                frames.botSettings.updateHostReportedPoolPrimary(environmentIDs: poolEnvIDs, primarySet: reportedPrimary)
            }
            notifyWorkspaceChanged()
            return
        }

        // Claim-based (`goatBotHome` capability): match RN `planGoatBotHomeChange` + `writeGoatBotHomeChange`.
        let homeState = resolveBotSettingsHomeState()
        guard homeState.resolutionKnown else {
            throw GoatCoreError.rpcFailure(message: "GOAT Bot home is still loading. Try again.")
        }
        guard envSnap.supportsBot else {
            throw GoatCoreError.rpcFailure(message: "This computer cannot run GOAT Bot.")
        }

        let writableTargets = state.order.filter { candidateID in
            guard state.records[candidateID] != nil else { return false }
            let connected = state.statuses[candidateID] == .online
            let snap = frames.botSettings.snapshot(for: candidateID)
            return connected && snap.goatBotHomeCapability && snap.canWriteSettings(connected: connected)
        }
        guard writableTargets.contains(envID) else {
            throw GoatCoreError.rpcFailure(message: "Permission required to change GOAT Bot home.")
        }

        var observedMax = frames.botSettings.currentObservedMaxHomeClaim()
        for candidateID in state.order {
            if let claim = frames.botSettings.snapshot(for: candidateID).goatBotHomeClaim {
                if let existing = observedMax {
                    if GoatBotHomeClaim.compare(claim, existing) > 0 { observedMax = claim }
                } else {
                    observedMax = claim
                }
            }
        }
        let nextClaim = GoatBotHomeClaim.makeNext(
            environmentID: envID,
            nowMs: Int64(Date().timeIntervalSince1970 * 1000),
            observedMax: observedMax
        )
        frames.botSettings.recordObservedHomeClaim(nextClaim)

        let payloadJSON = LiveGoatCoreClientProjections.encodeJSON(["goatBotHome": nextClaim.wireObject])
        var allSucceeded = true
        for targetID in writableTargets {
            do {
                let raw = try await performCanonicalRPC(
                    environmentID: targetID,
                    method: "update_settings",
                    paramsJSON: payloadJSON,
                    clientRequestID: UUID().uuidString
                )
                if let root = LiveGoatCoreClientProjections.parseJSONObject(raw) {
                    let settingsObj = (root["settings"] as? [String: Any]) ?? root
                    if let reported = LiveGoatCoreClientBotSettingsStore.parseGoatBotHomeClaim(settingsObj["goatBotHome"]) {
                        frames.botSettings.updateHostReportedGoatBotHomeClaim(environmentID: targetID, claim: reported)
                    }
                }
            } catch {
                allSucceeded = false
            }
        }
        notifyWorkspaceChanged()
        if !allSucceeded {
            throw GoatCoreError.rpcFailure(message: "Could not save on every computer. Reconnect to sync the choice.")
        }
    }

    public func loadBotAlertSettings() async throws -> [SettingsBotAlertComputer] {
        let state = botSettingsMachineSnapshot()
        return state.order.compactMap { envID in
            guard let rec = state.records[envID] else { return nil }
            let connected = state.statuses[envID] == .online
            let envSnap = frames.botSettings.snapshot(for: envID)
            return SettingsBotAlertComputer(
                id: envID,
                label: botSettingsDisplayName(for: envID, record: rec),
                connected: connected,
                supportsAttention: true,
                writable: envSnap.canWriteSettings(connected: connected),
                alerts: envSnap.goatBotAlerts
            )
        }
    }

    public func setBotAlertSettings(environmentID: String, choice: SettingsBotAlertChoice) async throws {
        let envID = try requireWritableBotSettingsEnvironment(
            environmentID,
            message: "Permission required to change alert settings."
        )
        _ = try await performCanonicalRPC(
            environmentID: envID,
            method: "update_settings",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(["goatBotAlerts": choice.rawValue]),
            clientRequestID: UUID().uuidString
        )
        frames.botSettings.updateLocalAlerts(environmentID: envID, choice: choice)
    }

    // MARK: - Channels (`bot_channel` + legacy `slack_channel`)

    public func loadBotSettingsChannels() async throws -> SettingsBotChannelsSnapshot {
        for attempt in 0..<2 {
            let homeState = resolveBotSettingsHomeState()
            guard !homeState.targets.isEmpty else {
                return .noComputer
            }
            guard homeState.resolutionKnown else {
                throw GoatCoreError.rpcFailure(message: "GOAT Bot home is still loading. Try again.")
            }
            guard let envID = homeState.channelsTargetID else {
                if let unpairedHome = homeState.homeID {
                    return .offline(computer: unpairedHome)
                }
                return .noComputer
            }
            var state = botSettingsMachineSnapshot()
            let computer = botSettingsDisplayName(for: envID, record: state.records[envID])
            guard state.statuses[envID] == .online else {
                return .offline(computer: computer)
            }
            var envSnap = frames.botSettings.snapshot(for: envID)
            if !homeState.channelsTargetHostStatusReceived || !envSnap.hostStatusReceived {
                if !envSnap.hostStatusReceived {
                    _ = await frames.botSettings.waitForHostStatus(
                        environmentID: envID,
                        timeoutNanoseconds: botSettingsHostStatusWaitTimeoutNanoseconds,
                        isStillConnected: { [weak self] in
                            self?.botSettingsMachineSnapshot().statuses[envID] == .online
                        }
                    )
                }
                // Re-resolve GOAT Bot home after host_status arrives (even if it raced between resolve and snapshot).
                let updatedHome = resolveBotSettingsHomeState()
                if !updatedHome.resolutionKnown {
                    throw GoatCoreError.rpcFailure(message: "GOAT Bot home is still loading. Try again.")
                }
                if updatedHome.channelsTargetID != envID, attempt == 0 {
                    continue
                }
                state = botSettingsMachineSnapshot()
                guard state.statuses[envID] == .online else {
                    return .offline(computer: computer)
                }
                envSnap = frames.botSettings.snapshot(for: envID)
            }
            return try await loadChannelsForResolvedEnvironment(envID: envID, computer: computer, envSnap: envSnap)
        }
        throw GoatCoreError.rpcFailure(message: "GOAT Bot home changed while loading channels. Try again.")
    }

    private func loadChannelsForResolvedEnvironment(
        envID: String,
        computer: String,
        envSnap: LiveGoatCoreClientBotSettingsStore.EnvironmentSnapshot
    ) async throws -> SettingsBotChannelsSnapshot {
        if envSnap.botChannels {
            let listResult = try await callBotChannelRPC(environmentID: envID, request: ["op": "list_connections"])
            guard (listResult["kind"] as? String) == "connections" else {
                throw GoatCoreError.rpcFailure(message: "Unexpected bot_channel connections response.")
            }
            let rawConnections = listResult["connections"] as? [[String: Any]] ?? []
            var mapped: [SettingsBotChannelConnection] = []
            mapped.reserveCapacity(rawConnections.count)
            for rawConn in rawConnections {
                guard let connID = LiveGoatCoreClientBotSettingsStore.nonEmpty(rawConn["connectionId"]),
                      let platformStr = LiveGoatCoreClientBotSettingsStore.nonEmpty(rawConn["platform"]),
                      SettingsBotChannelPlatform(rawValue: platformStr) != nil else {
                    continue
                }
                if let detail = try? await callBotChannelRPC(
                    environmentID: envID,
                    request: ["op": "get_connection", "platform": platformStr, "connectionId": connID]
                ),
                   (detail["kind"] as? String) == "connection",
                   let fullObj = detail["connection"] as? [String: Any],
                   let fullConn = Self.parseBotChannelConnection(
                       fullObj,
                       linkedUsersRaw: detail["linkedUsers"] as? [[String: Any]]
                   ) {
                    mapped.append(fullConn)
                } else if let summaryConn = Self.parseBotChannelConnection(rawConn, linkedUsersRaw: nil) {
                    mapped.append(summaryConn)
                }
            }
            return .available(computer: computer, connections: mapped)
        }
        if envSnap.slackChannel {
            do {
                let slackRes = try await callLegacySlackRPC(environmentID: envID, request: ["op": "get_settings"])
                let cfg = (slackRes["config"] as? [String: Any]).flatMap {
                    Self.parseLegacySlackConfig($0, linkedUsersRaw: slackRes["linkedUsers"] as? [[String: Any]])
                }
                return .legacySlack(.ready(computer: computer, config: cfg))
            } catch {
                return .legacySlack(.error(computer: computer, message: error.localizedDescription))
            }
        }
        if envSnap.hostStatusReceived {
            return .legacySlack(.unsupported(computer: computer))
        }
        throw GoatCoreError.rpcFailure(message: "Could not read channel capabilities from \(computer). Try again.")
    }
}
