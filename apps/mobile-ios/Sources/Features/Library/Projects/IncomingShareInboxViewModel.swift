import Foundation
import Observation

@Observable
@MainActor
public final class IncomingShareInboxViewModel {
    public let store: any IncomingShareStore
    public let nativeSource: any IncomingShareNativeSource
    /// Reads and copies shared content so a draft survives the handoff (RN IncomingShareFileReader).
    public let fileReader: any IncomingShareFileReader
    public let now: @Sendable () -> Int64

    public private(set) var drafts: [IncomingShareDraft] = []
    public private(set) var importError: String?
    public private(set) var presentation = IncomingSharePresentationState.empty
    public private(set) var shareIDToPresent: String?
    public private(set) var isSheetOpen = false
    /// The share offered to the workspace. It stays so while a form with unsaved text keeps it from opening.
    private var offeredShareID: String?

    private var generation: UInt64 = 0
    private var operationActive = false
    private var operationWaiters: [CheckedContinuation<Void, Never>] = []

    // RN: apps/mobile/src/features/sharing/incoming-share-inbox.ts:54-55
    private func acquireOperation() async {
        if !operationActive {
            operationActive = true
            return
        }
        await withCheckedContinuation { operationWaiters.append($0) }
    }

    private func releaseOperation() {
        if operationWaiters.isEmpty {
            operationActive = false
        } else {
            operationWaiters.removeFirst().resume()
        }
    }

    public init(
        store: any IncomingShareStore,
        nativeSource: any IncomingShareNativeSource,
        fileReader: any IncomingShareFileReader,
        now: @escaping @Sendable () -> Int64 = { Int64(Date().timeIntervalSince1970 * 1000) }
    ) {
        self.store = store
        self.nativeSource = nativeSource
        self.fileReader = fileReader
        self.now = now
    }

    public var importAlert: UserVisibleAlert? {
        guard let importError else { return nil }
        return UserVisibleAlert(title: IncomingShareCopy.importTitle, message: importError)
    }

    public func refresh(ingestNative: Bool) async {
        await acquireOperation()
        defer { releaseOperation() }
        generation &+= 1
        let token = generation
        let loaded: [IncomingShareDraft]
        do {
            loaded = try await store.load()
        } catch {
            guard token == generation else { return }
            importError = visible(error)
            return
        }
        guard token == generation else { return }
        var persisted = IncomingShareInbox(drafts: loaded).drafts
        drafts = persisted
        syncPresentation()
        guard ingestNative else { return }
        let payloads: [IncomingSharePayload]
        do {
            payloads = try await nativeSource.pendingPayloads()
        } catch {
            guard token == generation else { return }
            importError = visible(error)
            return
        }
        guard token == generation else { return }
        let omitted = await (nativeSource as? any IncomingShareOmissionReporting)?.omittedFiles()?.notices() ?? []
        guard token == generation else { return }
        if payloads.isEmpty {
            // Every shared file was left out, so there is nothing to open a draft for.
            guard !omitted.isEmpty else { return }
            await nativeSource.clear()
            importError = omitted.joined(separator: "\n")
            return
        }
        let id = incomingShareID(for: payloads)
        if loaded.contains(where: { $0.id == id }) {
            // RN incoming-share-inbox.ts:86-93: a replayed handoff releases its temporary files, then clears.
            await releaseIncomingShareHandoffFiles(payloads, fileReader: fileReader)
            await nativeSource.clear()
            return
        }
        var draft: IncomingShareDraft
        do {
            draft = try await buildIncomingShareDraft(id: id, createdAtMs: now(), payloads: payloads, fileReader: fileReader)
            draft.warnings = omitted + draft.warnings
        } catch {
            await nativeSource.clear()
            guard token == generation else { return }
            importError = visible(error)
            return
        }
        do {
            try await store.write(draft)
        } catch {
            guard token == generation else { return }
            importError = visible(error)
            return
        }
        guard token == generation else { return }
        await nativeSource.clear()
        persisted = IncomingShareInbox(drafts: [draft] + persisted).drafts
        drafts = persisted
        syncPresentation()
    }

    public func dismissImportError() {
        importError = nil
    }

    public func retryImport() async {
        importError = nil
        await refresh(ingestNative: true)
    }

    /// The share to open now. One that a form kept back is not offered again until no form holds text.
    func shareToOpen(formsHoldText: Bool) -> IncomingShareDraft? {
        let isOffered = drafts.contains { $0.id == offeredShareID }
        if isSheetOpen || (isOffered && formsHoldText) { return nil }
        if !isOffered { offeredShareID = shareIDToPresent }
        return drafts.first { $0.id == offeredShareID }
    }

    /// Runs `open` once for an offered share, which is then used up.
    func openOffered(_ id: String, _ open: () -> Bool) -> Bool {
        guard offeredShareID == id, open() else { return false }
        offeredShareID = nil
        setSheetOpen(true)
        Task { await consume(id: id) }
        return true
    }

    public func setSheetOpen(_ open: Bool) {
        isSheetOpen = open
        syncPresentation()
    }

    public func consume(id: String) async {
        await acquireOperation()
        defer { releaseOperation() }
        do {
            try await store.remove(id: id)
            drafts.removeAll { $0.id == id }
            if presentation.presentedShareID == id || presentation.dismissedShareID == id {
                presentation = .empty
            }
            syncPresentation()
        } catch {
            importError = visible(error)
        }
    }

    public func reserve(id: String, destination: IncomingShareDestination) async throws {
        await acquireOperation()
        defer { releaseOperation() }
        var inbox = IncomingShareInbox(drafts: drafts)
        let before = inbox.drafts.first { $0.id == id }?.destination
        try inbox.reserve(id: id, destination: destination)
        if before == nil {
            guard let updated = inbox.drafts.first(where: { $0.id == id }) else { return }
            try await store.write(updated)
        }
        drafts = inbox.drafts
        syncPresentation()
    }

    public func release(id: String, destination: IncomingShareDestination) async throws {
        await acquireOperation()
        defer { releaseOperation() }
        var inbox = IncomingShareInbox(drafts: drafts)
        let before = inbox.drafts.first { $0.id == id }?.destination
        try inbox.release(id: id, destination: destination)
        if before == destination {
            guard let updated = inbox.drafts.first(where: { $0.id == id }) else { return }
            try await store.write(updated)
        }
        drafts = inbox.drafts
        syncPresentation()
    }

    private func syncPresentation() {
        let transition = nextIncomingSharePresentation(
            state: presentation,
            pendingShareID: drafts.first?.id,
            isSheetOpen: isSheetOpen
        )
        presentation = transition.state
        shareIDToPresent = transition.presentShareID
    }

    private func visible(_ error: any Error) -> String {
        if let localized = error as? any LocalizedError, let text = localized.errorDescription, !text.isEmpty {
            return text
        }
        let text = error.localizedDescription.trimmingCharacters(in: .whitespacesAndNewlines)
        return text.isEmpty ? IncomingShareCopy.importTitle : text
    }
}
