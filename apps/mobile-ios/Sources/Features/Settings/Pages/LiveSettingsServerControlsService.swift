import Foundation

/// Process-lifetime confirmed settings cache keyed by `environmentID` so navigating back and
/// re-entering Server Controls pages retains host-confirmed values within the session.
@MainActor
final class ServerControlsConfirmedCache {
    static let shared = ServerControlsConfirmedCache()
    private var byEnv: [String: ServerControlsSettings] = [:]

    func get(_ envID: String) -> ServerControlsSettings? { byEnv[envID] }
    func set(_ settings: ServerControlsSettings, for envID: String) { byEnv[envID] = settings }
    func clear(_ envID: String) { byEnv.removeValue(forKey: envID) }
}

/// Live `SettingsServerControlsServing` wired to `LiveGoatCoreClient` (`update_settings`,
/// `computer_use_permissions`, `rescan_global_skills`, `resume_computer_use`, `fleet_update_check`)
/// and `RustSettingsSuiteStore` strictly within `Sources/Features/Settings/**`.
@MainActor
public final class LiveSettingsServerControlsService: SettingsServerControlsServing {
    private let client: any GoatCoreClientProtocol
    private let machines: @MainActor () -> [SettingsMachineRecord]
    private let cache: ServerControlsConfirmedCache

    public init(
        client: any GoatCoreClientProtocol,
        machines: @escaping @MainActor () -> [SettingsMachineRecord]
    ) {
        self.client = client
        self.machines = machines
        self.cache = .shared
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
            var canWrite = isPreviewClient
            var readiness = machine.computerUse
            let emergencyStopped = false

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

                // Hydrate Computer Use `enabled` + readiness strictly from canonical `computer_use_permissions`.
                // `cuaStrictInputGuards` is NOT in `ComputerUsePermissions` and stays `nil` unless confirmed
                // from a live `HostSettings` payload (never fabricated as `false`).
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

                // Hydrate live built-in skill enabled/disabled status from `rescan_global_skills`.
                if let sec = client as? any GoatSecondarySettingsClientProtocol,
                   let skillsInv = try? await sec.rescanGlobalSkills(
                       environmentID: machine.id,
                       threadID: nil,
                       cwd: nil,
                       includeBuiltIn: true
                   ) {
                    let disabledBuiltIns = skillsInv.skills
                        .filter { SettingsSkillsModel.isBuiltInScope($0.scope) && !$0.enabled }
                        .map(\.name)
                    settings.disabledBuiltInSkills = disabledBuiltIns
                }
            }

            cache.set(settings, for: machine.id)
            results.append(ServerControlsEnvironmentState(
                environmentID: machine.id,
                label: machine.label,
                canWrite: canWrite,
                settings: settings,
                capabilities: isPreviewClient ? .allEnabled : .goat2Host,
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
            cache.set(next, for: environmentID)
            return next
        }

        // Fail closed on transport/cutover errors and only send canonical GOAT 2 `update_settings` keys.
        let payload = ServerControlsWireCodec.encodePatch(patch, wireContract: .goat2)
        guard !payload.isEmpty else {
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
        let paramsJSON = LiveGoatCoreClientProjections.encodeJSON(payload)
        let raw = try await live.performCanonicalRPC(
            environmentID: environmentID,
            method: "update_settings",
            paramsJSON: paramsJSON,
            clientRequestID: UUID().uuidString
        )
        var next = cache.get(environmentID) ?? ServerControlsSettings()
        next.apply(patch)
        if let root = LiveGoatCoreClientProjections.parseJSONObject(raw) {
            let settingsObj = (root["settings"] as? [String: Any]) ?? root
            next = ServerControlsWireCodec.decodeSettings(from: settingsObj, fallback: next)
        }
        cache.set(next, for: environmentID)
        return next
    }

    public func removeComputerUseAllowedApp(environmentID: String, app: String) async throws -> [String] {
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
        // GOAT 2 host enforces app revocation as LocalUiOnly and requires a thread-scoped
        // `revoke_computer_use_app`; never send a non-existent RPC or fake local removal.
        throw GoatCoreError.rpcFailure(
            message: "Removing always-allowed Computer Use apps is only available from GOAT on desktop."
        )
    }

    public func resumeComputerUse(environmentID: String) async throws -> ComputerUseControlSnapshot {
        if isPreviewClient {
            return ComputerUseControlSnapshot(emergencyStopped: false)
        }
        guard let sec = client as? any GoatSecondarySettingsClientProtocol else {
            throw GoatCoreError.rpcFailure(message: "Computer Use control is unavailable on this client.")
        }
        return try await sec.resumeComputerUse(environmentID: environmentID)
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
