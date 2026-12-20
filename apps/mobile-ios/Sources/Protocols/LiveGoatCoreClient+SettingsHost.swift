import Foundation

/// Live `HostNotificationSettings` and `SettingsThreadServerSettings` bindings on `LiveGoatCoreClient`,
/// backed by `HostFrame::Settings` (`subscribe_settings`) and `ClientFrame::UpdateSettings`.
extension LiveGoatCoreClient {
    // MARK: - Host Notification Settings (Settings > Notifications)

    public func loadHostNotificationSettings(environmentID: String) async throws -> HostNotificationSettingsSnapshot {
        let (envID, _) = try requireConnectedSettingsHost(environmentID)
        await waitForSettingsSnapshotIfNeeded(environmentID: envID)
        let snap = frames.botSettings.snapshot(for: envID)
        let settings = snap.hostNotificationSettings ?? HostNotificationSettings()
        return HostNotificationSettingsSnapshot(
            settings: settings,
            canWrite: snap.canWriteSettings(connected: true)
        )
    }

    public func updateHostNotificationSettings(
        environmentID: String,
        settings: HostNotificationSettings
    ) async throws -> HostNotificationSettings {
        let (envID, _) = try requireConnectedSettingsHost(environmentID)
        let snap = frames.botSettings.snapshot(for: envID)
        guard snap.canWriteSettings(connected: true) else {
            throw GoatCoreError.rpcFailure(message: "This phone does not have permission to change notification settings on this computer.")
        }
        var notificationsPayload: [String: Any] = [
            "turnCompleteMode": settings.turnCompleteMode.rawValue,
            "phoneOnlyWhenAway": settings.phoneOnlyWhenAway,
            "awayAfterSecs": max(5, min(3600, settings.awayAfterSecs)),
            "heldEscalationSecs": max(0, min(300, settings.heldEscalationSecs)),
            "muteExemptNeedsYou": settings.muteExemptNeedsYou,
        ]
        if let agentScope = settings.agentScope {
            notificationsPayload["agentScope"] = agentScope.rawValue
        }
        if let quiet = settings.quietHours {
            var q: [String: Any] = [
                "enabled": quiet.enabled,
                "start": quiet.start.trimmingCharacters(in: .whitespacesAndNewlines),
                "end": quiet.end.trimmingCharacters(in: .whitespacesAndNewlines),
            ]
            if let tz = quiet.timezone?.trimmingCharacters(in: .whitespacesAndNewlines), !tz.isEmpty {
                q["timezone"] = tz
            }
            notificationsPayload["quietHours"] = q
        }
        let params = LiveGoatCoreClientProjections.encodeJSON(["notifications": notificationsPayload])
        let raw = try await performCanonicalRPC(
            environmentID: envID,
            method: "update_settings",
            paramsJSON: params,
            clientRequestID: UUID().uuidString
        )
        let saved: HostNotificationSettings
        if let root = LiveGoatCoreClientProjections.parseJSONObject(raw),
           let settingsObj = (root["settings"] as? [String: Any]) ?? root as [String: Any]?,
           let notifObj = settingsObj["notifications"] as? [String: Any] {
            saved = LiveGoatCoreClientBotSettingsStore.parseHostNotificationSettings(notifObj)
        } else {
            saved = settings
        }
        frames.botSettings.updateLocalHostNotificationSettings(environmentID: envID, settings: saved)
        return saved
    }

    // MARK: - Thread Server Settings (Settings > Threads)

    public func loadThreadServerSettings(environmentID: String) async throws -> SettingsThreadServerSettings {
        let (envID, _) = try requireConnectedSettingsHost(environmentID)
        await waitForSettingsSnapshotIfNeeded(environmentID: envID)
        let snap = frames.botSettings.snapshot(for: envID)
        // `crates/goat2-host-ws/src/ws/phone_policy.rs:571-698` restricts `autoResumeLimitedThreads`,
        // `snoozeLimitedThreads`, and `sidebarAutoSettleOnMerge` to desktop/web (`LocalUiOnly`).
        if var existing = snap.threadServerSettings {
            existing.canWrite = false
            return existing
        }
        return SettingsThreadServerSettings(
            autoResumeLimitedThreads: false,
            snoozeLimitedThreads: false,
            autoSettleOnMerge: true,
            autoSettleAfterDays: nil,
            canWrite: false
        )
    }

    public func updateThreadServerSettings(
        environmentID: String,
        patch: SettingsThreadServerSettingsPatch
    ) async throws {
        guard !patch.isEmpty else { return }
        _ = try requireConnectedSettingsHost(environmentID)
        throw GoatCoreError.rpcFailure(
            message: "Thread automation settings can only be changed from GOAT on desktop or web."
        )
    }

    // MARK: - Default Execution Machine (`update_settings.defaultExecutionMachine`, `phone_policy.rs:647`)

    public func loadHostExecutionSnapshot(environmentID: String) async throws -> SettingsHostExecutionSnapshot {
        let (envID, _) = try requireConnectedSettingsHost(environmentID)
        await waitForSettingsSnapshotIfNeeded(environmentID: envID)
        let snap = frames.botSettings.snapshot(for: envID)
        let localRecord = lock.withLock { pairedMachines[envID] }
        let localName = localRecord?.displayName ?? envID
        // `defaultExecutionMachine` uses host `thisMachine.nodeId` (`envID`), never Pen QR `record.nodeID` (`P1-14`).
        let localNodeID = envID

        var choices: [SettingsHostExecutionChoice] = [
            SettingsHostExecutionChoice(id: SettingsMachineCopy.lastUsedID, label: "Last used"),
        ]
        if snap.fleetHomeNodeID != nil || !snap.fleetPeers.isEmpty {
            choices.append(SettingsHostExecutionChoice(id: "hub", label: "Hub"))
        }
        choices.append(SettingsHostExecutionChoice(id: localNodeID, label: "\(localName) (This computer)"))

        var seenIDs: Set<String> = [SettingsMachineCopy.lastUsedID, "hub", localNodeID]
        for peer in frames.catalog.liveFleetPeers() where peer.transportEnvironmentID == envID {
            let pid = peer.nodeID.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !pid.isEmpty, seenIDs.insert(pid).inserted else { continue }
            choices.append(SettingsHostExecutionChoice(id: pid, label: peer.label))
        }
        for peer in snap.fleetPeers {
            let pid = peer.nodeID.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !pid.isEmpty, seenIDs.insert(pid).inserted else { continue }
            choices.append(SettingsHostExecutionChoice(id: pid, label: peer.name))
        }

        let selected = snap.defaultExecutionMachineSetting ?? SettingsMachineCopy.lastUsedID
        return SettingsHostExecutionSnapshot(
            localName: localName,
            canWrite: snap.canWriteSettings(connected: true),
            supportsChoice: true,
            selectedID: selected,
            choices: choices
        )
    }

    public func saveDefaultExecutionMachine(
        environmentID: String,
        machineID: String
    ) async throws -> Bool {
        let (envID, _) = try requireConnectedSettingsHost(environmentID)
        let snap = frames.botSettings.snapshot(for: envID)
        guard snap.canWriteSettings(connected: true) else { return false }
        let trimmed = machineID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return false }
        let wireMachineID: String = lock.withLock {
            if let matched = pairedMachines.values.first(where: { $0.nodeID == trimmed }) {
                return matched.environmentID
            }
            return trimmed
        }
        let params = LiveGoatCoreClientProjections.encodeJSON(["defaultExecutionMachine": wireMachineID])
        _ = try await performCanonicalRPC(
            environmentID: envID,
            method: "update_settings",
            paramsJSON: params,
            clientRequestID: UUID().uuidString
        )
        return true
    }

    // MARK: - Host Appearance (`read_appearance` / `update_appearance` `themeAction`, `phone_policy.rs:45-52`)

    public struct LiveHostAppearanceReading: Equatable, Sendable {
        public let appearance: SettingsHostAppearance
        public let themeMode: SettingsThemeMode?
        public let paletteID: GoatThemePaletteID?
    }

    public func readHostAppearance(environmentID: String) async throws -> LiveHostAppearanceReading {
        let (envID, _) = try requireConnectedSettingsHost(environmentID)
        let raw = try await performCanonicalRPC(
            environmentID: envID,
            method: "read_appearance",
            paramsJSON: "{}",
            clientRequestID: UUID().uuidString
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let appearanceObj = (root["appearance"] as? [String: Any]) ?? root
        let themeID = (appearanceObj["themeId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
        let envThemeObj = appearanceObj["environmentTheme"] as? [String: Any]
        let envThemeID = (envThemeObj?["id"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
        let hasLayout = appearanceObj["layout"] != nil && !(appearanceObj["layout"] is NSNull)
        let modeRaw = (appearanceObj["themeMode"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let themeMode: SettingsThemeMode? = modeRaw.flatMap(SettingsThemeMode.init(rawValue:))
        let paletteID: GoatThemePaletteID? = themeID.flatMap { GoatThemePaletteID(rawValue: $0.lowercased()) }
        return LiveHostAppearanceReading(
            appearance: SettingsHostAppearance(
                themeID: themeID?.isEmpty == false ? themeID : nil,
                environmentThemeID: envThemeID?.isEmpty == false ? envThemeID : nil,
                hasLayout: hasLayout
            ),
            themeMode: themeMode,
            paletteID: paletteID
        )
    }

    public func resetHostAgentTheme(environmentID: String) async throws {
        let (envID, _) = try requireConnectedSettingsHost(environmentID)
        let snap = frames.botSettings.snapshot(for: envID)
        guard snap.canWriteSettings(connected: true) else {
            throw GoatCoreError.rpcFailure(message: "This phone does not have permission to reset the host theme.")
        }
        // `crates/goat2-host-ws/src/ws/phone_policy.rs:46-52` + `appearance.rs:507-521`:
        // phone connections may ONLY send `themeAction: { kind: "resetToDefault" }` (no `themeMode`/`themeId`/`customThemes`).
        let params = LiveGoatCoreClientProjections.encodeJSON([
            "themeAction": ["kind": "resetToDefault"],
        ])
        _ = try await performCanonicalRPC(
            environmentID: envID,
            method: "update_appearance",
            paramsJSON: params,
            clientRequestID: UUID().uuidString
        )
    }

    // MARK: - Paired Hosts Diagnostics Enrichment (`P1-27`)

    func enrichSettingsMachineRecords(_ records: [SettingsMachineRecord]) async -> [SettingsMachineRecord] {
        var out: [SettingsMachineRecord] = []
        out.reserveCapacity(records.count)
        for var record in records {
            let persisted = lock.withLock { pairedMachines[record.id] }
            let snap = frames.botSettings.snapshot(for: record.id)
            if let persisted {
                let directEntries: [SettingsDirectAddressEntry] = persisted.direct.map { addr in
                    let lower = addr.lowercased()
                    let kind = lower.contains(".ts.net") ? "MagicDNS" : (lower.hasPrefix("100.") ? "Tailnet" : "LAN")
                    return SettingsDirectAddressEntry(address: addr, subtitle: "\(kind) · Saved route", isUserAdded: false)
                }
                let routeKind = ConnectionRouteKind(rawValue: persisted.routeKindRaw) ?? record.routeKind ?? .penRelay
                let pathLabel: String
                let symbol: String
                let title: String
                let detail: String
                switch routeKind {
                case .directLAN:
                    pathLabel = "Direct LAN"
                    symbol = "wifi"
                    title = record.isOnline ? "Direct LAN connected" : "Direct LAN offline"
                    detail = persisted.hostAddress.isEmpty ? "Connected directly over your local network." : persisted.hostAddress
                case .tailscaleDirect:
                    pathLabel = "Tailnet direct"
                    symbol = "point.3.connected.trianglepath.dotted"
                    title = record.isOnline ? "Tailnet direct connected" : "Tailnet direct offline"
                    detail = persisted.hostAddress.isEmpty ? "Connected directly over Tailscale." : persisted.hostAddress
                case .penRelay:
                    pathLabel = "Pen relay"
                    symbol = "cloud"
                    title = record.isOnline ? "Connected via Pen relay" : "Pen relay offline"
                    detail = directEntries.isEmpty
                        ? "Encrypted relay connection. Add a LAN or Tailnet address for direct transport."
                        : "Relay fallback active while direct addresses are configured."
                }
                let relaysSummary = persisted.relays.isEmpty ? nil : persisted.relays.joined(separator: ", ")
                record.directConnection = SettingsDirectConnectionInfo(
                    symbol: symbol,
                    title: title,
                    detail: detail,
                    zeroDirectExplanation: directEntries.isEmpty ? "No direct LAN or Tailnet addresses saved yet." : nil,
                    activePathLabel: pathLabel,
                    relaysSummary: relaysSummary,
                    canTryDirect: true,
                    directMode: directEntries.isEmpty ? .off : .lanAndTailnet,
                    directModeUnavailableText: "Direct listener mode is configured on GOAT desktop.",
                    directAddresses: directEntries
                )
            }

            if let scopes = snap.scopes {
                let orderedScopes: [(String, String)] = [
                    ("orchestration:read", "Read threads & status"),
                    ("orchestration:operate", "Run & approve agents"),
                    ("settings:write", "Change phone-safe settings"),
                    ("filesystem:read", "Browse files"),
                    ("filesystem:write", "Edit files"),
                    ("terminal:read", "View terminals"),
                    ("terminal:operate", "Control terminals"),
                    ("diagnostics:read", "Read usage & diagnostics"),
                ]
                record.permissionScopes = orderedScopes.map { wire, label in
                    SettingsMachinePermissionScope(id: wire, label: label, granted: scopes.contains(wire))
                }
            }

            if record.isOnline, (try? requireAttachedSocket(for: record.id)) != nil {
                record.computerUse = await fetchComputerUseReadiness(environmentID: record.id)
            }
            out.append(record)
        }
        return out
    }

    private func fetchComputerUseReadiness(environmentID: String) async -> SettingsComputerUseReadinessInfo? {
        guard let raw = try? await performCanonicalRPC(
            environmentID: environmentID,
            method: "computer_use_permissions",
            paramsJSON: "{}",
            clientRequestID: UUID().uuidString
        ) else {
            return nil
        }
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let perms = (root["computerUsePermissions"] as? [String: Any]) ?? root
        let enabled = (perms["enabled"] as? Bool) ?? (perms["computerUseEnabled"] as? Bool) ?? true
        let state = (perms["state"] as? String)?
            .trimmingCharacters(in: .whitespacesAndNewlines)
            .lowercased()
        let screenRecording = (perms["screenRecording"] as? String) ?? (perms["screenRecordingGranted"] as? Bool).map { $0 ? "granted" : "denied" }
        let accessibility = (perms["accessibility"] as? String) ?? (perms["accessibilityGranted"] as? Bool).map { $0 ? "granted" : "denied" }
        let driverState = (perms["driverState"] as? String)?
            .trimmingCharacters(in: .whitespacesAndNewlines)
            .lowercased()
        let nextStep = (perms["nextStep"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
        var steps: [String] = []
        if let nextStep, !nextStep.isEmpty {
            steps.append(nextStep)
        }
        if let screenRecording, screenRecording.lowercased() != "granted" {
            steps.append("Screen Recording: \(screenRecording)")
        }
        if let accessibility, accessibility.lowercased() != "granted" {
            steps.append("Accessibility: \(accessibility)")
        }
        if driverState == "not_installed" {
            steps.append("Install the Computer Use driver on GOAT desktop.")
        } else if driverState == "missing" {
            steps.append("Computer Use driver is unavailable on this computer.")
        }
        let isStateReady = (state == nil || state == "ready")
        let summary: String
        if !enabled {
            summary = "Computer Use is turned off on this computer."
        } else if !isStateReady {
            switch state {
            case "driver_unavailable":
                summary = "Computer Use driver is unavailable on this computer."
            case "helper_unreachable":
                summary = "Computer Use helper is unreachable on this computer."
            case "identity_unverified":
                summary = "Computer Use helper signing identity could not be verified."
            case "permission_missing":
                summary = "Computer Use needs permissions on this computer."
            default:
                summary = "Computer Use is not ready on this computer."
            }
        } else if driverState == "missing" || driverState == "not_installed" {
            summary = "Computer Use driver is not ready on this computer."
        } else if steps.isEmpty {
            summary = "Computer Use is ready on this computer."
        } else {
            summary = "Computer Use needs permissions on this computer."
        }
        return SettingsComputerUseReadinessInfo(summary: summary, steps: steps)
    }

    // MARK: - Helpers

    private func requireConnectedSettingsHost(_ environmentID: String) throws -> (String, String) {
        let envID = try resolveEnvironmentID(explicit: environmentID)
        let socketID = try requireAttachedSocket(for: envID)
        return (envID, socketID)
    }

    private func waitForSettingsSnapshotIfNeeded(environmentID: String) async {
        let snap = frames.botSettings.snapshot(for: environmentID)
        guard !snap.settingsReceived else { return }
        _ = await frames.botSettings.waitForSettings(
            environmentID: environmentID,
            timeoutNanoseconds: 1_500_000_000,
            isStillConnected: { [weak self] in (try? self?.requireAttachedSocket(for: environmentID)) != nil }
        )
    }
}

/// Live `SettingsHostExecutionMachineServing` backed by `settings.defaultExecutionMachine` +
/// `update_settings` (`phone_policy.rs:647`, `P1-27`).
@MainActor
final class LiveHostExecutionMachineService: SettingsHostExecutionMachineServing {
    private let client: any GoatCoreClientProtocol
    private let machines: @MainActor () -> [SettingsMachineRecord]
    private var loadedEnvironmentID: String?

    init(
        client: any GoatCoreClientProtocol,
        machines: @escaping @MainActor () -> [SettingsMachineRecord]
    ) {
        self.client = client
        self.machines = machines
    }

    private func primaryEnvironmentID() -> String? {
        let all = machines()
        return all.first(where: \.isOnline)?.id ?? all.first?.id
    }

    func load() async throws -> SettingsHostExecutionSnapshot? {
        guard let envID = primaryEnvironmentID(),
              let live = try? await mobileLiveClient(client) else {
            return nil
        }
        loadedEnvironmentID = envID
        return try await live.loadHostExecutionSnapshot(environmentID: envID)
    }

    func save(machineID: String) async throws -> Bool {
        guard let envID = loadedEnvironmentID ?? primaryEnvironmentID(),
              let live = try? await mobileLiveClient(client) else {
            return false
        }
        return try await live.saveDefaultExecutionMachine(environmentID: envID, machineID: machineID)
    }
}

/// Live `SettingsHostAppearanceServing` backed by `read_appearance` and `update_appearance`
/// (`themeAction: { kind: "resetToDefault" }`) per `phone_policy.rs:45-52` (`P1-27`).
@MainActor
final class LiveHostAppearanceService: SettingsHostAppearanceServing {
    private let client: any GoatCoreClientProtocol
    private let preferences: SettingsPreferences
    private let machines: @MainActor () -> [SettingsMachineRecord]

    init(
        client: any GoatCoreClientProtocol,
        preferences: SettingsPreferences,
        machines: @escaping @MainActor () -> [SettingsMachineRecord]
    ) {
        self.client = client
        self.preferences = preferences
        self.machines = machines
    }

    private func primaryEnvironmentID() -> String? {
        let all = machines()
        return all.first(where: \.isOnline)?.id ?? all.first?.id
    }

    func current() async -> SettingsHostAppearance? {
        guard let envID = primaryEnvironmentID(),
              let live = try? await mobileLiveClient(client),
              let reading = try? await live.readHostAppearance(environmentID: envID) else {
            return nil
        }
        if preferences.document.resolvedSyncHostTheme {
            applySyncedThemeIfPresent(reading)
        }
        return reading.appearance
    }

    func resetToDefault() async {
        guard let envID = primaryEnvironmentID(),
              let live = try? await mobileLiveClient(client) else {
            return
        }
        try? await live.resetHostAgentTheme(environmentID: envID)
    }

    func applySyncedThemeIfPresent(_ reading: LiveGoatCoreClient.LiveHostAppearanceReading) {
        guard reading.themeMode != nil || reading.paletteID != nil else { return }
        preferences.update { doc in
            if let mode = reading.themeMode {
                doc.themeMode = mode
            }
            if let palette = reading.paletteID {
                doc.themeId = palette.rawValue
                doc.lightThemeId = palette.rawValue
                doc.darkThemeId = palette.rawValue
            }
        }
    }
}
