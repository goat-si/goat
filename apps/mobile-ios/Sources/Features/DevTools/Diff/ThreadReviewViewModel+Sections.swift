import Foundation

/// Branch, turn and file reads of the review, beside the uncommitted and staged ones.
extension ThreadReviewViewModel {
    private var diffClient: (any GoatThreadReviewDiffClientProtocol)? { client as? any GoatThreadReviewDiffClientProtocol }

    // MARK: - Which section is open

    /// A feed card may know its turn only by run ("run:<runID>"): the host's checkpoint item has no turn number.
    var selectedRunID: String? {
        guard let storedSectionID, storedSectionID.hasPrefix("run:") else { return nil }
        let runID = storedSectionID.dropFirst("run:".count).trimmingCharacters(in: .whitespacesAndNewlines)
        return runID.isEmpty ? nil : runID
    }

    var namedSectionID: String? {
        guard let selectedRunID else { return storedSectionID }
        return sections.first { $0.kind == .turn && $0.runID == selectedRunID }?.id
    }

    /// The asked turn stays open and says why it has no diff. Another section in its place would pass for that turn.
    private func unavailableTurn(in ready: [ThreadReviewSectionPayload]) -> ThreadReviewSectionPayload? {
        let asked: (id: String, turn: ThreadReviewTurnRef?)
        if let selectedRunID {
            guard !ready.contains(where: { $0.kind == .turn && $0.runID == selectedRunID }) else { return nil }
            asked = ("run:\(selectedRunID)", pendingTurns.first { $0.runID == selectedRunID })
        } else if let storedSectionID, storedSectionID.hasPrefix("turn:"), !ready.contains(where: { $0.id == storedSectionID }),
                  let turn = pendingTurns.first(where: { ThreadReviewSectionPayload.turnID($0.turn) == storedSectionID }) {
            asked = (storedSectionID, turn)
        } else {
            return nil
        }
        let isRunning = asked.turn.map { $0.status == "running" || $0.status == "pending" } ?? false
        return ThreadReviewSectionPayload(
            id: asked.turn.map { ThreadReviewSectionPayload.turnID($0.turn) } ?? asked.id, kind: .turn,
            title: ThreadReviewSectionL10n.turn(asked.turn?.turn), runID: asked.turn?.runID ?? selectedRunID,
            unavailableReason: isRunning ? ThreadReviewSectionL10n.turnStillRunning() : ThreadReviewSectionL10n.noCheckpoint()
        )
    }

    public var isSelectedSectionLoading: Bool {
        guard let section = selectedSection, section.diff == nil, section.unavailableReason == nil,
              sectionErrors[section.id] == nil else { return false }
        return section.runID != nil || section.isCommit || loadingSectionIDs.contains(section.id)
    }

    /// Why the open section shows no diff, when nothing is being read.
    public var selectedSectionProblem: String? {
        guard let section = selectedSection, section.diff == nil else { return nil }
        return section.unavailableReason ?? sectionErrors[section.id]
    }

    // MARK: - Putting the sections together

    func compose(
        _ snapshot: ThreadReviewSnapshot, branch: ThreadReviewSectionPayload?, staged: ThreadReviewSectionPayload?
    ) -> [ThreadReviewSectionPayload] {
        var next = snapshot.sections.map(keepingWhatWasRead)
        if let unavailable = unavailableTurn(in: next) { next.append(unavailable) }
        if let branch, !next.contains(where: { $0.kind == .branchRange }) { next.append(branch) }
        if let staged { next.append(staged) }
        if let commit = openCommitSection { next.append(commit) }
        return next
    }

    /// A turn that ended never changes, and pages read after the first one stay while their diff is the same.
    private func keepingWhatWasRead(_ section: ThreadReviewSectionPayload) -> ThreadReviewSectionPayload {
        guard let old = sections.first(where: { $0.id == section.id }), old.runID == section.runID, let read = old.diff else { return section }
        if section.kind == .turn, section.diff == nil { return old }
        let isSameDiff = old.baseRef == section.baseRef && old.headRef == section.headRef && old.files == section.files
        return isSameDiff && section.loadedPaths != nil && read.hasPrefix(section.diff ?? "") ? old : section
    }

    var shownBranch: ThreadReviewSectionPayload? {
        sections.first { $0.id == ThreadReviewSectionPayload.changesID && ($0.diff != nil || !hasReadBranch) }
    }

    /// Changes is the default section, so its place is held while it is read for the first time.
    func branchWhileReading(_ snapshot: ThreadReviewSnapshot) -> ThreadReviewSectionPayload? {
        if let shownBranch { return shownBranch }
        guard !hasReadBranch, diffClient != nil, !snapshot.sections.contains(where: { $0.kind == .branchRange }) else { return nil }
        loadingSectionIDs.insert(ThreadReviewSectionPayload.changesID)
        return ThreadReviewSectionPayload(
            id: ThreadReviewSectionPayload.changesID, kind: .branchRange, title: ThreadReviewSectionL10n.changes()
        )
    }

    /// Reads the branch diff and shows it. False when a later read of the review took over.
    func showBranch(_ snapshot: ThreadReviewSnapshot, isCurrent: () -> Bool) async -> Bool {
        guard let diffClient, !snapshot.sections.contains(where: { $0.kind == .branchRange }) else { return true }
        let id = ThreadReviewSectionPayload.changesID
        loadingSectionIDs.insert(id)
        defer { loadingSectionIDs.remove(id) }
        var branch = shownBranch.flatMap { $0.diff == nil ? nil : $0 }
        do {
            branch = try await diffClient.loadBranchReviewSection(thread: thread).map(keepingWhatWasRead)
            guard !Task.isCancelled, isCurrent() else { return false }
            branchErrorMessage = nil
        } catch {
            guard !Task.isCancelled, !(error is CancellationError), isCurrent() else { return false }
            branchErrorMessage = "\(ThreadReviewSectionL10n.branchUnavailable()): \(error.localizedDescription)"
            if storedSectionID == id || branch != nil { reportSectionError(branchErrorMessage) }
        }
        hasReadBranch = true
        showSections(compose(snapshot, branch: branch, staged: stagedSection))
        return true
    }

    // MARK: - Turns

    /// Reads the open turn's diff. Its last diff stays on screen while it is read again.
    func loadSelectedTurn(again: Bool = false) async {
        guard let diffClient, let section = selectedSection, section.unavailableReason == nil,
              let runID = section.runID, let turn = section.turnNumber, again || section.diff == nil,
              !loadingSectionIDs.contains(section.id) else { return }
        let id = section.id
        loadingSectionIDs.insert(id)
        sectionErrors[id] = nil
        defer { loadingSectionIDs.remove(id) }
        do {
            let loaded = try await diffClient.loadTurnReviewSection(thread: thread, runID: runID, turn: turn)
            replaceSection(with: loaded)
        } catch is CancellationError {
            return
        } catch {
            guard !Task.isCancelled, let current = sections.first(where: { $0.id == id && $0.runID == runID }) else { return }
            sectionErrors[id] = error.localizedDescription
            if current.diff != nil, selectedSectionID == id { reportSectionError(error.localizedDescription) }
        }
    }

    // MARK: - Files past the first page

    func replaceSection(with loaded: ThreadReviewSectionPayload) {
        guard let index = sections.firstIndex(where: { $0.id == loaded.id && $0.runID == loaded.runID }) else { return }
        let next = keepingWhatWasRead(loaded)
        guard next != sections[index] else { return }
        sections[index] = next
        contentChanged(next.id)
        contextModel.reset()
        syncDiff(next)
    }

    func isLoadingPatch(of file: ReviewRenderableFile) -> Bool {
        selectedSectionID.flatMap { loadingFilePaths[$0]?.contains(file.path) } ?? false
    }

    func patchError(of file: ReviewRenderableFile) -> String? {
        selectedSectionID.flatMap { fileErrors[$0]?[file.path] }
    }

    /// Reads the tapped file with the unread files around it, one request per page of the host's list.
    func loadPatch(of file: ReviewRenderableFile) async {
        guard let section = selectedSection, let files = section.files, section.loadedPaths != nil,
              let index = files.firstIndex(where: { $0.path == file.path }) else { return }
        let size = ThreadReviewSectionPayload.filePageSize
        let start = index / size * size
        let page = files[start..<min(start + size, files.count)].filter { isUnread($0.path, in: section) }
        guard page.contains(where: { $0.path == file.path }) else { return }
        await loadPatches(page, tapped: files[index], section: section)
    }

    private func isUnread(_ path: String, in section: ThreadReviewSectionPayload) -> Bool {
        section.loadedPaths?.contains(path) == false && !section.oversizedPaths.contains(path)
            && loadingFilePaths[section.id]?.contains(path) != true
    }

    private func loadPatches(
        _ asked: [ThreadReviewFileStat], tapped: ThreadReviewFileStat, section: ThreadReviewSectionPayload
    ) async {
        guard let diffClient else { return }
        let id = section.id
        let generation = sectionGenerations[id, default: 0]
        let paths = Set(asked.map(\.path))
        loadingFilePaths[id, default: []].formUnion(paths)
        fileErrors[id]?[tapped.path] = nil
        let answer: Result<ThreadReviewPatchPage, any Error>
        do {
            answer = .success(try await diffClient.loadReviewFilePatch(thread: thread, section: section, files: asked))
        } catch {
            answer = .failure(error)
        }
        // New content cleared the marks of the old one, and this answer belongs to the old one.
        guard sectionGenerations[id, default: 0] == generation, let index = sections.firstIndex(where: { $0.id == id }) else { return }
        loadingFilePaths[id]?.subtract(paths)
        switch answer {
        case .failure(let error):
            if !(error is CancellationError) { fileErrors[id, default: [:]][tapped.path] = error.localizedDescription }
        case .success(let page):
            let selectedPath = visibleFiles.first { $0.id == selectedFileID }?.path
            let collapsed = visibleFiles.filter { paths.contains($0.path) && !isFileExpanded($0.id) }.map(\.path)
            sections[index].append(page, asked: asked)
            syncDiff(sections[index])
            moveFileState(sectionID: id, selectedPath: selectedPath, collapsed: Set(collapsed))
            // A huge file early in the page can use up the whole answer, so the tapped one is asked for alone.
            if page.isCut, asked.count > 1, !page.completePaths.contains(tapped.path) {
                await loadPatches([tapped], tapped: tapped, section: sections[index])
            }
        }
    }

    /// A file gets its real id with its patch. What the person chose for it moves along.
    private func moveFileState(sectionID: String, selectedPath: String?, collapsed: Set<String>) {
        guard selectedSectionID == sectionID else { return }
        for file in parsedDiff.files {
            if file.path == selectedPath { selectedFileID = file.id }
            if collapsed.contains(file.path) {
                selectionStore.setFileCollapsed(file.id, collapsed: true, thread: thread, sectionID: sectionID)
            }
        }
    }

    // MARK: - Content bookkeeping

    func contentChanged(_ sectionID: String) {
        sectionGenerations[sectionID, default: 0] += 1
        loadingFilePaths[sectionID] = nil
        fileErrors[sectionID] = nil
    }

    /// Stays the same while pages are added, so a line selection survives them.
    func contentKey(of section: ThreadReviewSectionPayload) -> String {
        "\(section.baseRef ?? "")..\(section.headRef ?? "")#\(sectionGenerations[section.id, default: 0])"
    }

    func syncDiff(_ section: ThreadReviewSectionPayload) {
        // A section that was not read yet says nothing about its files, so what was marked viewed stays.
        guard section.diff != nil else { return }
        let unloaded = section.loadedPaths.map { loaded in Set((section.files ?? []).map(\.path)).subtracting(loaded) } ?? []
        selectionStore.syncDiff(section.diff, thread: thread, sectionID: section.id, unloadedPaths: unloaded)
    }

    // MARK: - Saved comments

    func reloadSavedComments() {
        savedComments = ThreadReviewSavedComments.load(for: thread)
    }

    func draftChanged(key: String?) {
        guard key == nil || key == ThreadReviewSavedComments.draftKey(for: thread) else { return }
        reloadSavedComments()
        pendingReviewCommentCount = savedComments.count
    }

    func savedComments(in file: ReviewRenderableFile) -> ThreadReviewSavedComments.Placement {
        guard let id = selectedSectionID else { return .init() }
        return ThreadReviewSavedComments.place(savedComments.filter { $0.sectionID == id }, in: file)
    }
}
