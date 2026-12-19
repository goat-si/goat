import Foundation

/// Presentation helpers for the legacy Memory route.
/// RN truth: origin/goat2 packages/client-runtime/src/memoryPresentation.ts:26-493,
/// packages/goat2-client/src/shared/memoryBrowsing.ts:8-38,
/// and apps/mobile/src/features/settings/SettingsMemoryRouteScreen.logic.ts:48-72.
public enum SettingsMemoryLegacyPresentation {
    public static let forgetImportNotice =
        "The provider's original conversation stays, but forgotten content is never imported again."
    public static let maxReportAutoAttempts = 10
    public static let storeFullLabel = "Memory storage is full"

    /// memoryPresentation.ts:121-126
    public static func localSpace(from status: GoatCoreLegacyMemorySyncStatus?) -> String? {
        guard let status, status.state != "bootstrapping" else { return nil }
        return status.state == "disabled" ? status.retainedLocalSpaceId : status.memorySpaceId
    }

    /// SettingsMemoryRouteScreen.logic.ts:48-54
    public static func expectedHeads(for item: GoatCoreLegacyMemoryItem) -> [String] {
        if item.status == "active", let revisionID = item.revision?.revisionId {
            return [revisionID]
        }
        if item.status == "quarantined", let heads = item.conflict?.heads {
            return heads.sorted()
        }
        return []
    }

    /// SettingsMemoryRouteScreen.logic.ts:62-72
    public static func scopeForSelection(
        kind: String,
        projectKey: GoatCoreLegacyMemoryProjectKey?,
        thread: GoatCoreLegacyMemoryThreadRef?
    ) -> GoatCoreLegacyMemoryScope? {
        switch kind {
        case "user":
            return .user
        case "project":
            return projectKey.map { .project(projectKey: $0) }
        case "thread":
            return thread.map { .thread(thread: $0, projectKey: projectKey) }
        default:
            return nil
        }
    }

    /// memoryBrowsing.ts:22-30
    public static func preview(for text: String) -> String {
        String(text.prefix(120))
    }

    /// memoryBrowsing.ts:8-20
    public static func pageMessage(for page: GoatCoreLegacyMemoryPage, searching: Bool) -> String? {
        if searching, let coverage = page.indexCoverage, coverage.status != "available" {
            return "Results are incomplete; memories may still be available"
        }
        if !page.items.isEmpty { return nil }
        if page.nextCursor != nil {
            return "No matching memories on this page. Continue to the next page."
        }
        return searching ? "No memories found" : "No memories yet."
    }

    public struct ItemPresentation: Equatable, Sendable {
        public let label: String
        public let syncLabel: String?
        public let cleanupLabel: String?
        public let detailsAvailable: Bool
        public let canForget: Bool
        public let canEdit: Bool
    }

    /// memoryPresentation.ts:39-71
    public static func presentItem(_ item: GoatCoreLegacyMemoryItem) -> ItemPresentation {
        let availability = item.localAvailability
        let baseLabel: String
        let detailsAvailable: Bool
        let canForget: Bool
        if availability.exposure == "forgotten" {
            baseLabel = "Forgotten memory"
            detailsAvailable = false
            canForget = false
        } else if availability.exposure == "visible" {
            baseLabel = "Available"
            detailsAvailable = true
            canForget = true
        } else {
            let reasons = availability.reasons
            if reasons.contains("secret_detected") { baseLabel = "Held for sensitive content" }
            else if reasons.contains("forget_pending") { baseLabel = "Forgetting memory" }
            else if reasons.contains("scanner_pending") { baseLabel = "Checking content" }
            else if reasons.contains("dependency_invalidated") { baseLabel = "Original content unavailable" }
            else if reasons.contains("missing_parent") { baseLabel = "Waiting for earlier memory" }
            else { baseLabel = "On hold" }
            detailsAvailable = false
            canForget = !reasons.contains("forget_pending")
        }
        return ItemPresentation(
            label: item.status == "quarantined" ? "Conflicting memory on hold" : baseLabel,
            syncLabel: item.pendingSync ? "Waiting to sync" : nil,
            cleanupLabel: availability.cleanupPending ? "Cleaning up remaining content" : nil,
            detailsAvailable: detailsAvailable,
            canForget: canForget,
            canEdit: item.status == "active" && detailsAvailable
        )
    }

    public struct ResolutionPresentation: Equatable, Sendable {
        public let label: String
        public let providerLabel: String
        public let effectiveModel: String
        public let resolvingEnvironmentID: String
        public let appliedAtUtc: String
        public let revertDeadlineUtc: String
    }

    private static let resolverLabels: [String: String] = [
        "codex": "Codex",
        "claudeAgent": "Claude",
        "cursor": "Cursor",
        "grok": "Grok",
        "opencode": "OpenCode",
        "antigravity": "Antigravity",
    ]

    /// memoryPresentation.ts:92-119
    public static func presentResolution(_ entry: GoatCoreLegacyMemoryHistoryResolution) -> ResolutionPresentation {
        let resolution = entry.resolution
        return ResolutionPresentation(
            label: resolution.revertsResolutionId == nil ? "Automatic resolution applied" : "Revert applied",
            providerLabel: resolverLabels[resolution.effectiveProvider] ?? resolution.effectiveProvider,
            effectiveModel: resolution.effectiveModel,
            resolvingEnvironmentID: resolution.resolvingEnvironmentId,
            appliedAtUtc: resolution.appliedAtUtc,
            revertDeadlineUtc: resolution.revertDeadlineUtc
        )
    }

    /// memoryPresentation.ts:73-80
    public static func revertResultLabel(_ result: GoatCoreLegacyMemoryRevertResult) -> String {
        switch result.status {
        case "refused": return "Revert attempt refused"
        case "pending": return "Waiting for revert approval"
        case "accepted": return "Revert approved"
        case "revision_changed": return "Memory changed; cannot revert"
        case "forgotten": return "Forgotten memory cannot be reverted"
        case "revert_expired": return "Revert window expired"
        default: return result.status
        }
    }

    public struct RevertPresentation: Equatable, Sendable {
        public let canRevert: Bool
        public let notice: String?
        public let reason: String?
        public let windowLabel: String
        public let timeNotice: String?
        public let restorableRevisionIDs: [String]
    }

    /// memoryPresentation.ts:129-193
    public static func presentRevert(
        item: GoatCoreLegacyMemoryItem,
        entry: GoatCoreLegacyMemoryHistoryResolution,
        history: GoatCoreLegacyMemoryHistoryPage,
        now: Date = Date(),
        restoredRevisionID: String? = nil
    ) -> RevertPresentation {
        let resolution = entry.resolution
        let result = history.revertResults.first(where: { $0.resolutionId == resolution.resolutionId })
        let restorable: [String]
        if let explicit = history.restorableRevisionIds {
            restorable = explicit.filter { resolution.inputRevisionIds.contains($0) }
        } else {
            restorable = resolution.inputRevisionIds.filter { id in
                history.revisions.contains(where: { $0.revision.revisionId == id && $0.payload != nil })
            }
        }
        let deadline = parseISO8601(resolution.revertDeadlineUtc)
        let confirmationNeeded = deadline.map { !(now < $0) } ?? true // not >=: the iOS 27 runtime lacks Date.>=
        let reason: String?
        if item.memoryId != resolution.memoryId || item.memorySpaceId != resolution.memorySpaceId {
            reason = "Memory does not match"
        } else if item.status == "forgotten" {
            reason = "Forgotten memory cannot be reverted"
        } else if let result, result.status != "refused" {
            reason = revertResultLabel(result)
        } else if resolution.revertsResolutionId != nil {
            reason = "A revert cannot be reverted"
        } else if item.status != "active" || item.revision?.revisionId != resolution.resultRevisionId {
            reason = "Check the current memory before reverting"
        } else if history.nextCursor != nil {
            reason = "Load complete history before reverting"
        } else if let restoredRevisionID {
            reason = restorable.contains(restoredRevisionID) ? nil : "Selected original unavailable"
        } else if restorable.isEmpty {
            reason = "Retained originals unavailable"
        } else {
            reason = nil
        }
        let refusedNotice: String? = if let result, result.status == "refused", let code = result.failureCode {
            "Last revert attempt was refused: \(code.replacingOccurrences(of: "_", with: " "))"
        } else {
            nil
        }
        return RevertPresentation(
            canRevert: reason == nil,
            notice: refusedNotice,
            reason: reason,
            windowLabel: "Revert once within 30 days of resolution",
            timeNotice: (result == nil && confirmationNeeded) ? "The hub needs to confirm the revert window" : nil,
            restorableRevisionIDs: restorable
        )
    }

    /// memoryPresentation.ts:234-273,333-347
    public static func reportLabel(_ report: GoatCoreLegacyMemoryReportDelivery) -> String {
        let exhausted = report.automaticAttempts == maxReportAutoAttempts
        if report.state == "delivered" { return "Report delivered" }
        if report.state == "failed" && exhausted { return "All 10 automatic retries used" }
        if report.state == "failed" { return "Report delivery failed" }
        return "Waiting to deliver report"
    }

    public static func isReportRetryCandidate(_ report: GoatCoreLegacyMemoryReportDelivery, owner: String) -> Bool {
        report.state == "failed"
            && report.automaticAttempts == maxReportAutoAttempts
            && report.resolvingEnvironmentId == owner
    }

    public static func reportResetLabel(_ result: GoatCoreLegacyMemoryReportResetResult) -> String {
        "\(result.resetCount) reports ready to retry; \(result.unchangedCount) unchanged"
    }

    /// SettingsMemoryRouteScreen.tsx:1948-1974 & memoryPresentation.ts:350-493
    public static func statusRows(for status: GoatCoreLegacyMemorySyncStatus) -> [String] {
        let coverageLabel: String = switch status.processing.indexCoverage.status {
        case "unavailable": "Memory search unavailable"
        case "partial": "Some memories are still being indexed"
        case "available": "Memory search ready"
        default: "Memory coverage unknown"
        }
        let storage = status.storage
        let warningRank = ["normal", "warning", "critical", "full"]
        let highestLevel: String
        if storage.measuredAtUtc != nil && storage.warnings.contains("capacity_exceeded") {
            highestLevel = "full"
        } else {
            highestLevel = warningRank.reduce("normal") { current, candidate in
                storage.quotas.contains(where: { $0.warning == candidate }) ? candidate : current
            }
        }
        let storageLabel: String = switch highestLevel {
        case "full": storeFullLabel
        case "critical": "Memory storage nearly full"
        case "warning": "Memory storage getting full"
        default: storage.measuredAtUtc == nil ? "Memory storage usage unknown" : "Memory storage available"
        }
        let searchLabel: String = if storage.ftsAdmission.state == "braked" {
            "Search indexing paused"
        } else if storage.ftsAdmission.measurementStatus == "unavailable" {
            "Search storage usage unknown"
        } else {
            "Search indexing available"
        }
        let reasonMap: [String: String] = [
            "retained_revert_input": "Originals retained for revert",
            "active_lease": "Waiting for active work",
            "pending_work": "Work pending",
            "checkpoint_pinned": "Checkpoint retained",
            "storage_unavailable": "Memory storage unavailable",
            "index_unavailable": "Memory search unavailable",
            "fts_braked": "Search indexing paused",
            "cleanup_failed": "Memory cleanup needs attention",
            "report_backlog": "Reports waiting to be delivered",
            "capacity_exceeded": storeFullLabel,
        ]
        var seenReasons = Set<String>()
        let reasonLabels = (storage.warnings + storage.quotas.flatMap(\.blockedReasons) + storage.compaction.blockedReasons)
            .filter { seenReasons.insert($0).inserted }
            .compactMap { reasonMap[$0] }
        let holdReasons: [String: String] = [
            "schema_rejected": "the model provider rejected GOAT's request format (check for a GOAT update)",
            "auth": "the model provider needs you to sign in again",
            "unavailable": "the memory model isn't available on this computer",
            "rate_limited": "the model provider's usage limit was reached",
        ]
        let pausedLabel: String? = status.generationHold.map { hold in
            let text = holdReasons[hold.reason] ?? hold.reason
            return "Memory paused: \(text). Next try at \(formatTime(hold.nextAttemptAt))"
        }
        let p = status.processing
        let waitingLabel: String? = if p.missingParentItems > 0 {
            "Waiting for earlier memories"
        } else if p.deferred > 0 && (p.scannerPendingItems == 0 || p.unindexedItems > 0 || p.pendingCleanupItems > 0 || p.reportBacklog > 0 || p.reportFailed > 0) {
            "Memory processing pending"
        } else {
            nil
        }
        let receiveLabel: String = if let lag = p.receiveLag {
            lag > 0 ? "Receiving memories" : "Memories received"
        } else {
            "Sync progress unknown"
        }
        let reportLabel: String? = if p.reportFailed > 0 {
            "Some reports could not be delivered"
        } else if p.reportBacklog > 0 {
            "Reports waiting to be delivered"
        } else {
            nil
        }
        return ([
            coverageLabel,
            storageLabel,
            searchLabel,
        ] + reasonLabels + [
            pausedLabel,
            p.scannerPendingItems > 0 ? "Checking content" : nil,
            p.scannerHeldItems > 0 ? "Sensitive content on hold; forgetting is available" : nil,
            waitingLabel,
            p.pendingCleanupItems > 0 ? "Cleaning up remaining content" : nil,
            receiveLabel,
            reportLabel,
            p.hubAdmissionFailures > 0 ? "Some memory changes could not be accepted" : nil,
        ].compactMap { $0 })
    }

    /// SettingsMemoryRouteScreen.tsx:135-146
    public static func formatTime(_ value: String?) -> String {
        guard let value, let date = parseISO8601(value) else { return "Unavailable" }
        let formatter = DateFormatter()
        formatter.dateFormat = "MMM d, h:mm a"
        return formatter.string(from: date)
    }

    private static func parseISO8601(_ value: String) -> Date? {
        let fractional = ISO8601DateFormatter()
        fractional.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
        if let parsed = fractional.date(from: value) { return parsed }
        let plain = ISO8601DateFormatter()
        plain.formatOptions = [.withInternetDateTime]
        return plain.date(from: value)
    }
}
