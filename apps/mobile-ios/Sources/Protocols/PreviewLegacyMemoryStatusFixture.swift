import Foundation

// apps/mobile/src/testing/memoryNativeHarness.tsx:557-631.
enum PreviewLegacyMemoryStatusFixture {
    static func make(pendingSync: Int, includeRetainedLocalSpaceId: Bool, hubEnabled: Bool = true) throws -> GoatCoreLegacyMemorySyncStatus {
        let null = NSNull()
        let metrics = ["memoryLogicalBytes", "memoryAllocatedBytes", "ftsAllocatedBytes", "dbFileBytes", "walBytes", "freelistBytes"]
        let deltas: [[String: Any]] = [1, 7, 30].flatMap { days in
            metrics.map { metric in
                ["days": days, "metric": metric, "status": "unavailable", "baselineAtUtc": null,
                 "currentAtUtc": null, "elapsedMs": null, "deltaBytes": null, "reason": "missing_baseline"]
            }
        }
        let coverage: [String: Any] = ["status": "available", "eligibleItems": 0, "indexedItems": 0,
                                       "unindexedItems": 0, "projectionWatermark": 0]
        let processing: [String: Any] = ["lastReceivedHubSequence": 0, "receiveLag": null, "deferred": 0,
            "oldestDeferredAtUtc": null, "unindexedItems": 0, "scannerHeldItems": 0, "scannerPendingItems": 0,
            "missingParentItems": 0, "pendingCleanupItems": 0, "reportBacklog": 0, "reportFailed": 0,
            "hubAdmissionFailures": 0, "indexCoverage": coverage]
        let compaction: [String: Any] = ["lastRunAtUtc": null, "removedRows": 0, "reclaimedLogicalBytes": 0,
                                          "reclaimableLogicalBytes": 0, "blockedReasons": []]
        let fts: [String: Any] = ["state": "open", "changedAtUtc": null, "lastMeasuredAtUtc": null,
                                   "allocatedBytes": null, "measurementStatus": "unavailable"]
        let storage: [String: Any] = ["quotas": [], "tables": [], "measuredAtUtc": null, "dbFileBytes": null,
            "walBytes": null, "freelistBytes": null, "freelistRatio": null, "retentionFloor": 0,
            "checkpointSequence": 0, "compaction": compaction, "ftsAdmission": fts,
            "growth": ["current": null, "deltas": deltas], "warnings": []]
        let localSpace = "00000000-0000-4000-8000-000000000001"
        var object: [String: Any] = ["memorySpaceId": hubEnabled ? localSpace as Any : null, "state": hubEnabled ? "online" : "disabled",
            "pendingSync": pendingSync, "quarantined": 0, "parked": 0, "lastSuccessfulSyncAtUtc": null,
            "lastHubSequence": 0, "processing": processing, "storage": storage]
        if includeRetainedLocalSpaceId { object["retainedLocalSpaceId"] = hubEnabled ? null as Any : localSpace as Any }
        let data = try JSONSerialization.data(withJSONObject: object)
        return try JSONDecoder().decode(GoatCoreLegacyMemorySyncStatus.self, from: data)
    }
}
