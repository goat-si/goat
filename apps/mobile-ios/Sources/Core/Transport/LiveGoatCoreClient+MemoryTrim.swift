import Foundation

/// Summary of volatile Swift caches evicted during a memory-pressure or manual cache trim.
struct VolatileCacheTrimStats: Sendable, Equatable {
    let evictedEntries: UInt64
    let estimatedBytes: UInt64
}

extension LiveGoatCoreClient {
    /// Releases bounded volatile caches under memory pressure or user "Clear volatile cache".
    func trimVolatileCaches() {
        _ = trimVolatileCachesWithReport()
    }

    /// Releases all volatile Swift caches (workspace snapshot cache, derived frame projections,
    /// parsed bot caches, offline shell summary, hot-shell memory copy, attachment previews,
    /// diff/PR/usage/terminal/RPC caches, file tree cache, and history pages) and reports real
    /// evicted entry and estimated byte counts.
    @discardableResult
    func trimVolatileCachesWithReport() -> VolatileCacheTrimStats {
        let clientStats: (entries: UInt64, bytes: UInt64) = lock.withLock {
            var entries: UInt64 = 0
            var bytes: UInt64 = 0

            if let snapshot = cachedWorkspaceSnapshot {
                let threadCount = UInt64(snapshot.threads.count)
                let machineCount = UInt64(snapshot.machines.count)
                let botCount = UInt64(snapshot.bots.count)
                entries &+= max(1, threadCount &+ machineCount &+ botCount)
                bytes &+= (threadCount &* 1_024) &+ (machineCount &* 512) &+ (botCount &* 512)
                cachedWorkspaceSnapshot = nil
            }
            cachedWorkspaceSnapshotKey = nil

            if let hotShell = cachedHotShellSnapshot {
                let count = UInt64(hotShell.cards.count + hotShell.machines.count + hotShell.bots.count)
                entries &+= max(1, count)
                bytes &+= count &* 384
                cachedHotShellSnapshot = nil
            }

            if let offline = cachedOfflineShellSummary {
                entries &+= UInt64(max(1, offline.byMachine.count))
                bytes &+= UInt64(offline.byMachine.count) &* 128
            }
            invalidateOfflineShellSummaryLocked()

            entries &+= UInt64(cachedDiffRefsByKey.count)
            bytes &+= UInt64(cachedDiffRefsByKey.count) &* 128
            cachedDiffRefsByKey.removeAll()

            entries &+= UInt64(cachedDiffFileMetaByKey.count)
            bytes &+= UInt64(cachedDiffFileMetaByKey.count) &* 192
            cachedDiffFileMetaByKey.removeAll()

            entries &+= UInt64(cachedReviewCommentsList.count)
            bytes &+= UInt64(cachedReviewCommentsList.count) &* 512
            cachedReviewCommentsList.removeAll()

            for item in cachedUsageLedgerByEnv.values {
                entries &+= 1
                bytes &+= UInt64(item.rawJSON.utf8.count)
            }
            cachedUsageLedgerByEnv.removeAll()

            for item in cachedPRListPagesByKey.values {
                let prCount = UInt64(max(1, item.page.items.count))
                entries &+= prCount
                bytes &+= prCount &* 512
            }
            cachedPRListPagesByKey.removeAll()

            entries &+= UInt64(cachedPRStatsByKey.count)
            bytes &+= UInt64(cachedPRStatsByKey.count) &* 64
            cachedPRStatsByKey.removeAll()

            entries &+= UInt64(uploadedAttachmentPreviewsByKey.count)
            bytes &+= UInt64(max(0, uploadedAttachmentPreviewTotalBytes))
            uploadedAttachmentPreviewsByKey.removeAll()
            uploadedAttachmentPreviewOrder.removeAll()
            uploadedAttachmentPreviewTotalBytes = 0

            if !cachedPullRequests.isEmpty {
                entries &+= UInt64(cachedPullRequests.count)
                bytes &+= UInt64(cachedPullRequests.count) &* 512
                cachedPullRequests.removeAll()
            }
            if !composerConfigByScopedThread.isEmpty {
                entries &+= UInt64(composerConfigByScopedThread.count)
                bytes &+= UInt64(composerConfigByScopedThread.count) &* 256
                composerConfigByScopedThread.removeAll()
            }
            if !maxSeqByScopedThread.isEmpty {
                entries &+= UInt64(maxSeqByScopedThread.count)
                bytes &+= UInt64(maxSeqByScopedThread.count) &* 64
                maxSeqByScopedThread.removeAll()
            }
            if !uploadedAttachmentsByKey.isEmpty {
                entries &+= UInt64(uploadedAttachmentsByKey.count)
                bytes &+= UInt64(uploadedAttachmentsByKey.count) &* 256
                uploadedAttachmentsByKey.removeAll()
            }
            if !earlyRPCResponses.isEmpty {
                entries &+= UInt64(earlyRPCResponses.count)
                for result in earlyRPCResponses.values {
                    if case .success(let payload) = result, let payload {
                        bytes &+= UInt64(payload.utf8.count)
                    } else {
                        bytes &+= 128
                    }
                }
                earlyRPCResponses.removeAll()
                earlyRPCOrder.removeAll()
            }
            if !cachedTerminals.isEmpty {
                entries &+= UInt64(cachedTerminals.count)
                bytes &+= UInt64(cachedTerminals.count) &* 512
                cachedTerminals.removeAll()
            }

            outboxEmptyConfirmedEnvs.removeAll()
            let allKeys = Set(machineOrder).union(outboxGenerationByEnv.keys)
            for envID in allKeys {
                outboxGenerationByEnv[envID] = (outboxGenerationByEnv[envID] ?? 0) &+ 1
            }
            return (entries, bytes)
        }

        let fileTreeScopes = UInt64(fileTreeCache.cachedScopeCount)
        fileTreeCache.trimMemory()

        let foldedThreads = UInt64(historyPages.foldedTurnsThreadCountForTesting)
        historyPages.clearAll()

        let frameStats = frames.trimDerivedCaches()
        let expiredAssets = LiveLoopbackAssetServer.shared.trimExpired()

        let totalEntries = clientStats.entries &+ frameStats.evictedEntries &+ fileTreeScopes &+ foldedThreads &+ expiredAssets.entries
        let totalBytes = clientStats.bytes
            &+ frameStats.estimatedBytes
            &+ (fileTreeScopes &* 4_096)
            &+ (foldedThreads &* 2_048)
            &+ expiredAssets.bytes
        return VolatileCacheTrimStats(evictedEntries: totalEntries, estimatedBytes: totalBytes)
    }
}
