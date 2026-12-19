import Foundation
import Observation

@Observable
@MainActor
public final class DiffViewerViewModel {
    private struct QueuedReviewToggle {
        let path: String
        let scope: DiffScope
        let continuation: CheckedContinuation<Void, Never>
    }

    public let threadID: String?
    public let client: any GoatCoreClientProtocol

    public var selectedScope: DiffScope = .workingTree
    public var searchQuery: String = ""
    public var reviewFilter: DiffReviewFilter = .all
    public var selectedFilePath: String?
    public var collapsedHunkIDs: Set<String> = []
    public private(set) var snapshotState: DiffViewerLoadState = .idle
    public private(set) var fileState: DiffFileLoadState = .idle
    public private(set) var reviewComments: [PrReviewCommentItem] = []
    public private(set) var commentsWarningMessage: String?
    public private(set) var actionBannerMessage: String?
    public private(set) var lastCopiedText: String?

    private var snapshotGeneration: UInt64 = 0
    private var fileGeneration: UInt64 = 0
    private var pendingReviewToggles: [QueuedReviewToggle] = []
    private var isDrainingReviewToggles: Bool = false

    internal var pendingReviewToggleCount: Int { pendingReviewToggles.count }

    public init(
        threadID: String? = nil,
        initialScope: DiffScope = .workingTree,
        initialFilePath: String? = nil,
        client: any GoatCoreClientProtocol
    ) {
        self.threadID = threadID
        self.selectedScope = initialScope
        self.selectedFilePath = initialFilePath
        self.client = client
    }

    public var snapshot: DiffSnapshot? {
        if case .loaded(let snap) = snapshotState { return snap }
        return nil
    }

    public var selectedFileDetail: DiffFileDetail? {
        if case .loaded(let detail) = fileState { return detail }
        return nil
    }

    public var filteredFiles: [DiffFileSummaryItem] {
        guard let files = snapshot?.files else { return [] }
        let needle = searchQuery.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        return files.filter { file in
            switch reviewFilter {
            case .all: break
            case .unreviewed: if file.reviewed { return false }
            case .reviewed: if !file.reviewed { return false }
            }
            guard !needle.isEmpty else { return true }
            return file.path.lowercased().contains(needle)
                || (file.oldPath?.lowercased().contains(needle) ?? false)
                || file.syntaxHint.lowercased().contains(needle)
        }
    }

    public var areAllHunksCollapsed: Bool {
        guard let hunks = selectedFileDetail?.hunks, !hunks.isEmpty else { return false }
        return hunks.allSatisfy { collapsedHunkIDs.contains($0.id) }
    }

    public func load() async {
        snapshotGeneration &+= 1
        let gen = snapshotGeneration
        let targetScope = selectedScope
        snapshotState = .loading
        actionBannerMessage = nil
        commentsWarningMessage = nil
        do {
            let next = try await client.loadDiffSnapshot(threadID: threadID, scope: targetScope)
            guard gen == snapshotGeneration, selectedScope == targetScope else { return }
            snapshotState = .loaded(next)
            if let existing = selectedFilePath, next.files.contains(where: { $0.path == existing }) {
                await loadFile(path: existing)
            } else if let first = next.files.first {
                await loadFile(path: first.path)
            } else {
                fileGeneration &+= 1
                selectedFilePath = nil
                fileState = .idle
                reviewComments = []
                commentsWarningMessage = nil
            }
        } catch {
            guard gen == snapshotGeneration, selectedScope == targetScope else { return }
            fileGeneration &+= 1
            snapshotState = .failed(error.localizedDescription)
            fileState = .idle
            reviewComments = []
            commentsWarningMessage = nil
        }
    }

    public func selectScope(_ scope: DiffScope) async {
        guard selectedScope != scope || snapshot == nil else { return }
        selectedScope = scope
        fileGeneration &+= 1
        selectedFilePath = nil
        collapsedHunkIDs = []
        reviewComments = []
        commentsWarningMessage = nil
        await load()
    }

    public func loadFile(path: String) async {
        fileGeneration &+= 1
        let gen = fileGeneration
        let targetScope = selectedScope
        selectedFilePath = path
        collapsedHunkIDs = []
        fileState = .loading
        reviewComments = []
        commentsWarningMessage = nil

        let detail: DiffFileDetail
        do {
            detail = try await client.loadDiffFile(threadID: threadID, scope: targetScope, path: path)
            guard gen == fileGeneration, selectedScope == targetScope else { return }
            fileState = .loaded(detail)
        } catch {
            guard gen == fileGeneration, selectedScope == targetScope else { return }
            fileState = .failed(error.localizedDescription)
            reviewComments = []
            return
        }

        // Isolate review-comment fetches so a comment service error never breaks the loaded file diff.
        do {
            let comments = try await client.loadDiffReviewComments(threadID: threadID, path: path)
            guard gen == fileGeneration, selectedScope == targetScope else { return }
            reviewComments = comments
            commentsWarningMessage = nil
        } catch {
            guard gen == fileGeneration, selectedScope == targetScope else { return }
            reviewComments = []
            commentsWarningMessage = "Review comments unavailable: \(error.localizedDescription)"
        }
    }

    public func toggleReviewed(path: String) async {
        let targetScope = selectedScope
        if isDrainingReviewToggles {
            await withCheckedContinuation { (continuation: CheckedContinuation<Void, Never>) in
                pendingReviewToggles.append(
                    QueuedReviewToggle(
                        path: path,
                        scope: targetScope,
                        continuation: continuation
                    )
                )
            }
            return
        }

        isDrainingReviewToggles = true
        defer { isDrainingReviewToggles = false }

        await performSingleReviewToggle(path: path, scope: targetScope)

        while !pendingReviewToggles.isEmpty {
            let next = pendingReviewToggles.removeFirst()
            await performSingleReviewToggle(
                path: next.path,
                scope: next.scope
            )
            next.continuation.resume()
        }
    }

    private func performSingleReviewToggle(path: String, scope targetScope: DiffScope) async {
        if selectedScope == targetScope {
            actionBannerMessage = nil
        }

        // Always execute an already-accepted review toggle in its captured scope;
        // guard only UI publication when the user switches to a different scope.
        let reviewed: Bool
        do {
            reviewed = try await client.toggleDiffFileReviewed(threadID: threadID, scope: targetScope, path: path)
        } catch {
            if selectedScope == targetScope {
                actionBannerMessage = error.localizedDescription
            }
            return
        }

        guard selectedScope == targetScope else { return }

        snapshotGeneration &+= 1
        let gen = snapshotGeneration
        do {
            let updatedSnapshot = try await client.loadDiffSnapshot(threadID: threadID, scope: targetScope)
            guard gen == snapshotGeneration, selectedScope == targetScope else { return }
            snapshotState = .loaded(updatedSnapshot)
        } catch {
            guard gen == snapshotGeneration, selectedScope == targetScope else { return }
            if case .loading = snapshotState {
                snapshotState = .failed(error.localizedDescription)
            }
            actionBannerMessage = error.localizedDescription
            return
        }

        if let currentPath = selectedFilePath {
            // Mint a fresh fileGeneration so any earlier in-flight loadFile cannot overwrite post-toggle detail.
            fileGeneration &+= 1
            let fileGen = fileGeneration
            do {
                let updatedFile = try await client.loadDiffFile(threadID: threadID, scope: targetScope, path: currentPath)
                guard fileGen == fileGeneration,
                      selectedScope == targetScope,
                      selectedFilePath == currentPath else { return }
                fileState = .loaded(updatedFile)
            } catch {
                guard fileGen == fileGeneration,
                      selectedScope == targetScope,
                      selectedFilePath == currentPath else { return }
                if case .loading = fileState {
                    fileState = .failed(error.localizedDescription)
                }
                actionBannerMessage = error.localizedDescription
                return
            }

            do {
                let comments = try await client.loadDiffReviewComments(threadID: threadID, path: currentPath)
                guard fileGen == fileGeneration,
                      selectedScope == targetScope,
                      selectedFilePath == currentPath else { return }
                reviewComments = comments
                commentsWarningMessage = nil
            } catch {
                guard fileGen == fileGeneration,
                      selectedScope == targetScope,
                      selectedFilePath == currentPath else { return }
                commentsWarningMessage = "Review comments unavailable: \(error.localizedDescription)"
            }
        }

        if selectedScope == targetScope {
            actionBannerMessage = reviewed ? "Marked \(shortFileName(path)) reviewed." : "Marked \(shortFileName(path)) unreviewed."
        }
    }

    public func toggleHunkExpanded(_ hunkID: String) {
        if collapsedHunkIDs.contains(hunkID) {
            collapsedHunkIDs.remove(hunkID)
        } else {
            collapsedHunkIDs.insert(hunkID)
        }
    }

    public func setAllHunksExpanded(_ expanded: Bool) {
        guard let hunks = selectedFileDetail?.hunks else { return }
        if expanded {
            collapsedHunkIDs = []
        } else {
            collapsedHunkIDs = Set(hunks.map(\.id))
        }
    }

    public func copySelectedFileDiff() -> String? {
        guard let detail = selectedFileDetail else { return nil }
        let formatted = DiffClipboardFormatter.formatFile(detail)
        lastCopiedText = formatted
        actionBannerMessage = "Copied diff for \(shortFileName(detail.summary.path))."
        return formatted
    }

    public func copyHunk(_ hunk: DiffHunkItem) -> String {
        let formatted = DiffClipboardFormatter.formatHunk(hunk)
        lastCopiedText = formatted
        actionBannerMessage = "Copied hunk \(hunk.oldStart)→\(hunk.newStart)."
        return formatted
    }

    public func comments(for hunk: DiffHunkItem) -> [PrReviewCommentItem] {
        return reviewComments.filter { comment in
            guard let line = comment.line else { return false }
            let matchesNew = hunk.newCount > 0 && (hunk.newStart...(hunk.newStart + hunk.newCount - 1)).contains(line)
            let matchesOld = hunk.oldCount > 0 && (hunk.oldStart...(hunk.oldStart + hunk.oldCount - 1)).contains(line)
            return matchesNew || matchesOld
        }
    }

    public func resetFilters() {
        searchQuery = ""
        reviewFilter = .all
    }

    private func shortFileName(_ path: String) -> String {
        path.split(separator: "/").last.map(String.init) ?? path
    }
}
