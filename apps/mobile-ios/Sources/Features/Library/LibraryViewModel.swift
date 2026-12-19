import Foundation
import Observation

/// Presentation ViewModel for the RN Library tab (`Files | Memory | Artifacts`) and for the device
/// settings opened from the account menu (`safe_generic` notification privacy, appearance,
/// volatile cache clearing, diagnostics / cutover inspection).
@Observable
@MainActor
public final class LibraryViewModel {
    public private(set) var settingsState: LibrarySettingsLoadState = .idle
    public private(set) var cacheClearState: VolatileCacheClearState = .idle
    public private(set) var actionErrorMessage: String?
    public private(set) var filesRootState: LibraryFilesRootState = .idle
    public var isSearchPresented: Bool = false
    public var searchQuery: String = ""
    public var selectedSegment: LibrarySegment = .files

    private var trimmedQuery: String {
        searchQuery.trimmingCharacters(in: .whitespacesAndNewlines)
    }

    /// Loads the workspace root through the existing files client (the same tree `FilesBrowserView` opens).
    public func loadFilesRoot(using client: any GoatCoreClientProtocol, threadID: String?) async {
        filesRootState = .loading
        do {
            let snapshot = try await client.loadFilesSnapshot(threadID: threadID, dirPath: "")
            filesRootState = .loaded(snapshot.visibleEntries.filter { $0.depth == 0 })
        } catch is CancellationError {
            filesRootState = .idle
        } catch {
            filesRootState = .failed(error.localizedDescription)
        }
    }

    public func filteredFileRows() -> [FileTreeEntryItem] {
        guard case .loaded(let entries) = filesRootState else { return [] }
        let query = trimmedQuery
        guard !query.isEmpty else { return entries }
        return entries.filter { $0.name.localizedCaseInsensitiveContains(query) }
    }

    /// RN Files rows: `folder.fill` for folders, `doc.text` for files.
    public static func fileRowSymbol(for entry: FileTreeEntryItem) -> String {
        entry.kind == .directory ? "folder.fill" : "doc.text"
    }

    /// Artifacts segment rows: only the host's artifacts section (never Pull requests, Archive or Notes).
    public func artifactSections(from sections: [LibrarySectionSummary]) -> [LibrarySectionSummary] {
        filteredSections(from: sections).filter { $0.id == "artifacts" }
    }

    public func resolvedMachine(from snapshot: WorkspaceSnapshot?) -> MachineSummary? {
        guard let snapshot else { return nil }
        return snapshot.activeMachine ?? snapshot.machines.first
    }

    public func pathLabel(for snapshot: WorkspaceSnapshot?) -> String {
        let machine = resolvedMachine(from: snapshot)
        let machineLabel = machine?.name ?? "No machine"
        switch selectedSegment {
        case .files:
            let machineThreads = snapshot?.threads.filter { thread in
                guard let machine else { return true }
                return thread.machineID == machine.id || thread.machineName == machine.name
            } ?? []
            let primaryProject = machineThreads.first(where: { !$0.projectName.isEmpty })?.projectName
            let root = primaryProject.map { "~/Developer/\($0)" } ?? "Workspace"
            return "\(root) · \(machineLabel)"
        case .memory:
            return "~/.goat2/memory · \(machineLabel)"
        case .artifacts:
            return "Artifacts · \(machineLabel)"
        }
    }

    public func toggleSearch() {
        if isSearchPresented {
            isSearchPresented = false
            if !searchQuery.isEmpty {
                searchQuery = ""
            }
        } else {
            isSearchPresented = true
        }
    }

    public func filteredSections(from sections: [LibrarySectionSummary]) -> [LibrarySectionSummary] {
        // Shipping RN LibraryTabScreen dropped legacy GOAT 1 Notes in favor of Files | Memory | Artifacts.
        let rnActiveSections = sections.filter { $0.id.lowercased() != "notes" }
        let trimmed = searchQuery.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return rnActiveSections }
        return rnActiveSections.filter {
            $0.title.localizedCaseInsensitiveContains(trimmed)
                || $0.subtitle.localizedCaseInsensitiveContains(trimmed)
        }
    }

    private var privacyWriteGeneration: UInt64 = 0
    private var pendingPrivacyWrite: NotificationPrivacyMode?
    private var isDrainingPrivacyWrites: Bool = false
    private var appearanceWriteGeneration: UInt64 = 0

    public init() {}

    public var settings: LibrarySettingsSnapshot? {
        if case .loaded(let snapshot) = settingsState {
            return snapshot
        }
        return nil
    }

    public var notificationPrivacy: NotificationPrivacyMode {
        settings?.notificationPrivacy ?? .safeGeneric
    }

    public var appearance: AppearancePreference {
        settings?.appearance ?? .system
    }

    public func load(using client: any GoatCoreClientProtocol, identity: GoatAppIdentity) async {
        settingsState = .loading
        actionErrorMessage = nil
        do {
            let loaded = try await client.loadLibrarySettings(identity: identity)
            settingsState = .loaded(loaded)
        } catch {
            settingsState = .failed(error.localizedDescription)
        }
    }

    /// Serializes persistent privacy writes so rapid toggles execute in order without racing the backend.
    public func updateNotificationPrivacy(
        _ mode: NotificationPrivacyMode,
        using client: any GoatCoreClientProtocol
    ) async {
        privacyWriteGeneration &+= 1
        pendingPrivacyWrite = mode
        guard !isDrainingPrivacyWrites else { return }
        isDrainingPrivacyWrites = true
        defer { isDrainingPrivacyWrites = false }

        while let nextMode = pendingPrivacyWrite {
            pendingPrivacyWrite = nil
            let gen = privacyWriteGeneration
            actionErrorMessage = nil
            do {
                let saved = try await client.updateNotificationPrivacy(nextMode)
                if gen == privacyWriteGeneration, case .loaded(let existing) = settingsState {
                    settingsState = .loaded(
                        LibrarySettingsSnapshot(
                            notificationPrivacy: saved,
                            appearance: existing.appearance,
                            storage: existing.storage,
                            diagnostics: existing.diagnostics
                        )
                    )
                }
            } catch {
                if gen == privacyWriteGeneration {
                    actionErrorMessage = error.localizedDescription
                }
            }
        }
    }

    public func updateAppearance(
        _ preference: AppearancePreference,
        using client: any GoatCoreClientProtocol
    ) async -> AppearancePreference? {
        appearanceWriteGeneration &+= 1
        let gen = appearanceWriteGeneration
        actionErrorMessage = nil
        do {
            let saved = try await client.updateAppearancePreference(preference)
            guard gen == appearanceWriteGeneration else { return nil }
            if case .loaded(let existing) = settingsState {
                settingsState = .loaded(
                    LibrarySettingsSnapshot(
                        notificationPrivacy: existing.notificationPrivacy,
                        appearance: saved,
                        storage: existing.storage,
                        diagnostics: existing.diagnostics
                    )
                )
            }
            return saved
        } catch {
            guard gen == appearanceWriteGeneration else { return nil }
            actionErrorMessage = error.localizedDescription
            return nil
        }
    }

    /// Resolves a Pull Request to a diff target ONLY when a single, unique, active (non-archived)
    /// thread in the PR's repository matches an exact whole-token `#number` or `headRef`.
    /// Rejects prefix collisions (`#641` vs `#6419`, `feat/foo` vs `feat/foo-2`) and ambiguous
    /// multi-thread matches so Library never silently opens an unrelated branch diff.
    public static func resolveDiffTarget(
        for prDetail: PrDetailItem,
        in snapshot: WorkspaceSnapshot?
    ) -> LibraryPullRequestDiffResolution {
        let initialFilePath = prDetail.reviewComments
            .compactMap(\.path)
            .first(where: { !$0.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty })

        let threads = snapshot?.threads ?? []
        let repo = prDetail.summary.repo.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let repoBaseName = repo.split(separator: "/").last.map(String.init) ?? repo

        func matchesRepo(_ thread: ThreadSummary) -> Bool {
            let project = thread.projectName.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
            guard !project.isEmpty else { return false }
            return project == repo || project == repoBaseName
        }

        let candidates = threads.filter { thread in
            guard !thread.isArchived, matchesRepo(thread) else { return false }
            let matchesNumber = containsWholePRNumber(prDetail.summary.number, in: thread.title)
                || containsWholePRNumber(prDetail.summary.number, in: thread.previewText)
            let matchesBranch = containsWholeBranchRef(prDetail.summary.headRef, in: thread.title)
                || containsWholeBranchRef(prDetail.summary.headRef, in: thread.previewText)
            return matchesNumber || matchesBranch
        }

        if candidates.count == 1 {
            return .linkedThread(threadID: candidates[0].id, initialFilePath: initialFilePath)
        }

        let externalURL = prDetail.url.flatMap { raw -> URL? in
            guard let url = URL(string: raw),
                  let scheme = url.scheme?.lowercased(),
                  scheme == "https" || scheme == "http" else {
                return nil
            }
            return url
        }
        return .unavailable(
            message: "Diff for PR #\(prDetail.summary.number) (\(prDetail.summary.headRef)) is unavailable here because no unique active thread is linked to this branch.",
            externalURL: externalURL
        )
    }

    private static func containsWholePRNumber(_ number: UInt64, in text: String) -> Bool {
        let token = "#\(number)"
        var searchRange = text.startIndex..<text.endIndex
        while let range = text.range(of: token, options: [], range: searchRange) {
            let validBefore: Bool = {
                guard range.lowerBound > text.startIndex else { return true }
                let prev = text[text.index(before: range.lowerBound)]
                return !prev.isLetter && !prev.isNumber && prev != "_"
            }()
            let validAfter: Bool = {
                guard range.upperBound < text.endIndex else { return true }
                let next = text[range.upperBound]
                return !next.isLetter && !next.isNumber && next != "_"
            }()
            if validBefore && validAfter {
                return true
            }
            searchRange = range.upperBound..<text.endIndex
        }
        return false
    }

    private static func containsWholeBranchRef(_ headRef: String, in text: String) -> Bool {
        let trimmed = headRef.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return false }
        func isBranchTokenCharacter(_ ch: Character) -> Bool {
            ch.isLetter || ch.isNumber || ch == "/" || ch == "-" || ch == "_" || ch == "."
        }
        var searchRange = text.startIndex..<text.endIndex
        while let range = text.range(of: trimmed, options: [.caseInsensitive], range: searchRange) {
            let validBefore: Bool = {
                guard range.lowerBound > text.startIndex else { return true }
                return !isBranchTokenCharacter(text[text.index(before: range.lowerBound)])
            }()
            let validAfter: Bool = {
                guard range.upperBound < text.endIndex else { return true }
                return !isBranchTokenCharacter(text[range.upperBound])
            }()
            if validBefore && validAfter {
                return true
            }
            searchRange = range.upperBound..<text.endIndex
        }
        return false
    }

    public func clearVolatileCache(using client: any GoatCoreClientProtocol) async {
        guard cacheClearState != .clearing else { return }
        cacheClearState = .clearing
        actionErrorMessage = nil
        do {
            let updatedStorage = try await client.clearVolatileCache()
            if case .loaded(let existing) = settingsState {
                settingsState = .loaded(
                    LibrarySettingsSnapshot(
                        notificationPrivacy: existing.notificationPrivacy,
                        appearance: existing.appearance,
                        storage: updatedStorage,
                        diagnostics: existing.diagnostics
                    )
                )
            }
            cacheClearState = .cleared(preservedDurableCount: updatedStorage.durableMetadataCount)
        } catch {
            cacheClearState = .failed(error.localizedDescription)
            actionErrorMessage = error.localizedDescription
        }
    }
}
