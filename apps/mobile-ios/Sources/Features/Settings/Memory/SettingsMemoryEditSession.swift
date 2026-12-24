import Foundation
import Observation
import SwiftUI

/// Exposure tracking for one-minute body expiry and change invalidation
/// (packages/client-runtime/src/state/memory.ts:89-171, useMemoryEditSession.ts:42-184).
public struct SettingsMemoryExposure: Equatable, Sendable {
    public enum Signal: Equatable, Sendable {
        case reset
        case changed(memoryID: String)
        case forget(memoryID: String)
    }

    public let ready: Bool
    public let epoch: UUID
    public let versions: [String: UUID]
    public let forgotten: Set<String>
    public let forgetGeneration: UUID

    public static func empty() -> Self {
        Self(ready: false, epoch: UUID(), versions: [:], forgotten: [], forgetGeneration: UUID())
    }

    public func applying(_ signal: Signal) -> Self {
        switch signal {
        case .reset:
            return Self(ready: true, epoch: UUID(), versions: [:], forgotten: forgotten, forgetGeneration: forgetGeneration)
        case .changed(let memoryID):
            var next = versions
            next[memoryID] = UUID()
            return Self(ready: ready, epoch: epoch, versions: next, forgotten: forgotten, forgetGeneration: forgetGeneration)
        case .forget(let memoryID):
            var next = versions
            next[memoryID] = UUID()
            var nextForgotten = forgotten
            nextForgotten.insert(memoryID)
            return Self(ready: ready, epoch: epoch, versions: next, forgotten: nextForgotten, forgetGeneration: UUID())
        }
    }

    public static func bodyGap(seen: Self, now: Self, memoryID: String) -> SettingsMemoryBodyGap {
        guard seen.ready, now.ready, seen.epoch == now.epoch else { return .unavailable }
        if now.forgotten.contains(memoryID) || seen.forgetGeneration != now.forgetGeneration {
            return .forgotten
        }
        if seen.versions[memoryID] != now.versions[memoryID] { return .changed }
        return .unchanged
    }
}

public enum SettingsMemoryBodyGap: Equatable, Sendable {
    case unchanged, changed, forgotten, unavailable
}

public enum SettingsMemoryOwnRequest: Equatable, Sendable {
    case save, pending
}

public struct SettingsMemoryBodyGapNotice: Equatable, Sendable {
    public let line: String?
    public let showAgain: Bool

    /// useMemoryEditSession.ts:165-184
    public static func resolve(gap: SettingsMemoryBodyGap?, ownRequest: SettingsMemoryOwnRequest?) -> Self {
        if ownRequest == .save { return Self(line: nil, showAgain: false) }
        if ownRequest == .pending || gap == .changed { return Self(line: nil, showAgain: true) }
        if gap == .unchanged { return Self(line: GoatL10n.sourceText("Memory text hidden after a minute."), showAgain: true) }
        if gap == .unavailable {
            return Self(line: GoatL10n.sourceText("Memory details are unavailable right now. Visible details have been cleared."), showAgain: false)
        }
        return Self(line: GoatL10n.sourceText("This memory is unavailable. Visible details have been cleared."), showAgain: false)
    }
}

/// packages/client-runtime/src/state/memory.ts:49-87
public enum SettingsMemorySaveStatus: Equatable, Sendable {
    case accepted, pending, stale, conflicted, deleted, refused, uncertain

    public var needsReview: Bool {
        self == .stale || self == .conflicted || self == .deleted
    }

    public var message: String? {
        switch self {
        case .accepted: return nil
        case .pending: return GoatL10n.sourceText("Save submitted for sync.")
        case .stale: return GoatL10n.sourceText("This memory changed before your save.")
        case .conflicted: return GoatL10n.sourceText("The save conflicted with another revision.")
        case .deleted: return GoatL10n.sourceText("This memory was deleted before the save applied.")
        case .refused: return GoatL10n.sourceText("Memory update failed. The request was refused.")
        case .uncertain: return GoatL10n.sourceText("The save could not be confirmed. Retry uses the same request.")
        }
    }

    public static func from(receipt: GoatCoreLegacyMemoryMutationReceipt) -> Self {
        switch receipt.outcome {
        case "rejected": return receipt.failureCode == "revision_changed" ? .stale : .refused
        case "conflicted": return .conflicted
        case "deleted": return .deleted
        case "accepted", "noop": return receipt.pendingSync ? .pending : .accepted
        default: return .uncertain
        }
    }

    public static func from(error: any Error) -> Self {
        if let legacy = error as? GoatCoreLegacyMemoryError {
            if legacy.code == .revisionChanged { return .stale }
            if legacy.code != .unavailable && legacy.code != .hubUnavailable { return .refused }
        }
        return .uncertain
    }
}

public struct SettingsMemoryEditStart: Equatable, Sendable {
    public let memoryID: String
    public let revisionID: String
    public let scope: GoatCoreLegacyMemoryScope
    public let assertionKind: String
    public let evidence: [GoatCoreLegacyMemoryEvidence]
    public let derivedFromMemoryRevisions: [String]

    public init(
        memoryID: String, revisionID: String, scope: GoatCoreLegacyMemoryScope,
        assertionKind: String, evidence: [GoatCoreLegacyMemoryEvidence], derivedFromMemoryRevisions: [String]
    ) {
        self.memoryID = memoryID
        self.revisionID = revisionID
        self.scope = scope
        self.assertionKind = assertionKind
        self.evidence = evidence
        self.derivedFromMemoryRevisions = derivedFromMemoryRevisions
    }
}

/// Port of apps/mobile/src/features/settings/useMemoryEditSession.ts:42-162.
@Observable @MainActor
public final class SettingsMemoryEditSession {
    public static var editClosedMessage: String {
        GoatL10n.sourceText("Edit closed because this memory is no longer the version you started from. Your unsaved text was not kept.")
    }

    public enum EditedState: Equatable { case no, differs, kept }

    public let memoryID: String
    public private(set) var seen: SettingsMemoryExposure?
    public private(set) var start: SettingsMemoryEditStart?
    public private(set) var edited: EditedState = .no
    public private(set) var draftText: String?
    public private(set) var seeded: Bool = false
    public private(set) var ownRequest: SettingsMemoryOwnRequest?
    public private(set) var notice: String?
    public private(set) var saveStatus: SettingsMemorySaveStatus?
    public private(set) var reviewing: Bool = false

    public var isEdited: Bool { edited != .no }
    public var needsReview: Bool { saveStatus?.needsReview == true }
    public var saveMessage: String? { saveStatus?.message }

    public init(memoryID: String) {
        self.memoryID = memoryID
    }

    public func observeVisibleItem(exposure: SettingsMemoryExposure) {
        if seen != exposure { seen = exposure }
        if ownRequest == .pending { ownRequest = nil }
    }

    public func begin(start: SettingsMemoryEditStart) {
        guard self.start == nil, !needsReview, !(reviewing && ownRequest == .pending) else { return }
        reviewing = false
        saveStatus = nil
        self.start = start
        edited = .no
        seeded = false
        notice = nil
    }

    public func seedDraft(_ text: String) {
        draftText = text
        if start != nil { seeded = true }
    }

    public func handleTextChange(_ text: String, originalText: String?) {
        draftText = text
        if edited == .kept || originalText == nil {
            edited = .kept
        } else {
            edited = text == originalText ? .no : .differs
        }
    }

    public func handleSaveStart() { ownRequest = .save }

    public func handleSaveSettled(_ status: SettingsMemorySaveStatus) {
        saveStatus = status
        ownRequest = (status == .accepted || status == .pending) ? .pending : nil
    }

    public func reviewLatest(refresh: () -> Void) {
        start = nil
        reviewing = true
        saveStatus = nil
        notice = nil
        ownRequest = .pending
        refresh()
    }

    public func close() {
        start = nil
        if ownRequest == .save { ownRequest = nil }
    }

    public func showAgain(refresh: () -> Void) {
        ownRequest = .pending
        refresh()
    }

    public func clearDraftExternally(canWrite: Bool, exposure: SettingsMemoryExposure) {
        draftText = nil
        reconcile(canWrite: canWrite, itemPresent: false, exposure: exposure)
    }

    public func reconcile(canWrite: Bool, itemPresent: Bool, exposure: SettingsMemoryExposure) {
        let gap: SettingsMemoryBodyGap? = (!itemPresent && seen != nil)
            ? SettingsMemoryExposure.bodyGap(seen: seen!, now: exposure, memoryID: memoryID)
            : nil
        let draftLost = start != nil && seeded && draftText == nil
        if start != nil,
           (!canWrite || (ownRequest != .save && (draftLost || gap == .forgotten || gap == .unavailable || (gap == .unchanged && edited == .no)))) {
            start = nil
            seeded = false
            if canWrite && draftLost && edited != .no && gap != .forgotten && gap != .unavailable {
                notice = Self.editClosedMessage
            }
        }
    }
}

/// Port of apps/mobile/src/features/settings/MemoryEditor.tsx:37-280.
@Observable @MainActor
public final class SettingsMemoryEditorViewModel {
    public enum CloseOutcome: Equatable { case closeImmediately, blockWhileSaving, confirmDiscard }

    public let environmentID: String
    public let memorySpaceID: String
    public let scope: GoatCoreLegacyMemoryScope
    public let scopeLabel: String
    public let start: SettingsMemoryEditStart?
    public let memoryID: String
    public var canWrite: Bool
    public var text: String?
    public var edited: Bool
    public var masked: Bool
    public private(set) var pending: Bool = false
    public private(set) var saveStatus: SettingsMemorySaveStatus?
    public private(set) var activeOperationID: String?
    public var showingDiscardConfirm: Bool = false
    public var showingSavingAlert: Bool = false
    private var saved: Bool = false

    private let client: any GoatCoreClientProtocol
    private let onTextChange: ((String) -> Void)?
    private let onSaveStart: (() -> Void)?
    private let onSaveSettled: ((SettingsMemorySaveStatus) -> Void)?
    private let onReviewLatest: (() -> Void)?
    private let onClose: () -> Void

    public init(
        environmentID: String,
        memorySpaceID: String,
        scope: GoatCoreLegacyMemoryScope,
        scopeLabel: String? = nil,
        start: SettingsMemoryEditStart? = nil,
        seedText: String? = nil,
        edited: Bool = true,
        masked: Bool = false,
        canWrite: Bool,
        client: any GoatCoreClientProtocol,
        onTextChange: ((String) -> Void)? = nil,
        onSaveStart: (() -> Void)? = nil,
        onSaveSettled: ((SettingsMemorySaveStatus) -> Void)? = nil,
        onReviewLatest: (() -> Void)? = nil,
        onClose: @escaping () -> Void
    ) {
        self.environmentID = environmentID
        self.memorySpaceID = memorySpaceID
        self.scope = scope
        self.scopeLabel = scopeLabel ?? SettingsMemoryScreenParts.scopeLabel(start?.scope ?? scope)
        self.start = start
        self.memoryID = start?.memoryID ?? SettingsMemoryScreenParts.operationID()
        self.canWrite = canWrite
        self.text = start != nil ? (seedText ?? "") : ""
        self.edited = start != nil ? edited : true
        self.masked = masked
        self.client = client
        self.onTextChange = onTextChange
        self.onSaveStart = onSaveStart
        self.onSaveSettled = onSaveSettled
        self.onReviewLatest = onReviewLatest
        self.onClose = onClose
    }

    public var title: String { start != nil ? GoatL10n.sourceText("Edit memory") : GoatL10n.sourceText("New memory") }
    public var errorMessage: String? { saveStatus?.message }
    public var needsReview: Bool { saveStatus?.needsReview == true }
    public var isRetryMode: Bool { saveStatus == .uncertain }
    public var saveButtonTitle: String { isRetryMode ? GoatL10n.sourceText("Retry save request") : GoatL10n.sourceText("Save memory") }
    public var canReviewLatest: Bool { needsReview && onReviewLatest != nil }

    public var hasUnsavedChanges: Bool {
        if start != nil { return edited }
        return !(text?.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ?? true)
    }

    public var canSave: Bool {
        canWrite && !pending && !masked && edited && !needsReview &&
            !(text?.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ?? true)
    }

    public func updateText(_ next: String) {
        text = next
        onTextChange?(next)
    }

    /// MemoryEditor.tsx:187-200: disable interactive swipe-down dismissal while dirty or saving.
    public var blocksInteractiveDismiss: Bool {
        !saved && (pending || hasUnsavedChanges)
    }

    public func requestClose() -> CloseOutcome {
        if saved {
            onClose()
            return .closeImmediately
        }
        if pending { return .blockWhileSaving }
        if hasUnsavedChanges { return .confirmDiscard }
        onClose()
        return .closeImmediately
    }

    /// MemoryEditor.tsx:169-200: route Close and sheet dismissal through RN's guarded close alerts.
    @discardableResult
    public func guardedClose() -> CloseOutcome {
        let outcome = requestClose()
        switch outcome {
        case .closeImmediately:
            showingDiscardConfirm = false
            showingSavingAlert = false
        case .blockWhileSaving:
            showingDiscardConfirm = false
            showingSavingAlert = true
        case .confirmDiscard:
            showingSavingAlert = false
            showingDiscardConfirm = true
        }
        return outcome
    }

    public func discardAndClose() {
        guard !pending else {
            showingDiscardConfirm = false
            showingSavingAlert = true
            return
        }
        showingDiscardConfirm = false
        onClose()
    }
    public func reviewLatest() { onReviewLatest?() }

    public func save() async {
        guard let current = text, canSave else { return }
        if activeOperationID == nil { activeOperationID = SettingsMemoryScreenParts.operationID() }
        guard let requestedOpID = activeOperationID else { return }
        pending = true
        saveStatus = nil
        onSaveStart?()
        let input = GoatCoreLegacyMemoryUpsertInput(
            memorySpaceId: memorySpaceID,
            operationId: requestedOpID,
            memoryId: memoryID,
            expectedHeads: start.map { [$0.revisionID] } ?? [],
            scope: start?.scope ?? scope,
            assertionKind: start?.assertionKind ?? "fact",
            payload: GoatCoreLegacyMemoryPayload(
                text: current,
                evidence: start?.evidence ?? [.init(origin: "user", messageIds: [])],
                derivedFromMemoryRevisions: start?.derivedFromMemoryRevisions ?? []
            ),
            baseBoundary: nil
        )
        let settled: SettingsMemorySaveStatus
        do {
            let receipt = try await client.upsertLegacyMemory(environmentID: environmentID, input: input)
            settled = SettingsMemorySaveStatus.from(receipt: receipt)
        } catch {
            settled = SettingsMemorySaveStatus.from(error: error)
        }
        pending = false
        guard canWrite else { return }
        if settled != .uncertain { activeOperationID = nil }
        saveStatus = settled
        onSaveSettled?(settled)
        if settled == .accepted || settled == .pending {
            saved = true
            onClose()
        }
    }
}

public struct SettingsMemoryEditorView: View {
    @Bindable var model: SettingsMemoryEditorViewModel

    public init(model: SettingsMemoryEditorViewModel) { self.model = model }

    public var body: some View {
        SettingsInsetList(title: model.title) {
            Section {
                SettingsMemoryInlineCopy(GoatL10n.sourceText("Save to: \(model.scopeLabel)"))
                if model.text == nil && !model.pending {
                    SettingsMemoryInlineCopy(GoatL10n.sourceText("The draft is no longer available. Close and reopen this memory."))
                } else {
                    SettingsMemoryField(
                        label: GoatL10n.sourceText("Memory text"),
                        text: Binding(
                            get: { model.masked ? "" : (model.text ?? "") },
                            set: { model.updateText($0) }
                        ),
                        disabled: model.masked || model.pending || model.isRetryMode || model.needsReview || !model.canWrite,
                        multiline: true
                    )
                    if model.needsReview {
                        if model.canReviewLatest {
                            SettingsMemoryActionRow(label: GoatL10n.sourceText("Review latest memory")) { model.reviewLatest() }
                        }
                    } else {
                        SettingsMemoryActionRow(label: model.saveButtonTitle, disabled: !model.canSave) {
                            Task { await model.save() }
                        }
                    }
                }
                if let error = model.errorMessage {
                    SettingsMemoryInlineCopy(error)
                }
            }
        }
        .toolbar {
            ToolbarItem(placement: .cancellationAction) {
                Button(GoatL10n.sourceText("Close")) {
                    _ = model.guardedClose()
                }
                .disabled(model.pending)
                .accessibilityLabel(GoatL10n.sourceText("Close editor"))
            }
        }
        .alert(GoatL10n.sourceText("Discard changes?"), isPresented: $model.showingDiscardConfirm) {
            Button(GoatL10n.sourceText("Keep editing"), role: .cancel) {}
            Button(GoatL10n.sourceText("Discard changes"), role: .destructive) { model.discardAndClose() }
        } message: {
            Text(GoatL10n.sourceText("Your unsaved changes will be lost."))
        }
        .alert(GoatL10n.sourceText("Saving memory"), isPresented: $model.showingSavingAlert) {
            Button(GoatL10n.sourceText("OK"), role: .cancel) {}
        } message: {
            Text(GoatL10n.sourceText("Wait for the save request to finish before closing."))
        }
    }
}

/// Port of MemoryEditRecovery (MemoryEditor.tsx:259-280).
public struct SettingsMemoryEditRecoveryView: View {
    @Bindable var session: SettingsMemoryEditSession
    let item: GoatCoreLegacyMemoryItem?
    let canWrite: Bool
    let refresh: () -> Void

    public init(session: SettingsMemoryEditSession, item: GoatCoreLegacyMemoryItem?, canWrite: Bool, refresh: @escaping () -> Void) {
        self.session = session
        self.item = item
        self.canWrite = canWrite
        self.refresh = refresh
    }

    public var body: some View {
        if let message = session.saveMessage {
            SettingsMemoryInlineCopy(message)
        }
        if session.needsReview && canWrite {
            SettingsMemoryActionRow(label: GoatL10n.sourceText("Review latest memory")) { session.reviewLatest(refresh: refresh) }
        }
        if session.reviewing && session.ownRequest != .pending, item?.status == "active", let revID = item?.revision?.revisionId {
            SettingsMemoryInlineCopy(GoatL10n.sourceText("Current revision: \(revID)"))
        }
    }
}
