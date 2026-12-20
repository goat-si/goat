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
