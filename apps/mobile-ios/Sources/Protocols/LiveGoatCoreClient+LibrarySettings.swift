import Foundation

extension LiveGoatCoreClient {
    // MARK: - Library & Settings

    public func loadLibrarySettings(identity: GoatAppIdentity) async throws -> LibrarySettingsSnapshot {
        let metrics = bridge.metricsSnapshot()
        let (privacy, appearance, cleared, machineCount) = lock.withLock {
            (notificationPrivacy, appearancePreference, lastClearedLabel, machineOrder.count)
        }
        let storage = StorageCacheBreakdown(
            volatileRenderCacheBytes: Int64(metrics.ffiDrainBytesTotal),
            volatileMediaThumbnailBytes: 0,
            volatileOfflineThreadsBytes: 0,
            durableMetadataCount: machineCount,
            pairedMachineCredentialsCount: machineCount,
            lastClearedLabel: cleared
        )
        let diagnostics = DiagnosticsSnapshot(
            appVersion: Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String ?? "1.0.0",
            buildNumber: Bundle.main.infoDictionary?["CFBundleVersion"] as? String ?? "1",
            flavorLabel: identity.displayName,
            penChannelLabel: identity.penChannel.rawValue,
            bundleIdentifier: identity.bundleIdentifier,
            activeRouteSummary: "FFI batches=\(metrics.ffiDrainBatchesTotal) events=\(metrics.rustInternalEventsTotal) rpc=\(metrics.rpcRequestsSentTotal)/\(metrics.rpcResponsesReceivedTotal)",
            sqliteSuspensionSummary: "open=\(metrics.activeOpenConnections) quiesces=\(metrics.quiesceCount) surface=\(metrics.activeSurface)"
        )
        return LibrarySettingsSnapshot(
            notificationPrivacy: privacy,
            appearance: appearance,
            storage: storage,
            diagnostics: diagnostics
        )
    }

    public func updateNotificationPrivacy(_ mode: NotificationPrivacyMode) async throws -> NotificationPrivacyMode {
        lock.withLock { notificationPrivacy = mode }
        return mode
    }

    public func updateAppearancePreference(_ preference: AppearancePreference) async throws -> AppearancePreference {
        lock.withLock { appearancePreference = preference }
        return preference
    }

    public func clearVolatileCache() async throws -> StorageCacheBreakdown {
        _ = bridge.trimMemory()
        trimVolatileCaches()
        ThreadInlineMarkdownRenderer.trimMemory()
        InlineMarkdownParser.trimMemory()
        MarkdownBlockParser.trimMemory()
        BotStatusLinePlainLineCache.clear()
        let count = lock.withLock { () -> Int in
            lastClearedLabel = "Just now"
            return machineOrder.count
        }
        return StorageCacheBreakdown(
            volatileRenderCacheBytes: 0,
            volatileMediaThumbnailBytes: 0,
            volatileOfflineThreadsBytes: 0,
            durableMetadataCount: count,
            pairedMachineCredentialsCount: count,
            lastClearedLabel: "Just now"
        )
    }
}
