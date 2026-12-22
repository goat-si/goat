import Foundation

/// Live `HostNotificationSettings`, `SettingsThreadServerSettings`, execution machine, and appearance
/// bindings on `LiveGoatCoreClient`, backed by Rust `SettingsSuiteStoreHandle` (`MIG-05`).
extension LiveGoatCoreClient {
    // MARK: - Live One-Shot `subscribe_settings` Probe (Reads Full `HostSettings` Including `hidePreviews` & `modelFavorites`)

    private struct LiveHostSettingsSlice: Sendable {
        let notifications: HostNotificationSettings?
        let modelFavorites: [HostModelFavorite]
    }

    /// Opens a bounded one-shot `subscribe_settings` feed on the active attachment, takes the first
    /// `"settings"` frame, and immediately unsubscribes via `LiveMemoryStore.subscribe` termination.
    /// Matches RN `readHostSettings(wire)` (`packages/client-runtime/src/goat2/notificationsMethods.ts`).
    private func readLiveHostSettingsSlice(
        environmentID: String,
        socketID: String,
        timeout: Duration = .milliseconds(1500)
    ) async -> LiveHostSettingsSlice? {
        guard let session = frames.memory.session(environmentID, socketID: socketID) else {
            return nil
        }
        guard let stream = try? frames.memory.subscribe(
            session,
            bridge: bridge,
            topic: "subscribe_settings",
            response: "settings",
            timeout: timeout,
            decode: { frame in
                guard let settingsObj = frame["settings"] as? [String: Any] else {
                    throw GoatCoreError.rpcFailure(message: "Missing settings payload.")
                }
                let notifications = (settingsObj["notifications"] as? [String: Any])
                    .map(Self.parseHostNotificationSettingsWithPrivacy)
                // Rust omits `modelFavorites` when empty (`skip_serializing_if = "Vec::is_empty"`),
                // so a present `settings` object without `modelFavorites` explicitly means `[]`.
                let favorites = HostModelFavorite.parseList(settingsObj["modelFavorites"]) ?? []
                return LiveHostSettingsSlice(notifications: notifications, modelFavorites: favorites)
            }
        ) else {
            return nil
        }
        do {
            for try await slice in stream {
                return slice
            }
        } catch {
            return nil
        }
        return nil
    }

    struct LiveServerControlsSnapshot: Sendable {
        let settings: ServerControlsSettings
    }

    /// Bounded one-shot `subscribe_settings` hydration for Server Controls (`S1-P0-4`) so full
    /// `HostSettings` (`blockedBrowserHosts`, `cuaStrictInputGuards`, `finalConfirm`, etc.) are
    /// loaded from the host before any read-modify-write mutation.
    func readLiveServerControlsSnapshot(
        environmentID: String,
        fallback: ServerControlsSettings = ServerControlsSettings(),
        timeout: Duration = .milliseconds(1500)
    ) async -> LiveServerControlsSnapshot? {
        guard let socketID = try? requireAttachedSocket(for: environmentID),
              let session = frames.memory.session(environmentID, socketID: socketID) else {
            return nil
        }
        guard let stream = try? frames.memory.subscribe(
            session,
            bridge: bridge,
            topic: "subscribe_settings",
            response: "settings",
            timeout: timeout,
            decode: { frame in
                guard let settingsObj = frame["settings"] as? [String: Any] else {
                    throw GoatCoreError.rpcFailure(message: "Missing settings payload.")
                }
                let decoded = ServerControlsWireCodec.decodeSettings(from: settingsObj, fallback: fallback)
                return LiveServerControlsSnapshot(settings: decoded)
            }
        ) else {
            return nil
        }
        do {
            for try await snapshot in stream {
                return snapshot
            }
        } catch {
            return nil
        }
        return nil
    }

    // MARK: - Host Notification Settings (Settings > Notifications)

    static func parseHostNotificationSettingsWithPrivacy(_ obj: [String: Any]) -> HostNotificationSettings {
        var parsed = LiveGoatCoreClientBotSettingsStore.parseHostNotificationSettings(obj)
        parsed.hidePreviews = (obj["hidePreviews"] as? Bool) ?? false
        return parsed
    }

    public func loadHostNotificationSettings(environmentID: String) async throws -> HostNotificationSettingsSnapshot {
        try await loadHostNotificationSettings(environmentID: environmentID, liveReadTimeout: .milliseconds(1500))
    }

    public func loadHostNotificationSettings(
        environmentID: String,
        liveReadTimeout: Duration
    ) async throws -> HostNotificationSettingsSnapshot {
        let (envID, socketID) = try requireConnectedSettingsHost(environmentID)
        await waitForSettingsSnapshotIfNeeded(environmentID: envID)
        let snap = frames.botSettings.snapshot(for: envID)
        let settings: HostNotificationSettings
        if let liveNotifications = await readLiveHostSettingsSlice(
            environmentID: envID,
            socketID: socketID,
            timeout: liveReadTimeout
        )?.notifications {
            settings = liveNotifications
            RustSettingsSuiteStore.shared.hydrateConfirmedHostNotificationSettings(environmentID: envID, settings: liveNotifications)
            frames.botSettings.updateLocalHostNotificationSettings(environmentID: envID, settings: liveNotifications)
        } else {
            settings = snap.hostNotificationSettings ?? HostNotificationSettings()
            if snap.hostNotificationSettings != nil {
                RustSettingsSuiteStore.shared.hydrateConfirmedHostNotificationSettings(environmentID: envID, settings: settings)
            }
        }
        return HostNotificationSettingsSnapshot(settings: settings, canWrite: snap.canWriteSettings(connected: true))
    }

    public func updateHostNotificationSettings(
        environmentID: String,
        settings: HostNotificationSettings
    ) async throws -> HostNotificationSettings {
        try await updateHostNotificationSettings(
            environmentID: environmentID,
            settings: settings,
            liveReadTimeout: .milliseconds(1500)
        )
    }

    public func updateHostNotificationSettings(
        environmentID: String,
        settings: HostNotificationSettings,
        liveReadTimeout: Duration
    ) async throws -> HostNotificationSettings {
        let (envID, socketID) = try requireConnectedSettingsHost(environmentID)
        guard frames.botSettings.snapshot(for: envID).canWriteSettings(connected: true) else {
            throw GoatCoreError.rpcFailure(message: "This phone does not have permission to change notification settings on this computer.")
        }
        let notificationsPayload = RustSettingsSuiteStore.shared.buildHostNotificationPayload(environmentID: envID, settings: settings)
        let params = LiveGoatCoreClientProjections.encodeJSON(["notifications": notificationsPayload])
        let raw = try await performCanonicalRPC(environmentID: envID, method: "update_settings", paramsJSON: params, clientRequestID: UUID().uuidString)
        let saved: HostNotificationSettings
        let confirmedHostObj: [String: Any]?
        if let root = LiveGoatCoreClientProjections.parseJSONObject(raw),
           let settingsObj = (root["settings"] as? [String: Any]) ?? root as [String: Any]?,
           let notifObj = settingsObj["notifications"] as? [String: Any] {
            saved = Self.parseHostNotificationSettingsWithPrivacy(notifObj)
            confirmedHostObj = notifObj
        } else if let readBack = await readLiveHostSettingsSlice(
            environmentID: envID,
            socketID: socketID,
            timeout: liveReadTimeout
        )?.notifications {
            saved = readBack
            confirmedHostObj = nil
        } else {
            saved = settings
            confirmedHostObj = nil
        }
        RustSettingsSuiteStore.shared.hydrateConfirmedHostNotificationSettings(environmentID: envID, settings: saved, extraFromHost: confirmedHostObj)
        frames.botSettings.updateLocalHostNotificationSettings(environmentID: envID, settings: saved)
        return saved
    }

    // MARK: - Host Model Favorites Sync (`update_settings.setModelFavorites`, PR #6344)

    public func loadHostModelFavorites(
        environmentID: String,
        store: HostModelFavoritesStore = .shared,
        liveReadTimeout: Duration = .milliseconds(1500)
    ) async throws -> HostModelFavoritesSnapshot {
        let (envID, socketID) = try requireConnectedSettingsHost(environmentID)
        await waitForSettingsSnapshotIfNeeded(environmentID: envID)
        let snap = frames.botSettings.snapshot(for: envID)
        let label = lock.withLock { pairedMachines[envID] }?.displayName ?? envID
        let favorites: [HostModelFavorite]
        if let slice = await readLiveHostSettingsSlice(
            environmentID: envID,
            socketID: socketID,
            timeout: liveReadTimeout
        ) {
            favorites = slice.modelFavorites
            store.save(favorites, for: envID)
        } else {
            favorites = store.load(environmentID: envID)
        }
        let options: [HostModelFavoriteOption] = snap.modelChoices.map { choice in
            HostModelFavoriteOption(
                provider: choice.instanceID,
                providerLabel: choice.providerLabel,
                model: choice.model,
                displayName: choice.label
            )
        }
        return HostModelFavoritesSnapshot(
            environmentID: envID,
            environmentLabel: label,
            canWrite: snap.canWriteSettings(connected: true),
            favorites: favorites,
            availableModels: options
        )
    }

    public func updateHostModelFavorites(
        environmentID: String,
        changes: [HostModelFavoriteChange],
        store: HostModelFavoritesStore = .shared,
        liveReadTimeout: Duration = .milliseconds(1500)
    ) async throws -> [HostModelFavorite] {
        let (envID, socketID) = try requireConnectedSettingsHost(environmentID)
        guard frames.botSettings.snapshot(for: envID).canWriteSettings(connected: true) else {
            throw GoatCoreError.rpcFailure(message: "This phone does not have permission to change favorite models on this computer.")
        }
        let existing = store.load(environmentID: envID)
        let validatedNext = try HostModelFavorite.applyChanges(changes, to: existing)
        let params = LiveGoatCoreClientProjections.encodeJSON([
            "setModelFavorites": changes.map { $0.wireDictionary() },
        ])
        let raw = try await performCanonicalRPC(
            environmentID: envID,
            method: "update_settings",
            paramsJSON: params,
            clientRequestID: UUID().uuidString
        )
        let confirmed: [HostModelFavorite]
        if let root = LiveGoatCoreClientProjections.parseJSONObject(raw),
           let settingsObj = root["settings"] as? [String: Any] {
            // A present `settings` object omitting `modelFavorites` means the host list is now empty.
            confirmed = HostModelFavorite.parseList(settingsObj["modelFavorites"]) ?? []
        } else if let slice = await readLiveHostSettingsSlice(
            environmentID: envID,
            socketID: socketID,
            timeout: liveReadTimeout
        ) {
            confirmed = slice.modelFavorites
        } else {
            confirmed = validatedNext
        }
        store.save(confirmed, for: envID)
        return confirmed
    }

    // MARK: - Thread Server Settings (Settings > Threads)

    public func loadThreadServerSettings(environmentID: String) async throws -> SettingsThreadServerSettings {
        let (envID, _) = try requireConnectedSettingsHost(environmentID)
        await waitForSettingsSnapshotIfNeeded(environmentID: envID)
        if var existing = frames.botSettings.snapshot(for: envID).threadServerSettings {
            existing.canWrite = false
            return existing
        }
        return SettingsThreadServerSettings(autoResumeLimitedThreads: false, snoozeLimitedThreads: false, autoSettleOnMerge: true, autoSettleAfterDays: nil, canWrite: false)
    }

    public func updateThreadServerSettings(environmentID: String, patch: SettingsThreadServerSettingsPatch) async throws {
        guard !patch.isEmpty else { return }
        _ = try requireConnectedSettingsHost(environmentID)
        throw GoatCoreError.rpcFailure(message: "Thread automation settings can only be changed from GOAT on desktop or web.")
    }

    // MARK: - Default Execution Machine (`update_settings.defaultExecutionMachine`)

    private func resolveExecutionMachineWireID(_ rawMachineID: String) throws -> String {
        let trimmed = rawMachineID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "Invalid execution machine identifier.")
        }
        if trimmed == SettingsMachineCopy.lastUsedID || trimmed == "hub" {
            return trimmed
        }
        // Forward lookup `environmentID -> nodeID` (never backwards `nodeID -> environmentID`),
        // rejecting 26-char Pen transport node IDs (`contract_verify` / `execution_machine.rs`).
        if let paired = lock.withLock({ pairedMachines[trimmed] }) {
            if let catalogNode = frames.catalog.localNodeID(forTransport: trimmed),
               catalogNode != trimmed,
               MobileWireRoutingBridge.isValidHostEnvironmentID(catalogNode) {
                return catalogNode
            }
            let candidateNode = paired.nodeID.trimmingCharacters(in: .whitespacesAndNewlines)
            if !candidateNode.isEmpty, MobileWireRoutingBridge.isValidHostEnvironmentID(candidateNode) {
                return candidateNode
            }
            if MobileWireRoutingBridge.isValidHostEnvironmentID(trimmed) {
                return trimmed
            }
            throw GoatCoreError.rpcFailure(message: "Invalid execution machine identifier.")
        }
        guard MobileWireRoutingBridge.isValidHostEnvironmentID(trimmed) else {
            throw GoatCoreError.rpcFailure(message: "Invalid execution machine identifier.")
        }
        return trimmed
    }

    public func loadHostExecutionSnapshot(environmentID: String) async throws -> SettingsHostExecutionSnapshot {
        let (envID, _) = try requireConnectedSettingsHost(environmentID)
        await waitForSettingsSnapshotIfNeeded(environmentID: envID)
        let snap = frames.botSettings.snapshot(for: envID)
        let paired = lock.withLock { pairedMachines[envID] }
        let localName = paired?.displayName ?? envID

        let catalogNode = frames.catalog.localNodeID(forTransport: envID)
        let pairedNode = paired?.nodeID.trimmingCharacters(in: .whitespacesAndNewlines)
        // Prefer distinct valid catalog localNodeID (matching `resolveExecutionMachineWireID`),
        // else valid `envID` (keeping host envID over Pen QR nodeID), else valid non-Pen `pairedNode`.
        let localChoiceID: String = {
            if let catalogNode, catalogNode != envID,
               MobileWireRoutingBridge.isValidHostEnvironmentID(catalogNode) {
                return catalogNode
            }
            if MobileWireRoutingBridge.isValidHostEnvironmentID(envID) {
                return envID
            }
            if let pairedNode, !pairedNode.isEmpty,
               MobileWireRoutingBridge.isValidHostEnvironmentID(pairedNode) {
                return pairedNode
            }
            return envID
        }()

        var choices: [SettingsHostExecutionChoice] = [SettingsHostExecutionChoice(id: SettingsMachineCopy.lastUsedID, label: "Last used")]
        if snap.fleetHomeNodeID != nil || !snap.fleetPeers.isEmpty {
            choices.append(SettingsHostExecutionChoice(id: "hub", label: "Hub"))
        }
        choices.append(SettingsHostExecutionChoice(id: localChoiceID, label: "\(localName) (This computer)"))

        var localAliases: Set<String> = [localChoiceID, envID]
        if let catalogNode, !catalogNode.isEmpty { localAliases.insert(catalogNode) }
        if let pairedNode, !pairedNode.isEmpty { localAliases.insert(pairedNode) }

        var seenIDs: Set<String> = Set([SettingsMachineCopy.lastUsedID, "hub"]).union(localAliases)
        let peerPairs: [(String, String)] = frames.catalog.liveFleetPeers()
            .filter { $0.transportEnvironmentID == envID }.map { ($0.nodeID, $0.label) }
            + snap.fleetPeers.map { ($0.nodeID, $0.name) }
        for (rawID, label) in peerPairs {
            let pid = rawID.trimmingCharacters(in: .whitespacesAndNewlines)
            if !pid.isEmpty, seenIDs.insert(pid).inserted { choices.append(SettingsHostExecutionChoice(id: pid, label: label)) }
        }

        let rawSelected = snap.defaultExecutionMachineSetting ?? SettingsMachineCopy.lastUsedID
        let selectedID: String
        if localAliases.contains(rawSelected),
           !choices.contains(where: { $0.id == rawSelected }) {
            selectedID = localChoiceID
        } else {
            selectedID = rawSelected
        }

        return SettingsHostExecutionSnapshot(
            localName: localName,
            canWrite: snap.canWriteSettings(connected: true),
            supportsChoice: true,
            selectedID: selectedID,
            choices: choices
        )
    }

    public func saveDefaultExecutionMachine(environmentID: String, machineID: String) async throws -> Bool {
        let (envID, _) = try requireConnectedSettingsHost(environmentID)
        guard frames.botSettings.snapshot(for: envID).canWriteSettings(connected: true) else { return false }
        let trimmed = machineID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return false }
        let wireMachineID = try resolveExecutionMachineWireID(trimmed)
        let params = LiveGoatCoreClientProjections.encodeJSON(["defaultExecutionMachine": wireMachineID])
        let raw = try await performCanonicalRPC(
            environmentID: envID,
            method: "update_settings",
            paramsJSON: params,
            clientRequestID: UUID().uuidString
        )
        let parsedRoot = LiveGoatCoreClientProjections.parseJSONObject(raw)
        let returnedSettings = parsedRoot?["settings"] as? [String: Any]
        let confirmedMachine = (returnedSettings?["defaultExecutionMachine"] as? String)?
            .trimmingCharacters(in: .whitespacesAndNewlines)
        let effectiveMachine = (confirmedMachine?.isEmpty == false) ? confirmedMachine! : wireMachineID
        updateCachedDefaultExecutionMachine(
            environmentID: envID,
            value: effectiveMachine,
            returnedSettings: returnedSettings
        )
        return true
    }

    private func updateCachedDefaultExecutionMachine(
        environmentID: String,
        value: String,
        returnedSettings: [String: Any]?
    ) {
        let prior = frames.botSettings.snapshot(for: environmentID)
        var settingsPayload = returnedSettings ?? [:]
        settingsPayload["defaultExecutionMachine"] = value
        _ = frames.botSettings.handleFrame(
            "settings",
            root: ["settings": settingsPayload],
            rawJSON: nil,
            environmentID: environmentID
        )
        let hasThreadSettings = returnedSettings.map { obj in
            obj["autoResumeLimitedThreads"] != nil
                || obj["snoozeLimitedThreads"] != nil
                || obj["sidebarAutoSettleOnMerge"] != nil
                || obj["sidebarAutoSettleAfterDays"] != nil
                || obj["autoSettleAfterDays"] != nil
        } ?? false
        if !hasThreadSettings, let threadSettings = prior.threadServerSettings {
            frames.botSettings.updateLocalThreadServerSettings(environmentID: environmentID, settings: threadSettings)
        }
        let hasHomeClaim = returnedSettings.map { $0.keys.contains("goatBotHome") } ?? false
        if !hasHomeClaim, let homeClaim = prior.goatBotHomeClaim {
            frames.botSettings.updateHostReportedGoatBotHomeClaim(environmentID: environmentID, claim: homeClaim)
        }
    }

    // MARK: - Host Appearance (`read_appearance` / `update_appearance`)

    public struct LiveHostAppearanceReading: Equatable, Sendable {
        public let appearance: SettingsHostAppearance
        public let themeMode: SettingsThemeMode?
        public let paletteID: GoatThemePaletteID?
    }

    public func readHostAppearance(environmentID: String) async throws -> LiveHostAppearanceReading {
        let (envID, _) = try requireConnectedSettingsHost(environmentID)
        let reqID = UUID().uuidString
        _ = try? RustSettingsSuiteStore.shared.buildReadAppearance(reqID: reqID, clientRequestID: reqID)
        let raw = try await performCanonicalRPC(environmentID: envID, method: "read_appearance", paramsJSON: "{}", clientRequestID: reqID)
        if let raw {
            _ = try? RustSettingsSuiteStore.shared.hydrateSectionJSON(environmentID: envID, section: .appearance, payloadJSON: raw)
        }
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let appearanceObj = (root["appearance"] as? [String: Any]) ?? root
        let themeID = (appearanceObj["themeId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
        let envThemeID = ((appearanceObj["environmentTheme"] as? [String: Any])?["id"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
        let hasLayout = appearanceObj["layout"] != nil && !(appearanceObj["layout"] is NSNull)
        let modeRaw = (appearanceObj["themeMode"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        return LiveHostAppearanceReading(
            appearance: SettingsHostAppearance(themeID: themeID?.isEmpty == false ? themeID : nil, environmentThemeID: envThemeID?.isEmpty == false ? envThemeID : nil, hasLayout: hasLayout),
            themeMode: modeRaw.flatMap(SettingsThemeMode.init(rawValue:)),
            paletteID: themeID.flatMap { GoatThemePaletteID(rawValue: $0.lowercased()) }
        )
    }

    public func resetHostAgentTheme(environmentID: String) async throws {
        let (envID, _) = try requireConnectedSettingsHost(environmentID)
        guard frames.botSettings.snapshot(for: envID).canWriteSettings(connected: true) else {
            throw GoatCoreError.rpcFailure(message: "This phone does not have permission to reset the host theme.")
        }
        let params = LiveGoatCoreClientProjections.encodeJSON(["themeAction": ["kind": "resetToDefault"]])
        _ = try await performCanonicalRPC(environmentID: envID, method: "update_appearance", paramsJSON: params, clientRequestID: UUID().uuidString)
    }

    // MARK: - Paired Hosts Diagnostics Enrichment (`P1-27`)

    func enrichSettingsMachineRecords(_ records: [SettingsMachineRecord]) async -> [SettingsMachineRecord] {
        let orderedScopes: [(String, String)] = [
            ("orchestration:read", "Read threads & status"), ("orchestration:operate", "Run & approve agents"),
            ("settings:write", "Change phone-safe settings"), ("filesystem:read", "Browse files"),
            ("filesystem:write", "Edit files"), ("terminal:read", "View terminals"),
            ("terminal:operate", "Control terminals"), ("diagnostics:read", "Read usage & diagnostics"),
        ]
        var out: [SettingsMachineRecord] = []
        out.reserveCapacity(records.count)
        for var record in records {
            let persisted = lock.withLock { pairedMachines[record.id] }
            let snap = frames.botSettings.snapshot(for: record.id)
            if let persisted {
                let directEntries = persisted.direct.map { addr -> SettingsDirectAddressEntry in
                    let lower = addr.lowercased()
                    let kind = lower.contains(".ts.net") ? "MagicDNS" : (lower.hasPrefix("100.") ? "Tailnet" : "LAN")
                    return SettingsDirectAddressEntry(address: addr, subtitle: "\(kind) · Saved route", isUserAdded: false)
                }
                let routeKind = ConnectionRouteKind(rawValue: persisted.routeKindRaw) ?? record.routeKind ?? .penRelay
                let (pathLabel, symbol, title, detail): (String, String, String, String) = switch routeKind {
                case .directLAN:
                    ("Direct LAN", "wifi", record.isOnline ? "Direct LAN connected" : "Direct LAN offline",
                     persisted.hostAddress.isEmpty ? "Connected directly over your local network." : persisted.hostAddress)
                case .tailscaleDirect:
                    ("Tailnet direct", "point.3.connected.trianglepath.dotted", record.isOnline ? "Tailnet direct connected" : "Tailnet direct offline",
                     persisted.hostAddress.isEmpty ? "Connected directly over Tailscale." : persisted.hostAddress)
                case .penRelay:
                    ("Pen relay", "cloud", record.isOnline ? "Connected via Pen relay" : "Pen relay offline",
                     directEntries.isEmpty ? "Encrypted relay connection. Add a LAN or Tailnet address for direct transport." : "Relay fallback active while direct addresses are configured.")
                }
                let lan = frames.threadList.hostStatus(for: record.id).lanConnections
                record.directConnection = SettingsDirectConnectionInfo(
                    symbol: symbol, title: title, detail: detail,
                    zeroDirectExplanation: directEntries.isEmpty ? "No direct LAN or Tailnet addresses saved yet." : nil,
                    activePathLabel: pathLabel,
                    relaysSummary: persisted.relays.isEmpty ? nil : persisted.relays.joined(separator: ", "),
                    canTryDirect: true,
                    directMode: lan?.mode,
                    directModeNotes: lan?.notes(machine: record.label) ?? [],
                    directModeUnavailableText: lan == nil
                        ? SettingsL10n.pair(en: "This computer has not reported its direct mode.", ko: "이 컴퓨터가 직접 연결 모드를 아직 알리지 않았습니다.")
                        : SettingsL10n.pair(en: "Direct mode is not set yet. Choose it in GOAT on this computer.", ko: "직접 연결 모드가 아직 정해지지 않았습니다. 이 컴퓨터의 GOAT에서 선택하세요."),
                    directAddresses: directEntries
                )
            }
            if let scopes = snap.scopes {
                record.permissionScopes = orderedScopes.map { SettingsMachinePermissionScope(id: $0.0, label: $0.1, granted: scopes.contains($0.0)) }
            }
            if record.isOnline, (try? requireAttachedSocket(for: record.id)) != nil {
                record.computerUse = await fetchComputerUseReadiness(environmentID: record.id)
            }
            out.append(record)
        }
        return out
    }

    private func fetchComputerUseReadiness(environmentID: String) async -> SettingsComputerUseReadinessInfo? {
        let reqID = UUID().uuidString
        _ = try? RustSettingsSuiteStore.shared.buildComputerUsePermissions(reqID: reqID, clientRequestID: reqID)
        guard let raw = try? await performCanonicalRPC(environmentID: environmentID, method: "computer_use_permissions", paramsJSON: "{}", clientRequestID: reqID) else {
            return nil
        }
        _ = try? RustSettingsSuiteStore.shared.hydrateSectionJSON(environmentID: environmentID, section: .computerUse, payloadJSON: raw)
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let perms = (root["computerUsePermissions"] as? [String: Any]) ?? root
        let enabled = (perms["enabled"] as? Bool) ?? (perms["computerUseEnabled"] as? Bool) ?? true
        let state = (perms["state"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let screenRecording = (perms["screenRecording"] as? String) ?? (perms["screenRecordingGranted"] as? Bool).map { $0 ? "granted" : "denied" }
        let accessibility = (perms["accessibility"] as? String) ?? (perms["accessibilityGranted"] as? Bool).map { $0 ? "granted" : "denied" }
        let driverState = (perms["driverState"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        var steps: [String] = []
        if let next = (perms["nextStep"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), !next.isEmpty { steps.append(next) }
        if let screenRecording, screenRecording.lowercased() != "granted" { steps.append("Screen Recording: \(screenRecording)") }
        if let accessibility, accessibility.lowercased() != "granted" { steps.append("Accessibility: \(accessibility)") }
        if driverState == "not_installed" { steps.append("Install the Computer Use driver on GOAT desktop.") }
        else if driverState == "missing" { steps.append("Computer Use driver is unavailable on this computer.") }
        let summary: String = if !enabled {
            "Computer Use is turned off on this computer."
        } else if state != nil && state != "ready" {
            switch state {
            case "driver_unavailable": "Computer Use driver is unavailable on this computer."
            case "helper_unreachable": "Computer Use helper is unreachable on this computer."
            case "identity_unverified": "Computer Use helper signing identity could not be verified."
            case "permission_missing": "Computer Use needs permissions on this computer."
            default: "Computer Use is not ready on this computer."
            }
        } else if driverState == "missing" || driverState == "not_installed" {
            "Computer Use driver is not ready on this computer."
        } else if steps.isEmpty {
            "Computer Use is ready on this computer."
        } else {
            "Computer Use needs permissions on this computer."
        }
        return SettingsComputerUseReadinessInfo(summary: summary, steps: steps)
    }

    private func requireConnectedSettingsHost(_ environmentID: String) throws -> (String, String) {
        let envID = try resolveEnvironmentID(explicit: environmentID)
        return (envID, try requireAttachedSocket(for: envID))
    }

    private func waitForSettingsSnapshotIfNeeded(environmentID: String) async {
        guard !frames.botSettings.snapshot(for: environmentID).settingsReceived else { return }
        _ = await frames.botSettings.waitForSettings(
            environmentID: environmentID,
            timeoutNanoseconds: 1_500_000_000,
            isStillConnected: { [weak self] in (try? self?.requireAttachedSocket(for: environmentID)) != nil }
        )
    }
}

/// Live `SettingsHostExecutionMachineServing` backed by `settings.defaultExecutionMachine` + `update_settings`.
@MainActor
final class LiveHostExecutionMachineService: SettingsHostExecutionMachineServing {
    private let client: any GoatCoreClientProtocol
    private let machines: @MainActor () -> [SettingsMachineRecord]
    private var loadedEnvironmentID: String?

    init(client: any GoatCoreClientProtocol, machines: @escaping @MainActor () -> [SettingsMachineRecord]) {
        self.client = client
        self.machines = machines
    }

    private func primaryEnvironmentID() -> String? {
        let all = machines()
        return all.first(where: \.isOnline)?.id ?? all.first?.id
    }

    func load() async throws -> SettingsHostExecutionSnapshot? {
        guard let envID = primaryEnvironmentID(), let live = try? await mobileLiveClient(client) else { return nil }
        loadedEnvironmentID = envID
        return try await live.loadHostExecutionSnapshot(environmentID: envID)
    }

    func save(machineID: String) async throws -> Bool {
        guard let envID = loadedEnvironmentID ?? primaryEnvironmentID() else { return false }
        let live = try await mobileLiveClient(client)
        return try await live.saveDefaultExecutionMachine(environmentID: envID, machineID: machineID)
    }
}

/// Optional throwing/error-reporting extension for `SettingsHostAppearanceServing` (`S1-P2-1`)
/// so `SettingsAppearancePageModel` surfaces host reset errors instead of swallowing them.
@MainActor
public protocol SettingsHostAppearanceResetReporting: SettingsHostAppearanceServing {
    var lastResetError: String? { get }
    func resetToDefaultThrowing() async throws
}

/// Live `SettingsHostAppearanceServing` backed by `read_appearance` / `update_appearance` and mirrored into Rust `PreferencesStoreHandle`.
@MainActor
final class LiveHostAppearanceService: SettingsHostAppearanceResetReporting {
    private let client: any GoatCoreClientProtocol
    private let preferences: SettingsPreferences
    private let machines: @MainActor () -> [SettingsMachineRecord]
    private(set) var lastResetError: String?

    init(client: any GoatCoreClientProtocol, preferences: SettingsPreferences, machines: @escaping @MainActor () -> [SettingsMachineRecord]) {
        self.client = client
        self.preferences = preferences
        self.machines = machines
    }

    private func primaryEnvironmentID() -> String? {
        let all = machines()
        return all.first(where: \.isOnline)?.id ?? all.first?.id
    }

    func current() async -> SettingsHostAppearance? {
        guard let envID = primaryEnvironmentID(), let live = try? await mobileLiveClient(client),
              let reading = try? await live.readHostAppearance(environmentID: envID) else { return nil }
        if preferences.document.resolvedSyncHostTheme { applySyncedThemeIfPresent(reading) }
        return reading.appearance
    }

    func resetToDefaultThrowing() async throws {
        lastResetError = nil
        guard let envID = primaryEnvironmentID() else {
            let error = GoatCoreError.rpcFailure(message: "No paired computer is available to reset the theme.")
            lastResetError = SettingsHostErrorText.message(error)
            throw error
        }
        do {
            let live = try await mobileLiveClient(client)
            try await live.resetHostAgentTheme(environmentID: envID)
        } catch {
            lastResetError = SettingsHostErrorText.message(error)
            throw error
        }
    }

    func resetToDefault() async {
        do {
            try await resetToDefaultThrowing()
        } catch {
            lastResetError = SettingsHostErrorText.message(error)
        }
    }

    func applySyncedThemeIfPresent(_ reading: LiveGoatCoreClient.LiveHostAppearanceReading) {
        guard reading.themeMode != nil || reading.paletteID != nil else { return }
        preferences.update { doc in
            if let mode = reading.themeMode { doc.themeMode = mode }
            if let palette = reading.paletteID {
                doc.themeId = palette.rawValue; doc.lightThemeId = palette.rawValue; doc.darkThemeId = palette.rawValue
            }
        }
        if let mode = reading.themeMode {
            RustPreferencesStore.shared.applyPatch(["theme": mode.rawValue])
        }
    }
}
