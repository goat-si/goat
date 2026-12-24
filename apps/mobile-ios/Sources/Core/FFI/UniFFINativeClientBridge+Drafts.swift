import Foundation
#if canImport(ObjectiveC)
import ObjectiveC
#endif
#if canImport(GoatClientCore)
import GoatClientCore
#endif

// MARK: - RS-2 Thread Baseline LRU Seam (`ConversationCache`)

/// Persisted thread baseline loaded from Rust `ConversationCache` (`conversations.sqlite`).
public struct NativeThreadBaselineRecord: Sendable, Equatable {
    public let scopeKey: String
    public let seq: UInt64
    public let payloadJSON: String

    public init(scopeKey: String, seq: UInt64, payloadJSON: String) {
        self.scopeKey = scopeKey
        self.seq = seq
        self.payloadJSON = payloadJSON
    }
}

/// Pure-Swift seam over Rust `ConversationCache::{load_thread_baseline, save_thread_baseline}`
/// and `thread_baseline_scope_key` (`crates/goat2-client-ffi/src/cache.rs`).
public protocol NativeThreadBaselineCacheBridge: AnyObject, Sendable {
    func threadBaselineScopeKey(environmentID: String, threadID: String) -> String
    func loadThreadBaseline(environmentID: String, threadID: String) throws -> NativeThreadBaselineRecord?
    func saveThreadBaseline(
        environmentID: String,
        threadID: String,
        seq: UInt64,
        payloadJSON: String,
        essential: Bool
    ) throws
    func removeThreadBaseline(environmentID: String, threadID: String) throws
}

// MARK: - RS-2 Composer v2 Drafts & Sticky Model Seam (`ComposerOutboxHandle`)

public enum NativeComposerReasoningEffort: String, Sendable, Equatable, Hashable, CaseIterable {
    case low
    case medium
    case high
    case max
}

public enum NativeComposerInteractionMode: String, Sendable, Equatable, Hashable, CaseIterable {
    case `default`
    case plan
    case review
    case steer
}

public struct NativeComposerModelSelection: Sendable, Equatable, Hashable {
    public let providerInstanceID: String
    public let modelID: String
    public let reasoningEffort: NativeComposerReasoningEffort?
    public let interactionMode: NativeComposerInteractionMode

    public init(
        providerInstanceID: String,
        modelID: String,
        reasoningEffort: NativeComposerReasoningEffort? = nil,
        interactionMode: NativeComposerInteractionMode = .default
    ) {
        self.providerInstanceID = providerInstanceID
        self.modelID = modelID
        self.reasoningEffort = reasoningEffort
        self.interactionMode = interactionMode
    }
}

public struct NativeComposerDraftAttachmentRecord: Sendable, Equatable, Hashable {
    public let attachmentID: String
    public let filePath: String
    public let fileName: String
    public let mimeType: String
    public let byteSize: UInt64
    public let sha256Hex: String
    public let stagedAtMs: UInt64

    public init(
        attachmentID: String,
        filePath: String,
        fileName: String,
        mimeType: String,
        byteSize: UInt64,
        sha256Hex: String,
        stagedAtMs: UInt64
    ) {
        self.attachmentID = attachmentID
        self.filePath = filePath
        self.fileName = fileName
        self.mimeType = mimeType
        self.byteSize = byteSize
        self.sha256Hex = sha256Hex
        self.stagedAtMs = stagedAtMs
    }
}

public struct NativeComposerDraftRecord: Sendable, Equatable {
    public let environmentID: String
    public let scopeID: String
    public let text: String
    public let attachmentPaths: [String]
    public let updatedAtMs: UInt64
    public let attachments: [NativeComposerDraftAttachmentRecord]
    public let modelSelection: NativeComposerModelSelection?
    public let replyToMessageID: String?
    public let editingOutboxEntryID: String?
    public let editSessionID: UInt64?

    public init(
        environmentID: String,
        scopeID: String,
        text: String,
        attachmentPaths: [String] = [],
        updatedAtMs: UInt64 = 0,
        attachments: [NativeComposerDraftAttachmentRecord] = [],
        modelSelection: NativeComposerModelSelection? = nil,
        replyToMessageID: String? = nil,
        editingOutboxEntryID: String? = nil,
        editSessionID: UInt64? = nil
    ) {
        self.environmentID = environmentID
        self.scopeID = scopeID
        self.text = text
        self.attachmentPaths = attachmentPaths
        self.updatedAtMs = updatedAtMs
        self.attachments = attachments
        self.modelSelection = modelSelection
        self.replyToMessageID = replyToMessageID
        self.editingOutboxEntryID = editingOutboxEntryID
        self.editSessionID = editSessionID
    }
}

/// Pure-Swift seam over Rust `ComposerOutboxHandle` v2 atomic draft & sticky-model persistence
/// (`crates/goat2-client-ffi/src/composer_outbox_ffi/handle.rs`).
public protocol NativeComposerDraftsBridge: AnyObject, Sendable {
    func listComposerDrafts() throws -> [NativeComposerDraftRecord]
    func getComposerDraft(environmentID: String, scopeID: String) throws -> NativeComposerDraftRecord?
    func setComposerDraftText(
        environmentID: String,
        scopeID: String,
        text: String,
        nowMs: UInt64
    ) throws -> NativeComposerDraftRecord
    func setComposerDraftModelSelection(
        environmentID: String,
        scopeID: String,
        selection: NativeComposerModelSelection,
        nowMs: UInt64
    ) throws -> NativeComposerDraftRecord
    func clearComposerDraft(
        environmentID: String,
        scopeID: String,
        preserveModelSelection: Bool,
        nowMs: UInt64
    ) throws -> Bool
    func getStickyModelSelection() throws -> NativeComposerModelSelection?
    func setStickyModelSelection(_ selection: NativeComposerModelSelection?) throws
    func flushComposerDrafts() throws
}

// MARK: - RS-2 Durable Notes Outbox Bridge Seam (`NotesStoreHandle`)

/// Exposes a `0xdead10cc`-safe Rust `NotesStoreHandle` backend sharing `NativeClientHandle.shellCache`.
public protocol NativeNotesOutboxBridge: AnyObject, Sendable {
    var notesOutboxBackend: (any GoatNotesOutboxBackend)? { get }
}

// MARK: - LiveGoatCoreClient Composer v2 Drafts & Sticky Model Facade

extension LiveGoatCoreClient {
    private static func currentEpochMs() -> UInt64 {
        UInt64(max(0, Date().timeIntervalSince1970 * 1000.0))
    }

    private func requireComposerDraftsBridge(operation: String) throws -> any NativeComposerDraftsBridge {
        guard let drafts = bridge as? any NativeComposerDraftsBridge else {
            throw GoatCoreError.coreBindingNotAttached(operation: operation)
        }
        return drafts
    }

    public func listPersistedComposerDrafts() throws -> [NativeComposerDraftRecord] {
        try requireComposerDraftsBridge(operation: "listComposerDrafts").listComposerDrafts()
    }

    public func getPersistedComposerDraft(
        environmentID: String,
        scopeID: String
    ) throws -> NativeComposerDraftRecord? {
        try requireComposerDraftsBridge(operation: "getComposerDraft")
            .getComposerDraft(environmentID: environmentID, scopeID: scopeID)
    }

    public func setPersistedComposerDraftText(
        environmentID: String,
        scopeID: String,
        text: String,
        nowMs: UInt64? = nil
    ) throws -> NativeComposerDraftRecord {
        try requireComposerDraftsBridge(operation: "setComposerDraftText")
            .setComposerDraftText(
                environmentID: environmentID,
                scopeID: scopeID,
                text: text,
                nowMs: nowMs ?? Self.currentEpochMs()
            )
    }

    public func setPersistedComposerDraftModelSelection(
        environmentID: String,
        scopeID: String,
        selection: NativeComposerModelSelection,
        nowMs: UInt64? = nil
    ) throws -> NativeComposerDraftRecord {
        try requireComposerDraftsBridge(operation: "setComposerDraftModelSelection")
            .setComposerDraftModelSelection(
                environmentID: environmentID,
                scopeID: scopeID,
                selection: selection,
                nowMs: nowMs ?? Self.currentEpochMs()
            )
    }

    public func clearPersistedComposerDraft(
        environmentID: String,
        scopeID: String,
        preserveModelSelection: Bool = false,
        nowMs: UInt64? = nil
    ) throws -> Bool {
        try requireComposerDraftsBridge(operation: "clearComposerDraft")
            .clearComposerDraft(
                environmentID: environmentID,
                scopeID: scopeID,
                preserveModelSelection: preserveModelSelection,
                nowMs: nowMs ?? Self.currentEpochMs()
            )
    }

    public func getPersistedStickyModelSelection() throws -> NativeComposerModelSelection? {
        try requireComposerDraftsBridge(operation: "getStickyModelSelection").getStickyModelSelection()
    }

    public func setPersistedStickyModelSelection(_ selection: NativeComposerModelSelection?) throws {
        try requireComposerDraftsBridge(operation: "setStickyModelSelection")
            .setStickyModelSelection(selection)
    }

    public func flushPersistedComposerDrafts() throws {
        try requireComposerDraftsBridge(operation: "flushComposerDrafts").flushComposerDrafts()
    }
}

// MARK: - UniFFI Rust Bindings (`GoatClientCore`)

#if canImport(GoatClientCore)

extension UniFFINativeClientBridge: NativeThreadBaselineCacheBridge {
    public func threadBaselineScopeKey(environmentID: String, threadID: String) -> String {
        GoatClientCore.threadBaselineScopeKey(environmentId: environmentID, threadId: threadID)
    }

    public func loadThreadBaseline(environmentID: String, threadID: String) throws -> NativeThreadBaselineRecord? {
        let cache = conversationCache
        guard let scope = try cache.loadThreadBaseline(
            generation: cache.generation(),
            kind: .required,
            environmentId: environmentID,
            threadId: threadID
        ) else {
            return nil
        }
        return NativeThreadBaselineRecord(
            scopeKey: scope.scope,
            seq: scope.baselineSeq,
            payloadJSON: String(decoding: scope.baseline, as: UTF8.self)
        )
    }

    public func saveThreadBaseline(
        environmentID: String,
        threadID: String,
        seq: UInt64,
        payloadJSON: String,
        essential: Bool
    ) throws {
        let cache = conversationCache
        _ = try cache.saveThreadBaseline(
            generation: cache.generation(),
            kind: essential ? .essential : .optional,
            environmentId: environmentID,
            threadId: threadID,
            seq: seq,
            payload: Data(payloadJSON.utf8)
        )
    }

    public func removeThreadBaseline(environmentID: String, threadID: String) throws {
        let cache = conversationCache
        let scope = GoatClientCore.threadBaselineScopeKey(environmentId: environmentID, threadId: threadID)
        _ = try cache.write(
            generation: cache.generation(),
            kind: .essential,
            op: .removeScope(scope: scope)
        )
    }
}

extension UniFFINativeClientBridge: NativeComposerDraftsBridge {
    public func listComposerDrafts() throws -> [NativeComposerDraftRecord] {
        try composerOutbox.listDrafts().map(Self.mapComposerDraft)
    }

    public func getComposerDraft(environmentID: String, scopeID: String) throws -> NativeComposerDraftRecord? {
        let key = FfiComposerDraftKey(environmentId: environmentID, scopeId: scopeID)
        return try composerOutbox.getDraft(key: key).map(Self.mapComposerDraft)
    }

    public func setComposerDraftText(
        environmentID: String,
        scopeID: String,
        text: String,
        nowMs: UInt64
    ) throws -> NativeComposerDraftRecord {
        let key = FfiComposerDraftKey(environmentId: environmentID, scopeId: scopeID)
        return Self.mapComposerDraft(try composerOutbox.setDraftText(key: key, text: text, nowMs: nowMs))
    }

    public func setComposerDraftModelSelection(
        environmentID: String,
        scopeID: String,
        selection: NativeComposerModelSelection,
        nowMs: UInt64
    ) throws -> NativeComposerDraftRecord {
        let key = FfiComposerDraftKey(environmentId: environmentID, scopeId: scopeID)
        return Self.mapComposerDraft(
            try composerOutbox.setModelSelection(
                key: key,
                selection: Self.toFfiModelSelection(selection),
                nowMs: nowMs
            )
        )
    }

    public func clearComposerDraft(
        environmentID: String,
        scopeID: String,
        preserveModelSelection: Bool,
        nowMs: UInt64
    ) throws -> Bool {
        let key = FfiComposerDraftKey(environmentId: environmentID, scopeId: scopeID)
        return try composerOutbox.clearDraft(
            key: key,
            preserveModelSelection: preserveModelSelection,
            nowMs: nowMs
        )
    }

    public func getStickyModelSelection() throws -> NativeComposerModelSelection? {
        try composerOutbox.getStickyModelSelection().map(Self.mapModelSelection)
    }

    public func setStickyModelSelection(_ selection: NativeComposerModelSelection?) throws {
        try composerOutbox.setStickyModelSelection(selection: selection.map(Self.toFfiModelSelection))
    }

    public func flushComposerDrafts() throws {
        try composerOutbox.flushDrafts()
    }

    private static func mapReasoningEffort(_ effort: FfiReasoningEffort) -> NativeComposerReasoningEffort {
        switch effort {
        case .low: .low
        case .medium: .medium
        case .high: .high
        case .max: .max
        }
    }

    private static func toFfiReasoningEffort(_ effort: NativeComposerReasoningEffort) -> FfiReasoningEffort {
        switch effort {
        case .low: .low
        case .medium: .medium
        case .high: .high
        case .max: .max
        }
    }

    private static func mapInteractionMode(_ mode: FfiComposerInteractionMode) -> NativeComposerInteractionMode {
        switch mode {
        case .default: .default
        case .plan: .plan
        case .review: .review
        case .steer: .steer
        }
    }

    private static func toFfiInteractionMode(_ mode: NativeComposerInteractionMode) -> FfiComposerInteractionMode {
        switch mode {
        case .default: .default
        case .plan: .plan
        case .review: .review
        case .steer: .steer
        }
    }

    private static func mapModelSelection(_ selection: FfiComposerModelSelection) -> NativeComposerModelSelection {
        NativeComposerModelSelection(
            providerInstanceID: selection.providerInstanceId,
            modelID: selection.modelId,
            reasoningEffort: selection.reasoningEffort.map(mapReasoningEffort),
            interactionMode: mapInteractionMode(selection.interactionMode)
        )
    }

    private static func toFfiModelSelection(_ selection: NativeComposerModelSelection) -> FfiComposerModelSelection {
        FfiComposerModelSelection(
            providerInstanceId: selection.providerInstanceID,
            modelId: selection.modelID,
            reasoningEffort: selection.reasoningEffort.map(toFfiReasoningEffort),
            interactionMode: toFfiInteractionMode(selection.interactionMode)
        )
    }

    private static func mapComposerDraft(_ state: FfiComposerDraftState) -> NativeComposerDraftRecord {
        NativeComposerDraftRecord(
            environmentID: state.key.environmentId,
            scopeID: state.key.scopeId,
            text: state.text,
            attachmentPaths: state.attachmentPaths,
            updatedAtMs: state.updatedAtMs,
            attachments: state.attachments.map {
                NativeComposerDraftAttachmentRecord(
                    attachmentID: $0.attachmentId,
                    filePath: $0.filePath,
                    fileName: $0.fileName,
                    mimeType: $0.mimeType,
                    byteSize: $0.byteSize,
                    sha256Hex: $0.sha256Hex,
                    stagedAtMs: $0.stagedAtMs
                )
            },
            modelSelection: state.modelSelection.map(mapModelSelection),
            replyToMessageID: state.replyToMessageId,
            editingOutboxEntryID: state.editingOutboxEntryId,
            editSessionID: state.editSessionId
        )
    }
}

/// Associated-object attachment so `NotesStoreHandle.openWithShellCache` opens once per
/// `UniFFINativeClientBridge` (never holding locks across SQLite open) and releases
/// deterministically during `UniFFINativeClientBridge.deinit` (`0xdead10cc`-safe).
private enum RustNotesBackendAssociation {
    nonisolated(unsafe) static var key: UInt8 = 0

    static func backend(for bridge: UniFFINativeClientBridge) -> RustNotesOutboxBackend? {
        if let existing = bridge.lock.withLock({
            objc_getAssociatedObject(bridge, &key) as? RustNotesOutboxBackend
        }) {
            return existing
        }
        let created: RustNotesOutboxBackend
        do {
            let handle = try NotesStoreHandle.openWithShellCache(
                environmentId: "default",
                shellCache: bridge.shellCache
            )
            created = RustNotesOutboxBackend(handle: handle)
        } catch {
            GoatCoreLog.error("NotesStoreHandle.openWithShellCache failed: \(error)")
            return nil
        }
        return bridge.lock.withLock {
            if let existing = objc_getAssociatedObject(bridge, &key) as? RustNotesOutboxBackend {
                return existing
            }
            objc_setAssociatedObject(bridge, &key, created, .OBJC_ASSOCIATION_RETAIN_NONATOMIC)
            return created
        }
    }
}

/// Durable Rust `NotesStoreHandle` adapter backed by `shell-store.sqlite` (`note_outbox` + `revoked_envs`).
final class RustNotesOutboxBackend: GoatNotesOutboxBackend, @unchecked Sendable {
    private let handle: NotesStoreHandle

    init(handle: NotesStoreHandle) {
        self.handle = handle
    }

    func enqueueNoteOutbox(
        environmentID: String,
        path: String,
        title: String?,
        body: String,
        status: GoatNoteStatus?,
        tags: [String],
        baseRevision: String?,
        nowMs: UInt64
    ) throws -> GoatNoteOutboxEntry {
        let write = FfiNoteOutboxWrite(
            environmentId: environmentID,
            path: path,
            title: title,
            body: body,
            status: status?.rawValue,
            tags: tags,
            baseRevision: baseRevision,
            nowMs: nowMs
        )
        return Self.mapEntry(try handle.enqueueNoteOutbox(write: write))
    }

    func listNoteOutbox(environmentID: String?) throws -> [GoatNoteOutboxEntry] {
        try handle.listNoteOutbox(environmentId: environmentID).map(Self.mapEntry)
    }

    func markNoteOutboxInFlight(environmentID: String, path: String) throws -> GoatNoteOutboxEntry {
        Self.mapEntry(try handle.markNoteOutboxInFlight(environmentId: environmentID, path: path))
    }

    func ackNoteOutbox(
        environmentID: String,
        path: String,
        sentUpdatedAtMs: UInt64,
        newRevision: String
    ) throws -> GoatNoteOutboxEntry? {
        try handle.ackNoteOutbox(
            environmentId: environmentID,
            path: path,
            sentUpdatedAtMs: sentUpdatedAtMs,
            newRevision: newRevision
        ).map(Self.mapEntry)
    }

    func markNoteOutboxConflict(
        environmentID: String,
        path: String,
        remoteNoteJSON: String
    ) throws -> GoatNoteOutboxEntry {
        Self.mapEntry(
            try handle.markNoteOutboxConflict(
                environmentId: environmentID,
                path: path,
                remoteNoteJson: remoteNoteJSON
            )
        )
    }

    func resolveNoteOutboxConflict(
        environmentID: String,
        path: String,
        keepMine: Bool,
        newBaseRevision: String?
    ) throws -> GoatNoteOutboxEntry? {
        try handle.resolveNoteOutboxConflict(
            environmentId: environmentID,
            path: path,
            keepMine: keepMine,
            newBaseRevision: newBaseRevision
        ).map(Self.mapEntry)
    }

    func removeNoteOutbox(environmentID: String, path: String) throws -> Bool {
        try handle.removeNoteOutbox(environmentId: environmentID, path: path)
    }

    func clearNoteOutboxInFlight(environmentID: String, path: String, sentUpdatedAtMs: UInt64?) throws -> GoatNoteOutboxEntry? {
        try handle.clearInFlight(environmentId: environmentID, path: path, sentUpdatedAtMs: sentUpdatedAtMs).map(Self.mapEntry)
    }

    func clearHostNoteOutboxInFlight(environmentID: String) throws -> UInt64 {
        try handle.clearHostInFlight(environmentId: environmentID)
    }

    func revokeEnvironment(
        environmentID: String,
        reason: GoatRevokedEnvReason,
        nowMs: UInt64
    ) throws -> GoatRevokedEnvTombstone {
        Self.mapTombstone(
            try handle.revokeEnvironment(
                environmentId: environmentID,
                reason: Self.toFfiRevokedReason(reason),
                nowMs: nowMs
            )
        )
    }

    func reinstateEnvironment(environmentID: String) throws -> GoatRevokedEnvTombstone? {
        try handle.reinstateEnvironment(environmentId: environmentID).map(Self.mapTombstone)
    }

    func getRevokedEnvTombstone(environmentID: String) throws -> GoatRevokedEnvTombstone? {
        try handle.getRevokedEnvTombstone(environmentId: environmentID).map(Self.mapTombstone)
    }

    func isEnvironmentRevoked(environmentID: String) throws -> Bool {
        try handle.isEnvironmentRevoked(environmentId: environmentID)
    }

    func listRevokedEnvs() throws -> [GoatRevokedEnvTombstone] {
        try handle.listRevokedEnvs().map(Self.mapTombstone)
    }

    private static func mapEntry(_ ffi: FfiNoteOutboxEntry) -> GoatNoteOutboxEntry {
        let decodedConflict: GoatNoteDocument? = {
            guard ffi.state == .conflict else { return nil }
            if let raw = ffi.conflictRemoteJson,
               let parsed = GoatNoteDocument.decodeRemoteNoteJSON(
                   raw,
                   fallbackEnvironmentID: ffi.environmentId,
                   fallbackPath: ffi.path
               )
            {
                return parsed
            }
            return GoatNoteDocument(
                environmentID: ffi.environmentId,
                path: ffi.path,
                title: ffi.title ?? ffi.path,
                body: "",
                status: GoatNoteStatus(wire: ffi.status),
                revision: nil
            )
        }()
        return GoatNoteOutboxEntry(
            environmentID: ffi.environmentId,
            path: ffi.path,
            title: ffi.title,
            body: ffi.body,
            status: GoatNoteStatus(wire: ffi.status),
            tags: ffi.tags,
            baseRevision: ffi.baseRevision,
            localUpdatedAtMs: ffi.localUpdatedAtMs,
            inFlight: ffi.inFlight,
            conflictCurrent: decodedConflict,
            conflictRemoteJSON: ffi.conflictRemoteJson,
            lastError: ffi.state == .conflict ? "This note changed on the hub. Compare versions to resolve." : nil
        )
    }

    private static func toFfiRevokedReason(_ reason: GoatRevokedEnvReason) -> FfiRevokedEnvReason {
        switch reason {
        case .ws4401: .ws4401
        case .roomRevoked: .roomRevoked
        case .sealedKeyLost: .sealedKeyLost
        case .environmentRemoved: .environmentRemoved
        }
    }

    private static func mapRevokedReason(_ reason: FfiRevokedEnvReason) -> GoatRevokedEnvReason {
        switch reason {
        case .ws4401: .ws4401
        case .roomRevoked: .roomRevoked
        case .sealedKeyLost: .sealedKeyLost
        case .environmentRemoved: .environmentRemoved
        }
    }

    private static func mapTombstone(_ ffi: FfiRevokedEnvTombstone) -> GoatRevokedEnvTombstone {
        GoatRevokedEnvTombstone(
            environmentID: ffi.environmentId,
            reason: mapRevokedReason(ffi.reason),
            revokedAtMs: ffi.revokedAtMs,
            active: ffi.active,
            generation: ffi.generation
        )
    }
}

extension UniFFINativeClientBridge: NativeNotesOutboxBridge {
    public var notesOutboxBackend: (any GoatNotesOutboxBackend)? {
        RustNotesBackendAssociation.backend(for: self)
    }
}

#else

extension UniFFINativeClientBridge: NativeThreadBaselineCacheBridge {
    public func threadBaselineScopeKey(environmentID: String, threadID: String) -> String {
        "\(environmentID):\(threadID)"
    }

    public func loadThreadBaseline(environmentID: String, threadID: String) throws -> NativeThreadBaselineRecord? {
        _ = (environmentID, threadID)
        throw GoatCoreError.coreBindingNotAttached(operation: "ConversationCache.loadThreadBaseline")
    }

    public func saveThreadBaseline(
        environmentID: String,
        threadID: String,
        seq: UInt64,
        payloadJSON: String,
        essential: Bool
    ) throws {
        _ = (environmentID, threadID, seq, payloadJSON, essential)
        throw GoatCoreError.coreBindingNotAttached(operation: "ConversationCache.saveThreadBaseline")
    }

    public func removeThreadBaseline(environmentID: String, threadID: String) throws {
        _ = (environmentID, threadID)
        throw GoatCoreError.coreBindingNotAttached(operation: "ConversationCache.removeThreadBaseline")
    }
}

extension UniFFINativeClientBridge: NativeComposerDraftsBridge {
    public func listComposerDrafts() throws -> [NativeComposerDraftRecord] {
        throw GoatCoreError.coreBindingNotAttached(operation: "ComposerOutboxHandle.listDrafts")
    }

    public func getComposerDraft(environmentID: String, scopeID: String) throws -> NativeComposerDraftRecord? {
        _ = (environmentID, scopeID)
        throw GoatCoreError.coreBindingNotAttached(operation: "ComposerOutboxHandle.getDraft")
    }

    public func setComposerDraftText(
        environmentID: String,
        scopeID: String,
        text: String,
        nowMs: UInt64
    ) throws -> NativeComposerDraftRecord {
        _ = (environmentID, scopeID, text, nowMs)
        throw GoatCoreError.coreBindingNotAttached(operation: "ComposerOutboxHandle.setDraftText")
    }

    public func setComposerDraftModelSelection(
        environmentID: String,
        scopeID: String,
        selection: NativeComposerModelSelection,
        nowMs: UInt64
    ) throws -> NativeComposerDraftRecord {
        _ = (environmentID, scopeID, selection, nowMs)
        throw GoatCoreError.coreBindingNotAttached(operation: "ComposerOutboxHandle.setModelSelection")
    }

    public func clearComposerDraft(
        environmentID: String,
        scopeID: String,
        preserveModelSelection: Bool,
        nowMs: UInt64
    ) throws -> Bool {
        _ = (environmentID, scopeID, preserveModelSelection, nowMs)
        throw GoatCoreError.coreBindingNotAttached(operation: "ComposerOutboxHandle.clearDraft")
    }

    public func getStickyModelSelection() throws -> NativeComposerModelSelection? {
        throw GoatCoreError.coreBindingNotAttached(operation: "ComposerOutboxHandle.getStickyModelSelection")
    }

    public func setStickyModelSelection(_ selection: NativeComposerModelSelection?) throws {
        _ = selection
        throw GoatCoreError.coreBindingNotAttached(operation: "ComposerOutboxHandle.setStickyModelSelection")
    }

    public func flushComposerDrafts() throws {
        throw GoatCoreError.coreBindingNotAttached(operation: "ComposerOutboxHandle.flushDrafts")
    }
}

extension UniFFINativeClientBridge: NativeNotesOutboxBridge {
    public var notesOutboxBackend: (any GoatNotesOutboxBackend)? { nil }
}

#endif
