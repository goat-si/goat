import Foundation
import Observation

// MARK: - Review Section & File Collapse Store

@MainActor
@Observable
public final class ThreadReviewSelectionStore {
    public static let shared = ThreadReviewSelectionStore()
    public static let defaultChangesSectionID = "git:branch-range"

    public private(set) var selectedSectionIDByThread: [GoatThreadRef: String] = [:]
    public private(set) var collapsedFileIDsBySection: [String: Set<String>] = [:]
    public private(set) var revealedLargeFileIDs: Set<String> = []

    public init() {}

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

    public func isFileCollapsed(_ fileID: String, sectionID: String) -> Bool {
        collapsedFileIDsBySection[sectionID]?.contains(fileID) == true
    }

    public func setFileCollapsed(_ fileID: String, collapsed: Bool, sectionID: String) {
        var set = collapsedFileIDsBySection[sectionID] ?? []
        if collapsed {
            set.insert(fileID)
        } else {
            set.remove(fileID)
        }
        collapsedFileIDsBySection[sectionID] = set
    }

    public func toggleFileCollapsed(_ fileID: String, sectionID: String) {
        let collapsed = isFileCollapsed(fileID, sectionID: sectionID)
        setFileCollapsed(fileID, collapsed: !collapsed, sectionID: sectionID)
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
        revealedLargeFileIDs.removeAll()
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
