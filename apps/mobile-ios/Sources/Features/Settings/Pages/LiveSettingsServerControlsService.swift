import Foundation

/// Process-lifetime confirmed settings cache keyed by `environmentID` so navigating back and
/// re-entering Server Controls pages retains host-confirmed values within the session.
@MainActor
final class ServerControlsConfirmedCache {
    static let shared = ServerControlsConfirmedCache()
    private var byEnv: [String: ServerControlsSettings] = [:]
    private var hydratedEnvs: Set<String> = []
    private var emergencyStoppedByEnv: [String: Bool] = [:]

    func get(_ envID: String) -> ServerControlsSettings? { byEnv[envID] }
    func set(_ settings: ServerControlsSettings, for envID: String, hydrated: Bool? = nil) {
        byEnv[envID] = settings
        if let hydrated {
            if hydrated { hydratedEnvs.insert(envID) } else { hydratedEnvs.remove(envID) }
        }
    }
    func isHydrated(_ envID: String) -> Bool { hydratedEnvs.contains(envID) }
    func emergencyStopped(_ envID: String) -> Bool? { emergencyStoppedByEnv[envID] }
    func setEmergencyStopped(_ stopped: Bool, for envID: String) { emergencyStoppedByEnv[envID] = stopped }
    func clear(_ envID: String) {
        byEnv.removeValue(forKey: envID)
        hydratedEnvs.remove(envID)
        emergencyStoppedByEnv.removeValue(forKey: envID)
    }
}

/// Live `SettingsServerControlsServing` wired to `LiveGoatCoreClient` (`subscribe_settings`,
/// `update_settings`, `computer_use_permissions`, `rescan_global_skills`, `resume_computer_use`,
/// `fleet_update_check`) and `RustSettingsSuiteStore` strictly within `Sources/Features/Settings/**`.
@MainActor
public final class LiveSettingsServerControlsService: SettingsServerControlsServing {
    private let client: any GoatCoreClientProtocol
    private let machines: @MainActor () -> [SettingsMachineRecord]
    private let cache: ServerControlsConfirmedCache
    private let liveReadTimeout: Duration

    public convenience init(
        client: any GoatCoreClientProtocol,
        machines: @escaping @MainActor () -> [SettingsMachineRecord]
    ) {
        self.init(client: client, machines: machines, cache: .shared, liveReadTimeout: .milliseconds(1500))
    }

    init(
        client: any GoatCoreClientProtocol,
        machines: @escaping @MainActor () -> [SettingsMachineRecord],
        cache: ServerControlsConfirmedCache = .shared,
        liveReadTimeout: Duration = .milliseconds(1500)
    ) {
        self.client = client
        self.machines = machines
        self.cache = cache
        self.liveReadTimeout = liveReadTimeout
    }

    private var isPreviewClient: Bool { client is PreviewGoatCoreClient }

    public func loadEnvironments(environmentIDs: [String]) async throws -> [ServerControlsEnvironmentState] {
        let allMachines = machines()
        let selected: [SettingsMachineRecord]
        if environmentIDs.isEmpty {
            selected = allMachines.filter(\.isOnline)
        } else {
            let set = Set(environmentIDs)
            selected = allMachines.filter { set.contains($0.id) && $0.isOnline }
        }
        guard !selected.isEmpty else { return [] }

        let live: LiveGoatCoreClient?
        if isPreviewClient {
            live = nil
        } else {
            // Propagate real transport / cutover errors instead of silently faking defaults.
            live = try await mobileLiveClient(client)
        }

        var results: [ServerControlsEnvironmentState] = []
        results.reserveCapacity(selected.count)

        for machine in selected {
            var settings = cache.get(machine.id) ?? ServerControlsSettings()
            var hydratedFromHost = isPreviewClient || cache.isHydrated(machine.id)
            var canWrite = isPreviewClient
            var readiness = machine.computerUse
            var emergencyStopped = cache.emergencyStopped(machine.id) ?? false

            var resolvedCapabilities: ServerControlsCapabilities = isPreviewClient ? .allEnabled : .goat2Host
            if let live {
                if !live.frames.botSettings.snapshot(for: machine.id).settingsReceived {
                    _ = await live.frames.botSettings.waitForSettings(
                        environmentID: machine.id,
                        timeoutNanoseconds: 1_500_000_000,
                        isStillConnected: { (try? live.requireAttachedSocket(for: machine.id)) != nil }
                    )
                }
                let botSnap = live.frames.botSettings.snapshot(for: machine.id)
                canWrite = botSnap.canWriteSettings(connected: machine.isOnline)
                let canOperate = botSnap.canOperate(connected: machine.isOnline)
                resolvedCapabilities.projectSettingsOverrides = canOperate

                // Bounded one-shot `subscribe_settings` hydration (`S1-P0-4`) so `blockedBrowserHosts`,
                // `cuaStrictInputGuards`, `finalConfirm`, `agentToolListing`, and host booleans are
                // read from live `HostSettings` before any mutation.
                if let liveSnap = await live.readLiveServerControlsSnapshot(
                    environmentID: machine.id,
                    fallback: settings,
                    timeout: liveReadTimeout
                ) {
                    settings = liveSnap.settings
                    hydratedFromHost = true
                }

                // Hydrate live host-wide emergency stop state from `HostFrame::ComputerUseState`
                // (`crates/goat2-host-ws/src/ws/connection.rs:136-141`).
                emergencyStopped = live.frames.livePreview.computerUseEmergencyStopped(for: machine.id)

                // Hydrate Computer Use `enabled` and readiness from canonical `computer_use_permissions`.
                // `cuaStrictInputGuards` is NOT in `ComputerUsePermissions` and stays `nil` unless
                // confirmed by `HostSettings`.
                let reqID = UUID().uuidString
                if let raw = try? await live.performCanonicalRPC(
                    environmentID: machine.id,
                    method: "computer_use_permissions",
                    paramsJSON: "{}",
                    clientRequestID: reqID
                ), let root = LiveGoatCoreClientProjections.parseJSONObject(raw) {
                    _ = try? RustSettingsSuiteStore.shared.hydrateSectionJSON(
                        environmentID: machine.id,
                        section: .computerUse,
                        payloadJSON: raw
                    )
                    let perms = (root["computerUsePermissions"] as? [String: Any]) ?? root
                    if let enabled = (perms["enabled"] as? Bool) ?? (perms["computerUseEnabled"] as? Bool) {
                        settings.enableCua = enabled
                    }
                    readiness = Self.parseReadiness(perms)
                }

                // Discover built-in skills supported by this host via `rescan_global_skills` (and only
                // populate `disabledBuiltInSkills` from it when `HostSettings` did not hydrate).
                if let sec = client as? any GoatSecondarySettingsClientProtocol,
                   let skillsInv = try? await sec.rescanGlobalSkills(
                       environmentID: machine.id,
                       threadID: nil,
                       cwd: nil,
                       includeBuiltIn: true
                   ) {
                    let builtIns = skillsInv.skills.filter { SettingsSkillsModel.isBuiltInScope($0.scope) }
                    if !builtIns.isEmpty {
                        let knownNames = Set(builtIns.map(\.name))
                        var advertised = resolvedCapabilities.builtInSkills
                        for candidate in ServerBuiltInSkillName.allCases where knownNames.contains(candidate.rawValue) && !advertised.contains(candidate) {
                            advertised.append(candidate)
                        }
                        resolvedCapabilities.builtInSkills = advertised
                        if !hydratedFromHost {
                            settings.disabledBuiltInSkills = builtIns.filter { !$0.enabled }.map(\.name)
                        }
                    }
                }
            }

            cache.set(settings, for: machine.id, hydrated: hydratedFromHost)
            cache.setEmergencyStopped(emergencyStopped, for: machine.id)
            results.append(ServerControlsEnvironmentState(
                environmentID: machine.id,
                label: machine.label,
                canWrite: canWrite,
                settings: settings,
                capabilities: resolvedCapabilities,
                computerUseReadiness: readiness,
                computerUseEmergencyStopped: emergencyStopped
            ))
        }
        return results
    }

    public func updateSettings(
        environmentID: String,
        patch: ServerControlsPatch
    ) async throws -> ServerControlsSettings {
        if isPreviewClient {
            var next = cache.get(environmentID) ?? ServerControlsSettings()
            next.apply(patch)
            cache.set(next, for: environmentID, hydrated: true)
            return next
        }

        // Fail closed on transport/cutover errors and only send canonical GOAT 2 `update_settings` keys.
        guard !ServerControlsWireCodec.encodePatch(patch, wireContract: .goat2).isEmpty else {
            throw GoatCoreError.rpcFailure(
                message: "This host setting is only supported on GOAT desktop or web."
            )
        }
        let live = try await mobileLiveClient(client)
        guard live.frames.botSettings.snapshot(for: environmentID).canWriteSettings(connected: true) else {
            throw GoatCoreError.rpcFailure(
                message: "This phone does not have permission to change settings on this computer."
            )
        }
        // Fail closed if writing full-replacement `blockedBrowserHosts` without prior HostSettings
        // hydration (`S1-P0-4`): hydrate first, and refuse to send a pre-hydration replacement list
        // whenever the host has existing entries (or did not respond) so existing entries can never
        // be silently wiped.
        if patch.blockedBrowserHosts != nil, !cache.isHydrated(environmentID) {
            let unhydratedBaseline = cache.get(environmentID)?.blockedBrowserHosts ?? []
            guard let liveSnap = await live.readLiveServerControlsSnapshot(
                environmentID: environmentID,
                fallback: cache.get(environmentID) ?? ServerControlsSettings(),
                timeout: liveReadTimeout
            ) else {
                throw GoatCoreError.rpcFailure(
                    message: "Could not load current host settings before updating blocked browser hosts. Try again."
                )
            }
            cache.set(liveSnap.settings, for: environmentID, hydrated: true)
            if !liveSnap.settings.blockedBrowserHosts.isEmpty
                || liveSnap.settings.blockedBrowserHosts != unhydratedBaseline {
                throw GoatCoreError.rpcFailure(
                    message: "Loaded existing blocked browser hosts from this computer. Refresh and try again."
                )
            }
        }
        let payload = ServerControlsWireCodec.encodePatch(patch, wireContract: .goat2)
        let paramsJSON = LiveGoatCoreClientProjections.encodeJSON(payload)
        let raw = try await live.performCanonicalRPC(
            environmentID: environmentID,
            method: "update_settings",
            paramsJSON: paramsJSON,
            clientRequestID: UUID().uuidString
        )
        var next = cache.get(environmentID) ?? ServerControlsSettings()
        next.apply(patch)
        var confirmedFromHost = cache.isHydrated(environmentID)
        if let root = LiveGoatCoreClientProjections.parseJSONObject(raw) {
            let settingsObj = (root["settings"] as? [String: Any]) ?? root
            next = ServerControlsWireCodec.decodeSettings(from: settingsObj, fallback: next)
            if root["settings"] is [String: Any] { confirmedFromHost = true }
        }
        cache.set(next, for: environmentID, hydrated: confirmedFromHost)
        return next
    }

    public func removeComputerUseAllowedApp(environmentID: String, app: String) async throws -> [String] {
        try await removeComputerUseAllowedApp(environmentID: environmentID, threadID: nil, app: app)
    }

    public func removeComputerUseAllowedApp(
        environmentID: String,
        threadID: String?,
        app: String
    ) async throws -> [String] {
        let trimmed = app.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "App name cannot be empty.")
        }
        if isPreviewClient {
            var next = cache.get(environmentID) ?? ServerControlsSettings()
            next.cuaAllowedApps.removeAll { $0 == trimmed }
            cache.set(next, for: environmentID)
            return next.cuaAllowedApps
        }
        let live = try await mobileLiveClient(client)
        guard let sec = client as? any GoatSecondarySettingsClientProtocol else {
            throw GoatCoreError.rpcFailure(
                message: "Removing always-allowed Computer Use apps is unavailable on this client."
            )
        }
        let targetThreadIDs: [String]
        if let explicit = threadID?.trimmingCharacters(in: .whitespacesAndNewlines), !explicit.isEmpty {
            targetThreadIDs = [explicit]
        } else {
            let envThreads = live.frames.liveThreads().filter { $0.machineID == environmentID }
            var matched: [String] = []
            for thread in envThreads {
                if let appsSnap = try? await sec.listComputerUseApps(threadID: thread.id),
                   appsSnap.apps.contains(trimmed) {
                    matched.append(thread.id)
                }
            }
            targetThreadIDs = matched
        }
        guard !targetThreadIDs.isEmpty else {
            throw GoatCoreError.rpcFailure(
                message: "No active thread holds a Computer Use grant for \(trimmed) on this computer. Remove global app grants from GOAT on desktop."
            )
        }
        var latestRemaining: [String] = []
        for scopedThreadID in targetThreadIDs {
            let revoked = try await sec.revokeComputerUseApp(threadID: scopedThreadID, app: trimmed)
            latestRemaining = revoked.apps
        }
        var next = cache.get(environmentID) ?? ServerControlsSettings()
        next.cuaAllowedApps = latestRemaining
        cache.set(next, for: environmentID)
        return latestRemaining
    }

    public func resumeComputerUse(environmentID: String) async throws -> ComputerUseControlSnapshot {
        if isPreviewClient {
            cache.setEmergencyStopped(false, for: environmentID)
            return ComputerUseControlSnapshot(emergencyStopped: false)
        }
        guard let sec = client as? any GoatSecondarySettingsClientProtocol else {
            throw GoatCoreError.rpcFailure(message: "Computer Use control is unavailable on this client.")
        }
        let snap = try await sec.resumeComputerUse(environmentID: environmentID)
        cache.setEmergencyStopped(snap.stopped, for: environmentID)
        if let live = try? await mobileLiveClient(client) {
            live.frames.livePreview.setComputerUseEmergencyStopped(snap.stopped, for: environmentID)
        }
        return snap
    }

    public func checkFleetUpdates(environmentID: String) async throws -> FleetUpdateCheckSnapshot {
        guard let sec = client as? any GoatSecondarySettingsClientProtocol else {
            throw GoatCoreError.rpcFailure(message: "Fleet update check is unavailable on this client.")
        }
        return try await sec.fleetUpdateCheck(
            environmentID: environmentID,
            includeRuntimes: true,
            force: true,
            hosts: ["local"]
        )
    }

    private static func parseReadiness(_ perms: [String: Any]) -> SettingsComputerUseReadinessInfo {
        let enabled = (perms["enabled"] as? Bool) ?? (perms["computerUseEnabled"] as? Bool) ?? true
        let state = (perms["state"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let screenRecording = (perms["screenRecording"] as? String)
            ?? (perms["screenRecordingGranted"] as? Bool).map { $0 ? "granted" : "denied" }
        let accessibility = (perms["accessibility"] as? String)
            ?? (perms["accessibilityGranted"] as? Bool).map { $0 ? "granted" : "denied" }
        let driverState = (perms["driverState"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        var steps: [String] = []
        if let next = (perms["nextStep"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), !next.isEmpty {
            steps.append(next)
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
        let summary: String
        if !enabled {
            summary = "Computer Use is turned off on this computer."
        } else if state != nil && state != "ready" {
            switch state {
            case "driver_unavailable": summary = "Computer Use driver is unavailable on this computer."
            case "helper_unreachable": summary = "Computer Use helper is unreachable on this computer."
            case "identity_unverified": summary = "Computer Use helper signing identity could not be verified."
            case "permission_missing": summary = "Computer Use needs permissions on this computer."
            default: summary = "Computer Use is not ready on this computer."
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
}
