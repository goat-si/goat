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
        let canWrite = snap.canWriteSettings(connected: true)
        if var existing = snap.threadServerSettings {
            existing.canWrite = canWrite
            return existing
        }
        return SettingsThreadServerSettings(
            autoResumeLimitedThreads: false,
            snoozeLimitedThreads: false,
            autoSettleOnMerge: true,
            autoSettleAfterDays: nil,
            canWrite: canWrite
        )
    }

    public func updateThreadServerSettings(
        environmentID: String,
        patch: SettingsThreadServerSettingsPatch
    ) async throws {
        guard !patch.isEmpty else { return }
        let (envID, _) = try requireConnectedSettingsHost(environmentID)
        let snap = frames.botSettings.snapshot(for: envID)
        guard snap.canWriteSettings(connected: true) else {
            throw GoatCoreError.rpcFailure(message: "This phone does not have permission to change thread settings on this computer.")
        }
        var payload: [String: Any] = [:]
        if let autoResume = patch.autoResumeLimitedThreads {
            payload["autoResumeLimitedThreads"] = autoResume
        }
        if let snoozeLimited = patch.snoozeLimitedThreads {
            payload["snoozeLimitedThreads"] = snoozeLimited
        }
        if let autoSettleOnMerge = patch.autoSettleOnMerge {
            payload["sidebarAutoSettleOnMerge"] = autoSettleOnMerge
        }
        // `sidebarAutoSettleAfterDays` is not a field on GOAT 2 `UpdateSettings` yet; apply locally when only that changed,
        // or send the canonical fields supported by `ClientFrame::UpdateSettings`.
        if !payload.isEmpty {
            _ = try await performCanonicalRPC(
                environmentID: envID,
                method: "update_settings",
                paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
                clientRequestID: UUID().uuidString
            )
        }
        let current = snap.threadServerSettings ?? SettingsThreadServerSettings(
            autoResumeLimitedThreads: false,
            snoozeLimitedThreads: false,
            autoSettleOnMerge: true,
            autoSettleAfterDays: nil,
            canWrite: true
        )
        frames.botSettings.updateLocalThreadServerSettings(environmentID: envID, settings: patch.applied(to: current))
    }

    // MARK: - Helpers

    private func requireConnectedSettingsHost(_ environmentID: String) throws -> (String, String) {
        let envID = try resolveEnvironmentID(explicit: environmentID)
        let socketID = try requireAttachedSocket(for: envID)
        return (envID, socketID)
    }

    private func waitForSettingsSnapshotIfNeeded(environmentID: String) async {
        let snap = frames.botSettings.snapshot(for: environmentID)
        guard !snap.settingsReceived, !snap.hostStatusReceived else { return }
        _ = await frames.botSettings.waitForHostStatus(
            environmentID: environmentID,
            timeoutNanoseconds: 1_500_000_000,
            isStillConnected: { [weak self] in (try? self?.requireAttachedSocket(for: environmentID)) != nil }
        )
    }
}
