import Foundation
import Observation

// MARK: - Review Section & File Collapse Store

public struct ThreadReviewSectionKey: Sendable, Hashable {
    public let thread: GoatThreadRef
    public let sectionID: String

    public init(thread: GoatThreadRef, sectionID: String) {
        self.thread = thread
        self.sectionID = sectionID
    }
}

@MainActor
@Observable
public final class ThreadReviewSelectionStore {
    public static let shared = ThreadReviewSelectionStore()
    public nonisolated static let defaultChangesSectionID = "git:branch-range"

    public private(set) var selectedSectionIDByThread: [GoatThreadRef: String] = [:]
    public private(set) var collapsedFileIDsBySection: [ThreadReviewSectionKey: Set<String>] = [:]
    public private(set) var viewedFileIDsBySection: [ThreadReviewSectionKey: Set<String>] = [:]
    public private(set) var revealedLargeFileIDs: Set<String> = []
    @ObservationIgnored private var diffStoresBySection: [ThreadReviewSectionKey: RustDiffReadStoreBridge] = [:]

    public init() {}

    /// Hydrates the Rust `DiffReadStoreHandle` for `(thread, sectionID)` so reviewed-file toggles
    /// and diff reads stay backed by Rust, reconciling any pre-viewed paths and clearing stale state.
    /// Marks on files that are not loaded yet stay: only the diff's own files are reconciled.
    public func syncDiff(_ rawDiff: String?, thread: GoatThreadRef, sectionID: String, unloadedPaths: Set<String> = []) {
        let key = ThreadReviewSectionKey(thread: thread, sectionID: sectionID)
        guard let rawDiff, !rawDiff.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
            diffStoresBySection[key]?.clearScope(.workingTree)
            diffStoresBySection.removeValue(forKey: key)
            viewedFileIDsBySection[key] = viewedFileIDsBySection[key].map { $0.intersection(unloadedPaths) }
            return
        }
        let store = diffStoresBySection[key] ?? {
            let created = RustDiffReadStoreBridge()
            diffStoresBySection[key] = created
            return created
        }()
        let loaded = store.loadUnifiedDiff(scope: .workingTree, rawDiff: rawDiff)
        let loadedPaths = Set(loaded.map(\.summary.path))
        // Seed any paths marked viewed before `syncDiff` ran into Rust and prune stale entries.
        let priorPaths = Set((viewedFileIDsBySection[key] ?? []).map { Self.diffPath(from: $0, sectionID: sectionID) })
        var syncedPaths: Set<String> = []
        for path in loadedPaths {
            if priorPaths.contains(path) || store.isReviewed(scope: .workingTree, path: path) {
                if store.setReviewed(scope: .workingTree, path: path, reviewed: true) {
                    syncedPaths.insert(path)
                }
            }
        }
        viewedFileIDsBySection[key] = syncedPaths.union(priorPaths.intersection(unloadedPaths))
    }

    private static func diffPath(from fileID: String, sectionID: String) -> String {
        let pending = ReviewRenderableFile.pendingIDPrefix(sectionID)
        if fileID.hasPrefix(pending) { return String(fileID.dropFirst(pending.count)) }
        let prefix = "\(sectionID):f"
        guard fileID.hasPrefix(prefix) else { return fileID }
        let afterPrefix = fileID.dropFirst(prefix.count)
        guard let colon = afterPrefix.firstIndex(of: ":") else { return fileID }
        return String(afterPrefix[afterPrefix.index(after: colon)...])
    }

    public func selectSection(thread: GoatThreadRef, sectionId: String?) {
        if let sectionId {
            selectedSectionIDByThread[thread] = sectionId
        } else {
            selectedSectionIDByThread.removeValue(forKey: thread)
        }
    }

    public func selectedSectionID(for thread: GoatThreadRef) -> String? {
        selectedSectionIDByThread[thread]
    }

    public func resolvedSectionID(
        for thread: GoatThreadRef,
        sections: [ThreadReviewSectionPayload],
        preferredSectionID: String? = nil
    ) -> String? {
        let candidate = preferredSectionID ?? selectedSectionIDByThread[thread]
        return Self.resolveSectionID(storedSectionID: candidate, sections: sections)
    }

    public static func resolveSectionID(
        storedSectionID: String?,
        sections: [ThreadReviewSectionPayload]
    ) -> String? {
        if let stored = storedSectionID, sections.contains(where: { $0.id == stored }) {
            return stored
        }
        if sections.contains(where: { $0.id == defaultChangesSectionID }) {
            return defaultChangesSectionID
        }
        return sections.first?.id
    }

    public func isFileCollapsed(_ fileID: String, thread: GoatThreadRef, sectionID: String) -> Bool {
        collapsedFileIDsBySection[ThreadReviewSectionKey(thread: thread, sectionID: sectionID)]?.contains(fileID) == true
    }

    public func setFileCollapsed(_ fileID: String, collapsed: Bool, thread: GoatThreadRef, sectionID: String) {
        let key = ThreadReviewSectionKey(thread: thread, sectionID: sectionID)
        var set = collapsedFileIDsBySection[key] ?? []
        if collapsed {
            set.insert(fileID)
        } else {
            set.remove(fileID)
        }
        collapsedFileIDsBySection[key] = set
    }

    public func toggleFileCollapsed(_ fileID: String, thread: GoatThreadRef, sectionID: String) {
        let collapsed = isFileCollapsed(fileID, thread: thread, sectionID: sectionID)
        setFileCollapsed(fileID, collapsed: !collapsed, thread: thread, sectionID: sectionID)
    }

    public func isFileViewed(_ fileID: String, thread: GoatThreadRef, sectionID: String) -> Bool {
        let key = ThreadReviewSectionKey(thread: thread, sectionID: sectionID)
        let path = Self.diffPath(from: fileID, sectionID: sectionID)
        // Touch `viewedFileIDsBySection` so `@Observable` tracks changes cleanly.
        let tracked = viewedFileIDsBySection[key]
        if let store = diffStoresBySection[key], store.isPathLoaded(scope: .workingTree, path: path) {
            return store.isReviewed(scope: .workingTree, path: path)
        }
        return tracked?.contains(path) == true
    }

    /// Toggles viewed state for `fileID` scoped to `(thread, sectionID)`, syncing through Rust
    /// `DiffReadStoreHandle` when loaded and auto-collapsing when marked viewed.
    public func toggleFileViewed(_ fileID: String, thread: GoatThreadRef, sectionID: String) {
        let key = ThreadReviewSectionKey(thread: thread, sectionID: sectionID)
        let path = Self.diffPath(from: fileID, sectionID: sectionID)
        var set = viewedFileIDsBySection[key] ?? []
        let willBeViewed: Bool
        if let store = diffStoresBySection[key],
           let rustNext = store.toggleReviewedIfLoaded(scope: .workingTree, path: path) {
            willBeViewed = rustNext
        } else {
            willBeViewed = !set.contains(path)
        }
        if willBeViewed {
            set.insert(path)
            setFileCollapsed(fileID, collapsed: true, thread: thread, sectionID: sectionID)
        } else {
            set.remove(path)
        }
        viewedFileIDsBySection[key] = set
    }

    public func isLargeFileRevealed(_ fileID: String) -> Bool {
        revealedLargeFileIDs.contains(fileID)
    }

    public func revealLargeFile(_ fileID: String) {
        revealedLargeFileIDs.insert(fileID)
    }

    public func reset() {
        selectedSectionIDByThread.removeAll()
        collapsedFileIDsBySection.removeAll()
        viewedFileIDsBySection.removeAll()
        revealedLargeFileIDs.removeAll()
        diffStoresBySection.removeAll()
    }
}

// MARK: - Scoped Review Comment Selection Store (RN `reviewCommentSelection.ts`)

public struct ReviewCommentSelectionScope: Sendable, Equatable, Hashable {
    public let sheetID: Int
    public let thread: GoatThreadRef
    public let sectionID: String
    public let contentKey: String?

    public init(sheetID: Int, thread: GoatThreadRef, sectionID: String, contentKey: String?) {
        self.sheetID = sheetID
        self.thread = thread
        self.sectionID = sectionID
        self.contentKey = contentKey
    }
}

@MainActor
@Observable
public final class ThreadReviewCommentSelectionStore {
    public static let shared = ThreadReviewCommentSelectionStore()

    @ObservationIgnored private var lastSheetID = 0
    private var activeScope: ReviewCommentSelectionScope?
    private var storedTarget: ReviewCommentTarget?
    private var storedPending: PendingReviewCommentRange?

    public init() {}

    public func nextSheetID() -> Int {
        lastSheetID += 1
        return lastSheetID
    }

    public var activeTarget: ReviewCommentTarget? {
        storedTarget
    }

    public func target(in scope: ReviewCommentSelectionScope?) -> ReviewCommentTarget? {
        guard let scope, activeScope == scope else { return nil }
        return storedTarget
    }

    public func pending(in scope: ReviewCommentSelectionScope?) -> PendingReviewCommentRange? {
        guard let scope, activeScope == scope else { return nil }
        return storedPending
    }

    public func setTarget(scope: ReviewCommentSelectionScope, target: ReviewCommentTarget) {
        activeScope = scope
        storedTarget = target
        storedPending = nil
    }

    public func startRange(scope: ReviewCommentSelectionScope, pending: PendingReviewCommentRange) {
        activeScope = scope
        storedTarget = nil
        storedPending = pending
    }

    public func completeRange(scope: ReviewCommentSelectionScope, target: ReviewCommentTarget) {
        let keptPending = (activeScope == scope) ? storedPending : nil
        activeScope = scope
        storedTarget = target
        storedPending = keptPending
    }

    public func clear() {
        activeScope = nil
        storedTarget = nil
        storedPending = nil
    }
}
