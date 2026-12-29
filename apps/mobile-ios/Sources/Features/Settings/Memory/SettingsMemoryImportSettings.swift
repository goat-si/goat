import Foundation
import Observation
import SwiftUI

/// Port of apps/mobile/src/features/settings/MemoryImportSettings.tsx:1-563
/// and packages/client-runtime/src/memoryImportWorkflow.ts:160-325.
public enum SettingsMemoryImportHelpers {
    public static let formatLabels: [String: String] = [
        "codex": "Codex",
        "claude": "Claude",
        "omo": "OMO",
        "aside": "Aside",
    ]

    public static func supportedFormats(asideImport: Bool) -> [String] {
        asideImport ? ["codex", "claude", "omo", "aside"] : ["codex", "claude", "omo"]
    }

    public static func issueReason(_ issue: String, context: String, format: String? = nil) -> String {
        switch issue {
        case "unsupported_format": return GoatL10n.sourceText("Unsupported source format")
        case "source_missing":
            if context == "request", let format, let label = formatLabels[format] {
                return GoatL10n.sourceText("No \(label) profile was found on this environment.")
            }
            return GoatL10n.sourceText("Source no longer available")
        case "source_unreadable": return GoatL10n.sourceText("Source could not be read")
        case "invalid_utf8": return GoatL10n.sourceText("Source text encoding is not supported")
        case "path_rejected": return GoatL10n.sourceText("Source location is not allowed")
        case "limit_exceeded": return GoatL10n.sourceText("Import limit reached")
        case "source_changed": return GoatL10n.sourceText("Source changed; preview again")
        case "scope_unmapped": return GoatL10n.sourceText("Choose a destination scope")
        case "mapping_changed": return GoatL10n.sourceText("Destination changed; preview again")
        case "bootstrap_required": return GoatL10n.sourceText("Set up memory before importing")
        case "secret_detected": return GoatL10n.sourceText("Sensitive content blocked")
        case "storage_failed": return GoatL10n.sourceText("Could not save imported memory")
        case "operation_id_reused": return GoatL10n.sourceText("Import request expired; preview again")
        case "capacity_exceeded": return GoatL10n.sourceText("Storage limit reached")
        default: return issue.replacingOccurrences(of: "_", with: " ")
        }
    }

    public static func outcomeLabel(_ outcome: String) -> String {
        switch outcome {
        case "created": return GoatL10n.sourceText("Added")
        case "revised": return GoatL10n.sourceText("Updated")
        case "noop": return GoatL10n.sourceText("Unchanged")
        case "aliased": return GoatL10n.sourceText("Linked to an existing memory")
        case "suppressed": return GoatL10n.sourceText("Previously forgotten; not imported")
        case "rejected": return GoatL10n.sourceText("Could not import")
        case "conflicted": return GoatL10n.sourceText("Conflicting memories on hold")
        default: return outcome
        }
    }

    public static func resultLines(from receipt: GoatCoreLegacyMemoryImportReceipt) -> [String] {
        var outcomeCounts: [String: Int] = [:]
        var issueCounts: [String: Int] = [:]
        for item in receipt.items {
            outcomeCounts[item.outcome, default: 0] += 1
            if let issue = item.issue { issueCounts[issue, default: 0] += 1 }
        }
        let outcomeOrder = ["created", "revised", "noop", "aliased", "suppressed", "rejected", "conflicted"]
        let issueOrder = ["unsupported_format", "source_missing", "source_unreadable", "invalid_utf8", "path_rejected",
                          "limit_exceeded", "source_changed", "scope_unmapped", "mapping_changed", "bootstrap_required",
                          "secret_detected", "storage_failed", "operation_id_reused", "capacity_exceeded"]
        var lines: [String] = []
        for key in outcomeOrder {
            if let count = outcomeCounts[key], count > 0 { lines.append("\(outcomeLabel(key)): \(count)") }
        }
        for key in issueOrder {
            if let count = issueCounts[key], count > 0 { lines.append("\(issueReason(key, context: "item")): \(count)") }
        }
        return lines
    }

    public static func scopeMatches(originalScope: GoatCoreLegacyMemoryScope?, currentScope: GoatCoreLegacyMemoryScope?) -> Bool {
        guard let originalScope else { return true }
        guard let currentScope else { return false }
        if case .thread(let origThread, _) = originalScope, case .thread(let curThread, _) = currentScope {
            return origThread.environmentId == curThread.environmentId && origThread.threadId == curThread.threadId
        }
        return originalScope == currentScope
    }
}

public struct SettingsMemoryImportPreviewEntry: Identifiable, Equatable, Sendable {
    public var id: String { item.sourceItemKey }
    public let item: GoatCoreLegacyMemoryImportPreviewItem
    public let originalScope: GoatCoreLegacyMemoryScope?
    public let change: String?

    public init(item: GoatCoreLegacyMemoryImportPreviewItem, originalScope: GoatCoreLegacyMemoryScope? = nil, change: String? = nil) {
        self.item = item
        self.originalScope = originalScope
        self.change = change
    }
}

public struct SettingsMemoryImportComparison: Equatable, Sendable {
    public let sourceItemKey: String
    public let savedText: String
    public let sourceText: String
}

@Observable @MainActor
public final class SettingsMemoryImportViewModel {
    public enum Phase: Equatable, Sendable {
        case selecting, previewed, completed, partial, saveFailed, recovery
    }

    public let environmentID: String
    public let environmentLabel: String
    public let memorySpaceID: String
    public var scope: GoatCoreLegacyMemoryScope?
    public var projectRef: GoatCoreLegacyMemoryProjectRef?
    public var allowed: Bool
    public var canCompare: Bool
    public var enabled: Bool
    public var supportsAsideImport: Bool

    public private(set) var phase: Phase = .selecting
    public private(set) var selectedFormat: String?
    public private(set) var discoveredSources: [GoatCoreLegacyMemoryImportProfile]?
    public private(set) var previewSourceID: String?
    public private(set) var previewSessionID: String?
    public private(set) var previewItems: [SettingsMemoryImportPreviewEntry]?
    public private(set) var selectedKeys: Set<String> = []
    public var destinationConfirmed: Bool = false
    public private(set) var confirmedSelectors: [GoatCoreLegacyMemoryImportSelector] = []
    public private(set) var comparison: SettingsMemoryImportComparison?
    public private(set) var updateMessage: String?
    public private(set) var latestReceipt: GoatCoreLegacyMemoryImportReceipt?
    public private(set) var settledChunks: Int = 0
    public private(set) var lastOperationID: String?
    public private(set) var busy: Bool = false
    public private(set) var error: String?

    private let client: any GoatCoreClientProtocol

    public init(
        environmentID: String,
        environmentLabel: String? = nil,
        memorySpaceID: String,
        scope: GoatCoreLegacyMemoryScope?,
        projectRef: GoatCoreLegacyMemoryProjectRef? = nil,
        allowed: Bool,
        canCompare: Bool = false,
        enabled: Bool = true,
        supportsAsideImport: Bool = false,
        client: any GoatCoreClientProtocol
    ) {
        self.environmentID = environmentID
        self.environmentLabel = environmentLabel ?? GoatL10n.sourceText("Selected environment")
        self.memorySpaceID = memorySpaceID
        self.scope = scope
        self.projectRef = projectRef
        self.allowed = allowed
        self.canCompare = canCompare
        self.enabled = enabled
        self.supportsAsideImport = supportsAsideImport
        self.client = client
    }

    public var formats: [String] { SettingsMemoryImportHelpers.supportedFormats(asideImport: supportsAsideImport) }

    public var writable: Bool {
        allowed && enabled && !busy && phase != .saveFailed && phase != .recovery
    }

    public var destinationSummary: String {
        let scopeName: String
        switch scope {
        case .user: scopeName = GoatL10n.sourceText("User memories")
        case .project: scopeName = GoatL10n.sourceText("Selected project")
        case .thread: scopeName = GoatL10n.sourceText("Selected thread")
        case nil: scopeName = GoatL10n.sourceText("Choose a scope")
        }
        return GoatL10n.sourceText("Destination: \(environmentLabel) · \(scopeName)")
    }

    public var canConfirmSelection: Bool {
        writable && phase == .selecting && scope != nil && destinationConfirmed && !selectedKeys.isEmpty
    }

    public var canApplySelection: Bool {
        writable && phase == .previewed && !confirmedSelectors.isEmpty
    }

    public func invalidateSelection() {
        discoveredSources = nil
        previewSourceID = nil
        previewSessionID = nil
        previewItems = nil
        selectedKeys = []
        confirmedSelectors = []
        comparison = nil
        updateMessage = nil
        destinationConfirmed = false
        phase = .selecting
        error = nil
    }

    public func discover(format: String) async {
        guard writable else { return }
        invalidateSelection()
        selectedFormat = format
        busy = true
        defer { busy = false }
        do {
            let result = try await client.importLegacyMemory(environmentID: environmentID, input: .discover(memorySpaceId: memorySpaceID, format: format))
            if case .discover(let sources) = result {
                discoveredSources = sources
            }
        } catch let importErr as GoatCoreLegacyMemoryImportError {
            error = SettingsMemoryImportHelpers.issueReason(importErr.issue.rawValue, context: "request", format: format)
        } catch {
            self.error = SettingsMemoryScreenParts.failureMessage(error)
        }
    }

    public func preview(sourceID: String) async {
        guard writable else { return }
        selectedKeys = []
        confirmedSelectors = []
        comparison = nil
        updateMessage = nil
        destinationConfirmed = false
        phase = .selecting
        busy = true
        error = nil
        defer { busy = false }
        do {
            let result = try await client.importLegacyMemory(
                environmentID: environmentID,
                input: .preview(memorySpaceId: memorySpaceID, sourceId: sourceID, includeTurnStartFit: true)
            )
            if case .preview(let src, let session, let items) = result {
                previewSourceID = src
                previewSessionID = session
                previewItems = items.map { SettingsMemoryImportPreviewEntry(item: $0) }
            }
        } catch let importErr as GoatCoreLegacyMemoryImportError {
            error = SettingsMemoryImportHelpers.issueReason(importErr.issue.rawValue, context: "request", format: selectedFormat)
        } catch {
            self.error = SettingsMemoryScreenParts.failureMessage(error)
        }
    }

    public func checkCodexUpdates() async {
        guard canCompare, writable, scope != nil else { return }
        previewItems = nil
        selectedKeys = []
        confirmedSelectors = []
        comparison = nil
        updateMessage = nil
        destinationConfirmed = false
        phase = .selecting
        busy = true
        error = nil
        defer { busy = false }
        do {
            var baselineItems: [GoatCoreLegacyMemoryImportBaseline] = []
            var cursor: String? = nil
            var baselineSourceID: String? = nil
            for _ in 0..<64 {
                let res = try await client.importLegacyMemory(
                    environmentID: environmentID,
                    input: .baseline(memorySpaceId: memorySpaceID, after: cursor)
                )
                guard case .baseline(let src, let items, let next) = res else { break }
                if baselineSourceID == nil { baselineSourceID = src }
                baselineItems.append(contentsOf: items)
                guard let next else { break }
                cursor = next
            }
            guard let sourceID = baselineSourceID ?? discoveredSources?.first?.sourceId else {
                updateMessage = GoatL10n.sourceText("No previously imported Codex profile to compare.")
                return
            }
            let previewRes = try await client.importLegacyMemory(
                environmentID: environmentID,
                input: .preview(memorySpaceId: memorySpaceID, sourceId: sourceID, includeTurnStartFit: true)
            )
            if case .preview(let src, let session, let items) = previewRes {
                previewSourceID = src
                previewSessionID = session
                let byKey = Dictionary(baselineItems.map { ($0.sourceItemKey, $0) }, uniquingKeysWith: { _, latest in latest })
                var entries: [SettingsMemoryImportPreviewEntry] = []
                for item in items {
                    if item.priorOutcome == "suppressed" { continue }
                    if let before = byKey[item.sourceItemKey] {
                        if before.sourceFingerprint != item.sourceFingerprint {
                            entries.append(.init(item: item, originalScope: before.scope, change: before.locallyEdited ? "Changed in both" : "Changed in Codex"))
                        }
                    } else if item.issue != nil || item.sourceFingerprint == nil {
                        entries.append(.init(item: item))
                    } else if item.memoryId == nil || item.priorOutcome == "rejected" {
                        entries.append(.init(item: item, change: "New"))
                    }
                }
                previewItems = entries
                updateMessage = entries.isEmpty ? GoatL10n.sourceText("Codex memories are up to date.") : nil
            }
        } catch let importErr as GoatCoreLegacyMemoryImportError {
            error = SettingsMemoryImportHelpers.issueReason(importErr.issue.rawValue, context: "request", format: "codex")
        } catch {
            self.error = SettingsMemoryScreenParts.failureMessage(error)
        }
    }

    public func toggleItem(sourceItemKey: String) {
        guard writable, phase == .selecting else { return }
        if selectedKeys.contains(sourceItemKey) { selectedKeys.remove(sourceItemKey) }
        else { selectedKeys.insert(sourceItemKey) }
    }

    public func compareCodexItem(_ entry: SettingsMemoryImportPreviewEntry) async {
        guard canCompare, let sourceID = previewSourceID, let sessionID = previewSessionID,
              let fingerprint = entry.item.sourceFingerprint else { return }
        busy = true
        error = nil
        defer { busy = false }
        do {
            let result = try await client.importLegacyMemory(
                environmentID: environmentID,
                input: .compare(
                    memorySpaceId: memorySpaceID,
                    sourceId: sourceID,
                    sessionId: sessionID,
                    sourceItemKey: entry.item.sourceItemKey,
                    sourceFingerprint: fingerprint
                )
            )
            if case .compare(let sourceText, let savedText) = result {
                comparison = SettingsMemoryImportComparison(
                    sourceItemKey: entry.item.sourceItemKey,
                    savedText: savedText,
                    sourceText: sourceText
                )
            }
        } catch {
            self.error = SettingsMemoryScreenParts.failureMessage(error)
        }
    }

    /// Deliberate action 1: freeze selected items and destination before applying.
    public func confirmSelection() {
        guard canConfirmSelection, let scope, let previewItems else { return }
        let selectors = previewItems.compactMap { entry -> GoatCoreLegacyMemoryImportSelector? in
            guard selectedKeys.contains(entry.item.sourceItemKey),
                  let fingerprint = entry.item.sourceFingerprint,
                  entry.item.issue == nil,
                  SettingsMemoryImportHelpers.scopeMatches(originalScope: entry.originalScope, currentScope: scope) else {
                return nil
            }
            let targetScope = entry.originalScope ?? scope
            let project: GoatCoreLegacyMemoryProjectRef? = {
                if case .project = targetScope { return projectRef }
                return nil
            }()
            return GoatCoreLegacyMemoryImportSelector(
                sourceItemKey: entry.item.sourceItemKey,
                sourceFingerprint: fingerprint,
                scope: targetScope,
                project: project
            )
        }
        guard !selectors.isEmpty else { return }
        confirmedSelectors = selectors
        phase = .previewed
    }

    /// Deliberate action 2: apply the confirmed selection in chunks (<= 32 items).
    public func applySelection() async {
        guard canApplySelection, let sourceID = previewSourceID, let sessionID = previewSessionID else { return }
        let opID = lastOperationID ?? SettingsMemoryScreenParts.operationID()
        lastOperationID = opID
        busy = true
        error = nil
        defer { busy = false }
        let batch = Array(confirmedSelectors.prefix(32))
        do {
            let result = try await client.importLegacyMemory(
                environmentID: environmentID,
                input: .apply(memorySpaceId: memorySpaceID, sourceId: sourceID, sessionId: sessionID, operationId: opID, items: batch)
            )
            if case .apply(let receipt, _) = result {
                latestReceipt = receipt
                settledChunks += 1
                phase = receipt.state == "completed" ? .completed : .partial
            }
        } catch let importErr as GoatCoreLegacyMemoryImportError {
            phase = .saveFailed
            error = SettingsMemoryImportHelpers.issueReason(importErr.issue.rawValue, context: "request", format: selectedFormat)
        } catch {
            phase = .saveFailed
            self.error = SettingsMemoryScreenParts.failureMessage(error)
        }
    }

    public func checkSavedResult() async {
        guard allowed, enabled, !busy, let opID = lastOperationID else { return }
        busy = true
        error = nil
        defer { busy = false }
        do {
            let result = try await client.importLegacyMemory(
                environmentID: environmentID,
                input: .status(memorySpaceId: memorySpaceID, operationId: opID)
            )
            if case .status(let receipt, _) = result {
                latestReceipt = receipt
                phase = receipt.state == "completed" ? .completed : .partial
            }
        } catch {
            self.error = SettingsMemoryScreenParts.failureMessage(error)
        }
    }
}

public struct SettingsMemoryImportSectionView: View {
    @Bindable var model: SettingsMemoryImportViewModel

    public init(model: SettingsMemoryImportViewModel) { self.model = model }

    public var body: some View {
        Section(GoatL10n.sourceText("Import memories")) {
            SettingsMemoryInlineCopy(
                model.supportsAsideImport
                    ? GoatL10n.sourceText("Import from Codex, Claude, OMO or Aside. Other provider profiles are not supported. Choose a profile, preview its memories and confirm a destination before applying. Aside imports only the Current section of each page; project pages need a project scope.")
                    : GoatL10n.sourceText("Import from Codex, Claude or OMO. Other provider profiles are not supported. Choose a profile, preview its memories and confirm a destination before applying.")
            )
            SettingsMemoryInlineCopy(model.destinationSummary)
            if !model.allowed {
                SettingsMemoryInlineCopy(GoatL10n.sourceText("Memory write and file read permissions are required."))
            }
            ForEach(model.formats, id: \.self) { format in
                let label = SettingsMemoryImportHelpers.formatLabels[format] ?? format
                SettingsMemoryActionRow(label: GoatL10n.sourceText("Discover \(label) profiles"), disabled: !model.writable) {
                    Task { await model.discover(format: format) }
                }
            }
            if model.canCompare && model.selectedFormat == "codex" {
                SettingsMemoryActionRow(label: GoatL10n.sourceText("Check for updates"), disabled: !model.writable || model.scope == nil) {
                    Task { await model.checkCodexUpdates() }
                }
            }
            if let updateMessage = model.updateMessage {
                SettingsMemoryInlineCopy(updateMessage)
            } else if let sources = model.discoveredSources, sources.isEmpty, let format = model.selectedFormat {
                SettingsMemoryInlineCopy(SettingsMemoryImportHelpers.issueReason("source_missing", context: "request", format: format))
            }
            ForEach(Array((model.discoveredSources ?? []).enumerated()), id: \.offset) { index, source in
                let label = source.format == "aside"
                    ? GoatL10n.sourceText("Preview Aside \(source.label)")
                    : GoatL10n.sourceText("Preview \(SettingsMemoryImportHelpers.formatLabels[source.format] ?? source.format) profile \(index + 1)")
                SettingsMemoryActionRow(label: label, disabled: !model.writable) {
                    Task { await model.preview(sourceID: source.sourceId) }
                }
            }
            if let previewItems = model.previewItems {
                SettingsMemoryInlineCopy(GoatL10n.sourceText("\(previewItems.count) memories in this preview. Select the memories to import."))
                ForEach(Array(previewItems.enumerated()), id: \.offset) { index, entry in
                    let isSelectable = entry.item.issue == nil && entry.item.sourceFingerprint != nil &&
                        SettingsMemoryImportHelpers.scopeMatches(originalScope: entry.originalScope, currentScope: model.scope)
                    let title = entry.item.title ?? (model.selectedFormat == "aside" ? entry.item.sourceItemKey : GoatL10n.sourceText("Memory \(index + 1)"))
                    SettingsSymbolToggle(
                        symbol: "doc.text",
                        label: entry.item.issue.map { "\(title): \(SettingsMemoryImportHelpers.issueReason($0, context: "item"))" } ?? title,
                        isOn: Binding(
                            get: { model.selectedKeys.contains(entry.item.sourceItemKey) },
                            set: { _ in model.toggleItem(sourceItemKey: entry.item.sourceItemKey) }
                        )
                    )
                    .disabled(!model.writable || model.phase != .selecting || !isSelectable)
                    if model.canCompare && model.selectedFormat == "codex",
                       entry.item.memoryId != nil, entry.item.sourceFingerprint != nil {
                        SettingsMemoryActionRow(label: GoatL10n.sourceText("Compare saved and Codex memory"), disabled: model.busy) {
                            Task { await model.compareCodexItem(entry) }
                        }
                        if let cmp = model.comparison, cmp.sourceItemKey == entry.item.sourceItemKey {
                            SettingsMemoryInlineCopy(GoatL10n.sourceText("Saved memory"))
                            SettingsMemoryInlineCopy(cmp.savedText)
                            SettingsMemoryInlineCopy(GoatL10n.sourceText("Codex source"))
                            SettingsMemoryInlineCopy(cmp.sourceText)
                        }
                    }
                }
                SettingsSymbolToggle(
                    symbol: "checkmark.shield",
                    label: GoatL10n.sourceText("Use selected scope and this environment as the import destination"),
                    isOn: $model.destinationConfirmed
                )
                .disabled(!model.writable || model.phase != .selecting || model.scope == nil)

                SettingsMemoryActionRow(label: GoatL10n.sourceText("Confirm import selection"), disabled: !model.canConfirmSelection) {
                    model.confirmSelection()
                }
                SettingsMemoryActionRow(label: GoatL10n.sourceText("Apply selected memories"), disabled: !model.canApplySelection) {
                    Task { await model.applySelection() }
                }
                SettingsMemoryActionRow(label: GoatL10n.sourceText("Change import selection"), disabled: !model.writable || model.phase == .selecting) {
                    model.invalidateSelection()
                }
            }
            SettingsMemoryActionRow(label: GoatL10n.sourceText("Check saved import result"), disabled: !model.allowed || !model.enabled || model.busy) {
                Task { await model.checkSavedResult() }
            }
            if model.phase == .saveFailed {
                SettingsMemoryActionRow(label: GoatL10n.sourceText("Retry saving import"), disabled: !model.allowed || !model.enabled || model.busy) {
                    Task { await model.applySelection() }
                }
            }
            if model.phase == .completed {
                SettingsMemoryInlineCopy(GoatL10n.sourceText("Import completed. Accepted memories may still be processing or waiting to sync."))
            } else if model.phase == .partial {
                SettingsMemoryInlineCopy(GoatL10n.sourceText("Import stopped with partial progress. Preview again before importing more."))
            }
            if let receipt = model.latestReceipt {
                SettingsMemoryInlineCopy(GoatL10n.sourceText("\(receipt.items.count) results in the latest batch; \(receipt.remaining) remaining. Completed batches: \(model.settledChunks). Accepted items may still be processing."))
                SettingsMemoryInlineCopy(GoatL10n.sourceText("Totals across all import batches"))
                ForEach(SettingsMemoryImportHelpers.resultLines(from: receipt), id: \.self) { line in
                    SettingsMemoryInlineCopy(line)
                }
            }
            if let error = model.error {
                SettingsMemoryInlineCopy(error)
            }
        }
    }
}
