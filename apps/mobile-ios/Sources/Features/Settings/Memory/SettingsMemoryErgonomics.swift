import Foundation
import Observation
import SwiftUI

/// Port of apps/mobile/src/features/settings/MemoryErgonomics.tsx:1-338.

public struct SettingsMemoryBatchForgetResult: Identifiable, Equatable, Sendable {
    public enum Status: String, Equatable, Sendable {
        case forgotten = "Forgotten"
        case pendingSync = "Pending sync"
        case failed = "Failed"

        var label: String {
            switch self {
            case .forgotten: GoatL10n.sourceText("Forgotten")
            case .pendingSync: GoatL10n.sourceText("Pending sync")
            case .failed: GoatL10n.sourceText("Failed")
            }
        }
    }

    public var id: String { request.memoryId }
    public let request: GoatCoreLegacyMemoryForgetInput
    public let status: Status
    public let reason: String?

    public init(request: GoatCoreLegacyMemoryForgetInput, status: Status, reason: String? = nil) {
        self.request = request
        self.status = status
        self.reason = reason
    }
}

public enum SettingsMemoryErgonomicsHelpers {
    public static func hiddenSelectionLabel(memoryID: String) -> String {
        // packages/goat2-client/src/shared/memoryBrowsing.ts:32-34
        GoatL10n.sourceText("Memory \(memoryID.suffix(8)) · Text hidden")
    }

    public static func selectionPreview(for item: GoatCoreLegacyMemoryItem?) -> String? {
        guard let item, item.status == "active", item.localAvailability.exposure == "visible",
              let text = item.payload?.text else { return nil }
        return String(text.prefix(120))
    }

    public static func forgetRequest(for item: GoatCoreLegacyMemoryItem, operationID: String) -> GoatCoreLegacyMemoryForgetInput? {
        guard item.status != "forgotten", !item.localAvailability.reasons.contains("forget_pending") else { return nil }
        let expectedHeads: [String]
        if item.status == "active", let rev = item.revision?.revisionId {
            expectedHeads = [rev]
        } else if item.status == "quarantined", let heads = item.conflict?.heads {
            expectedHeads = heads.sorted()
        } else {
            expectedHeads = []
        }
        return GoatCoreLegacyMemoryForgetInput(
            memorySpaceId: item.memorySpaceId,
            operationId: operationID,
            memoryId: item.memoryId,
            expectedHeads: expectedHeads
        )
    }
}

@Observable @MainActor
public final class SettingsMemoryBatchViewModel {
    public static let selectionLimit = 40

    public struct SelectionEntry: Equatable, Sendable {
        public let forget: GoatCoreLegacyMemoryForgetInput
        public let move: SettingsMemoryMoveCandidate?
    }

    public let environmentID: String
    public let memorySpaceID: String
    public var allowed: Bool
    public private(set) var filterKey: String = ""
    public private(set) var selecting: Bool = false
    public private(set) var selected: [String: SelectionEntry] = [:]
    public var showingConfirmation: Bool = false
    public private(set) var busy: Bool = false
    public private(set) var results: [SettingsMemoryBatchForgetResult] = []
    private let client: any GoatCoreClientProtocol
    private let refresh: () -> Void

    public init(
        environmentID: String,
        memorySpaceID: String,
        allowed: Bool,
        client: any GoatCoreClientProtocol,
        refresh: @escaping () -> Void
    ) {
        self.environmentID = environmentID
        self.memorySpaceID = memorySpaceID
        self.allowed = allowed
        self.client = client
        self.refresh = refresh
    }

    public var selectedCount: Int { selected.count }

    public var moveCandidates: [SettingsMemoryMoveCandidate] {
        selected.values.compactMap(\.move)
    }

    public func isSelected(_ memoryID: String) -> Bool { selected[memoryID] != nil }

    public func reset() {
        selecting = false
        selected = [:]
        showingConfirmation = false
        busy = false
        results = []
    }

    /// MemoryErgonomics.tsx:123-128: clears batch selection, confirmation, and results when browse inputs or permissions change.
    public func syncFilterKey(_ nextKey: String) {
        guard filterKey != nextKey else { return }
        filterKey = nextKey
        reset()
    }

    public func toggleSelecting() {
        guard allowed, !busy else { return }
        if selecting { reset() } else { selecting = true }
    }

    public func toggleSelection(memoryID: String, item: GoatCoreLegacyMemoryItem?) {
        guard allowed, !busy else { return }
        if selected.removeValue(forKey: memoryID) != nil { return }
        guard let item, selected.count < Self.selectionLimit else { return }
        guard let request = SettingsMemoryErgonomicsHelpers.forgetRequest(for: item, operationID: SettingsMemoryScreenParts.operationID()) else {
            return
        }
        selected[memoryID] = SelectionEntry(forget: request, move: SettingsMemoryMoveCandidate.from(item: item))
    }

    public func requestConfirmation() {
        guard allowed, !selected.isEmpty, !busy else { return }
        showingConfirmation = true
    }

    public func cancelConfirmation() { showingConfirmation = false }

    /// Takes the memories the alert counted: the alert clears `showingConfirmation` before its button's task runs.
    public func confirmForget(_ entries: [SelectionEntry]) async {
        guard allowed, !entries.isEmpty, !busy else { return }
        let startKey = filterKey
        showingConfirmation = false
        busy = true
        var nextResults: [SettingsMemoryBatchForgetResult] = []
        for entry in entries {
            do {
                let receipt = try await client.forgetLegacyMemory(environmentID: environmentID, input: entry.forget)
                if receipt.outcome != "rejected" {
                    nextResults.append(.init(request: entry.forget, status: receipt.pendingSync ? .pendingSync : .forgotten))
                } else {
                    let reason = receipt.failureCode.map(SettingsMemoryScreenParts.codeLabel) ?? GoatL10n.sourceText("Request could not be confirmed")
                    nextResults.append(.init(request: entry.forget, status: .failed, reason: reason))
                }
            } catch let legacy as GoatCoreLegacyMemoryError {
                nextResults.append(.init(request: entry.forget, status: .failed, reason: SettingsMemoryScreenParts.codeLabel(legacy.code.rawValue)))
            } catch {
                nextResults.append(.init(request: entry.forget, status: .failed, reason: GoatL10n.sourceText("Request could not be confirmed")))
            }
        }
        guard filterKey == startKey else { return }
        busy = false
        results = nextResults
        let failedIDs = Set(nextResults.filter { $0.status == .failed }.map(\.request.memoryId))
        selected = selected.filter { failedIDs.contains($0.key) }
        refresh()
    }
}

@Observable @MainActor
public final class SettingsMemorySuggestionsViewModel {
    public let environmentID: String
    public let memorySpaceID: String
    public var canAccept: Bool
    public var canDismiss: Bool
    public private(set) var suggestions: [GoatCoreLegacyMemorySuggestion] = []
    public private(set) var loaded: Bool = false
    public private(set) var loadFailed: Bool = false
    public private(set) var busySuggestionID: String?
    public private(set) var notice: String?
    private let client: any GoatCoreClientProtocol
    private let onSaved: () -> Void

    public init(
        environmentID: String,
        memorySpaceID: String,
        canAccept: Bool,
        canDismiss: Bool,
        client: any GoatCoreClientProtocol,
        onSaved: @escaping () -> Void
    ) {
        self.environmentID = environmentID
        self.memorySpaceID = memorySpaceID
        self.canAccept = canAccept
        self.canDismiss = canDismiss
        self.client = client
        self.onSaved = onSaved
    }

    public func load() async {
        do {
            suggestions = try await client.listLegacyMemorySuggestions(environmentID: environmentID, memorySpaceID: memorySpaceID)
            loaded = true
            loadFailed = false
        } catch {
            loadFailed = true
        }
    }

    public func accept(suggestionID: String) async {
        guard busySuggestionID == nil, canAccept else { return }
        busySuggestionID = suggestionID
        notice = nil
        defer { busySuggestionID = nil }
        do {
            let result = try await client.acceptLegacyMemorySuggestion(environmentID: environmentID, memorySpaceID: memorySpaceID, suggestionID: suggestionID)
            if result.status == .refused, let reason = result.reason {
                notice = SettingsMemoryScreenParts.codeLabel(reason.rawValue)
            } else {
                if result.status == .accepted { notice = GoatL10n.sourceText("Memory saved") }
                onSaved()
            }
        } catch {
            notice = GoatL10n.sourceText("Could not accept this suggestion.")
        }
        await load()
    }

    public func dismiss(suggestionID: String) async {
        guard busySuggestionID == nil, canDismiss else { return }
        busySuggestionID = suggestionID
        notice = nil
        defer { busySuggestionID = nil }
        do {
            try await client.dismissLegacyMemorySuggestion(environmentID: environmentID, memorySpaceID: memorySpaceID, suggestionID: suggestionID)
        } catch {
            notice = GoatL10n.sourceText("Could not dismiss this suggestion.")
        }
        await load()
    }
}

public struct SettingsMemoryOriginPickerView: View {
    @Environment(\.goatPalette) private var palette
    let environmentID: String
    let conversations: [SettingsMemoryMoveThreadOption]
    let origin: GoatCoreLegacyMemoryThreadRef?
    let fromLink: GoatCoreLegacyMemoryThreadRef?
    let onChange: (GoatCoreLegacyMemoryThreadRef?) -> Void

    public init(
        environmentID: String,
        conversations: [SettingsMemoryMoveThreadOption],
        origin: GoatCoreLegacyMemoryThreadRef?,
        fromLink: GoatCoreLegacyMemoryThreadRef?,
        onChange: @escaping (GoatCoreLegacyMemoryThreadRef?) -> Void
    ) {
        self.environmentID = environmentID
        self.conversations = conversations.filter { $0.environmentID == environmentID }
        self.origin = origin
        self.fromLink = fromLink
        self.onChange = onChange
    }

    private struct OriginOption: Identifiable {
        let id: String
        let title: String
    }

    private var items: [OriginOption] {
        let linked = fromLink != nil && !conversations.contains(where: { $0.id == fromLink?.threadId })
        var list: [OriginOption] = [.init(id: "all", title: GoatL10n.sourceText("Any conversation"))]
        if linked, let fromLink { list.append(.init(id: fromLink.threadId, title: GoatL10n.sourceText("This conversation"))) }
        list += conversations.map { .init(id: $0.id, title: $0.id == fromLink?.threadId ? GoatL10n.sourceText("This conversation") : $0.title) }
        return list
    }

    private var selectedTitle: String {
        items.first(where: { $0.id == origin?.threadId })?.title ?? GoatL10n.sourceText("Any conversation")
    }

    public var body: some View {
        Menu {
            ForEach(items) { item in
                Button(item.title) {
                    if let thread = conversations.first(where: { $0.id == item.id }) {
                        onChange(.init(environmentId: environmentID, threadId: thread.id))
                    } else if let fromLink, fromLink.threadId == item.id {
                        onChange(fromLink)
                    } else {
                        onChange(nil)
                    }
                }
            }
        } label: {
            Text(GoatL10n.sourceText("Saved from conversation · \(selectedTitle)"))
                .font(.subheadline)
                .foregroundStyle(palette.foregroundMuted.color)
                .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
        }
        .accessibilityLabel(GoatL10n.sourceText("Saved from conversation · \(selectedTitle)"))
        .listRowBackground(palette.groupedCard.color)
    }
}

public struct SettingsMemorySuggestionsView: View {
    @Bindable var model: SettingsMemorySuggestionsViewModel

    public init(model: SettingsMemorySuggestionsViewModel) { self.model = model }

    public var body: some View {
        Section(GoatL10n.sourceText("Suggestions")) {
            if let notice = model.notice { SettingsMemoryInlineCopy(notice) }
            if model.loadFailed { SettingsMemoryInlineCopy(GoatL10n.sourceText("Could not load suggestions")) }
            if model.suggestions.isEmpty {
                if model.loaded { SettingsMemoryInlineCopy(GoatL10n.sourceText("No pending suggestions")) }
                SettingsMemoryActionRow(label: GoatL10n.sourceText("Show suggestions")) { Task { await model.load() } }
            } else {
                ForEach(model.suggestions, id: \.suggestionId) { suggestion in
                    SettingsMemoryInlineCopy(suggestion.text)
                    SettingsMemoryInlineCopy(
                        suggestion.state == .accepting
                            ? GoatL10n.sourceText("Waiting for the memory hub")
                            : SettingsMemoryScreenParts.codeLabel(suggestion.reason.rawValue)
                    )
                    SettingsMemoryActionRow(
                        label: GoatL10n.sourceText("Accept"),
                        disabled: !model.canAccept || model.busySuggestionID != nil || suggestion.state == .accepting
                    ) {
                        Task { await model.accept(suggestionID: suggestion.suggestionId) }
                    }
                    SettingsMemoryActionRow(
                        label: GoatL10n.sourceTextInContext("suggestion", "Dismiss"),
                        disabled: !model.canDismiss || model.busySuggestionID != nil || suggestion.state == .accepting
                    ) {
                        Task { await model.dismiss(suggestionID: suggestion.suggestionId) }
                    }
                }
            }
        }
    }
}

/// Port of MemoryProvenanceBadge (MemoryErgonomics.tsx:331-338).
public struct SettingsMemoryProvenanceBadge: View {
    @Environment(\.goatPalette) private var palette
    let item: GoatCoreLegacyMemoryItem

    public init(item: GoatCoreLegacyMemoryItem) { self.item = item }

    public static func label(for item: GoatCoreLegacyMemoryItem) -> String? {
        item.marks?.provenance == "unverified" ? GoatL10n.sourceText("Provenance unverified") : nil
    }

    public var body: some View {
        if let text = Self.label(for: item) {
            Text(text)
                .font(.caption)
                .foregroundStyle(palette.foregroundMuted.color)
                .padding(.horizontal, 8)
                .padding(.vertical, 4)
                .overlay(RoundedRectangle(cornerRadius: 6).stroke(palette.border.color, lineWidth: 1))
        }
    }
}

/// Port of useMobileMemoryBatch selection row and controls (MemoryErgonomics.tsx:171-251).
public struct SettingsMemoryBatchSelectionRow: View {
    @Bindable var batch: SettingsMemoryBatchViewModel
    let memoryID: String
    let item: GoatCoreLegacyMemoryItem?

    public init(batch: SettingsMemoryBatchViewModel, memoryID: String, item: GoatCoreLegacyMemoryItem?) {
        self.batch = batch
        self.memoryID = memoryID
        self.item = item
    }

    public var body: some View {
        let checked = batch.isSelected(memoryID)
        let hidden = SettingsMemoryErgonomicsHelpers.hiddenSelectionLabel(memoryID: memoryID)
        if !checked,
           item == nil || item?.status == "forgotten" || item?.localAvailability.reasons.contains("forget_pending") == true {
            SettingsMemoryInlineCopy(hidden)
        } else {
            let preview = SettingsMemoryErgonomicsHelpers.selectionPreview(for: item)
            SettingsSymbolToggle(
                symbol: "checkmark.circle",
                label: preview == nil ? hidden : GoatL10n.sourceText("Select memory \(memoryID.suffix(8))"),
                subtitle: preview,
                isOn: Binding(
                    get: { checked },
                    set: { _ in batch.toggleSelection(memoryID: memoryID, item: item) }
                )
            )
            .disabled(batch.busy)
        }
    }
}

public struct SettingsMemoryBatchControlsView: View {
    @Bindable var batch: SettingsMemoryBatchViewModel
    let moveModel: SettingsMemoryMoveViewModel?

    public init(batch: SettingsMemoryBatchViewModel, moveModel: SettingsMemoryMoveViewModel? = nil) {
        self.batch = batch
        self.moveModel = moveModel
    }

    public var body: some View {
        if batch.allowed {
            Group {
                SettingsMemoryActionRow(label: batch.selecting ? GoatL10n.sourceText("Done selecting") : GoatL10n.sourceText("Select memories"), disabled: batch.busy) {
                    batch.toggleSelecting()
                }
                if batch.selecting, let moveModel {
                    SettingsMemoryMoveControlView(model: moveModel)
                }
                if batch.selecting {
                    SettingsMemoryActionRow(
                        label: GoatL10n.sourceTextInContext("count", "Forget \(batch.selectedCount)"),
                        disabled: batch.selectedCount == 0 || batch.busy,
                        destructive: true
                    ) {
                        batch.requestConfirmation()
                    }
                }
                if !batch.results.isEmpty {
                    Section(GoatL10n.sourceText("Forget results")) {
                        ForEach(batch.results) { result in
                            let suffix = result.reason.map { " · \($0)" } ?? ""
                            SettingsMemoryInlineCopy(GoatL10n.sourceText("Memory \(result.request.memoryId.suffix(8))") + " · \(result.status.label)\(suffix)")
                        }
                    }
                }
            }
            .modifier(SettingsMemoryConfirmationModifier(
                title: GoatL10n.sourceText("Forget \(batch.selectedCount) memories?"),
                message: GoatL10n.sourceText("Forgotten memories will also be removed from other devices when they sync."),
                confirmLabel: GoatL10n.sourceText("Confirm forget"),
                isPresented: $batch.showingConfirmation,
                onConfirm: {
                    let entries = Array(batch.selected.values)
                    Task { await batch.confirmForget(entries) }
                }
            ))
        }
    }
}
