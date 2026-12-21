import Foundation

/// Live `SettingsServerControlsServing` wired to `LiveGoatCoreClient` (`update_settings`,
/// `computer_use_permissions`, `resume_computer_use`, `fleet_update_check`) and
/// `RustSettingsSuiteStore` without touching `Sources/Core/**`.
@MainActor
public final class LiveSettingsServerControlsService: SettingsServerControlsServing {
    private let client: any GoatCoreClientProtocol
    private let machines: @MainActor () -> [SettingsMachineRecord]
    private var cachedSettingsByEnv: [String: ServerControlsSettings] = [:]

    public init(
        client: any GoatCoreClientProtocol,
        machines: @escaping @MainActor () -> [SettingsMachineRecord]
    ) {
        self.client = client
        self.machines = machines
    }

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

        let live = try? await mobileLiveClient(client)
        var results: [ServerControlsEnvironmentState] = []
        results.reserveCapacity(selected.count)

        for machine in selected {
            var settings = cachedSettingsByEnv[machine.id] ?? ServerControlsSettings()
            var canWrite = true
            var readiness = machine.computerUse
            var emergencyStopped = false

            if let live {
                let botSnap = live.frames.botSettings.snapshot(for: machine.id)
                canWrite = botSnap.canWriteSettings(connected: machine.isOnline)

                // Hydrate Computer Use readiness & enabled flag directly from live host RPC.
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
                    if let strict = perms["cuaStrictInputGuards"] as? Bool {
                        settings.cuaStrictInputGuards = strict
                    }
                    if let allowed = perms["allowedApps"] as? [String] {
                        settings.cuaAllowedApps = allowed
                    }
                    if let stopped = (perms["emergencyStopped"] as? Bool) ?? (perms["stopped"] as? Bool) {
                        emergencyStopped = stopped
                    }
                    readiness = Self.parseReadiness(perms)
                }
            }

            cachedSettingsByEnv[machine.id] = settings
            results.append(ServerControlsEnvironmentState(
                environmentID: machine.id,
                label: machine.label,
                canWrite: canWrite,
                settings: settings,
                capabilities: .allEnabled,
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
        let payload = ServerControlsWireCodec.encodePatch(patch)
        guard !payload.isEmpty else {
            return cachedSettingsByEnv[environmentID] ?? ServerControlsSettings()
        }
        guard let live = try? await mobileLiveClient(client) else {
            // Preview / in-memory client fallback so preview mode stays interactive without faking live errors.
            var next = cachedSettingsByEnv[environmentID] ?? ServerControlsSettings()
            next.apply(patch)
            cachedSettingsByEnv[environmentID] = next
            return next
        }
        let paramsJSON = LiveGoatCoreClientProjections.encodeJSON(payload)
        let raw = try await live.performCanonicalRPC(
            environmentID: environmentID,
            method: "update_settings",
            paramsJSON: paramsJSON,
            clientRequestID: UUID().uuidString
        )
        var next = cachedSettingsByEnv[environmentID] ?? ServerControlsSettings()
        next.apply(patch)
        if let root = LiveGoatCoreClientProjections.parseJSONObject(raw) {
            let settingsObj = (root["settings"] as? [String: Any]) ?? root
            next = ServerControlsWireCodec.decodeSettings(from: settingsObj, fallback: next)
        }
        cachedSettingsByEnv[environmentID] = next
        return next
    }

    public func removeComputerUseAllowedApp(environmentID: String, app: String) async throws -> [String] {
        let trimmed = app.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "App name cannot be empty.")
        }
        if let live = try? await mobileLiveClient(client) {
            let paramsJSON = LiveGoatCoreClientProjections.encodeJSON(["app": trimmed])
            _ = try await live.performCanonicalRPC(
                environmentID: environmentID,
                method: "remove_computer_use_allowed_app",
                paramsJSON: paramsJSON,
                clientRequestID: UUID().uuidString
            )
        }
        var next = cachedSettingsByEnv[environmentID] ?? ServerControlsSettings()
        next.cuaAllowedApps.removeAll { $0 == trimmed }
        cachedSettingsByEnv[environmentID] = next
        return next.cuaAllowedApps
    }

    public func resumeComputerUse(environmentID: String) async throws -> ComputerUseControlSnapshot {
        guard let sec = client as? any GoatSecondarySettingsClientProtocol else {
            return ComputerUseControlSnapshot(emergencyStopped: false)
        }
        return try await sec.resumeComputerUse(environmentID: environmentID)
    }

    public func checkFleetUpdates(environmentID: String) async throws -> FleetUpdateCheckSnapshot {
        guard let sec = client as? any GoatSecondarySettingsClientProtocol else {
            throw GoatCoreError.rpcFailure(message: "Fleet update check is unavailable for this client.")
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
        let summary: String
        if !enabled {
            summary = "Computer Use is turned off on this computer."
        } else if state == "ready" || (state == nil && steps.isEmpty) {
            summary = "Computer Use is ready on this computer."
        } else {
            summary = "Computer Use needs permissions on this computer."
        }
        return SettingsComputerUseReadinessInfo(summary: summary, steps: steps)
    }
}
