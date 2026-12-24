import Foundation
import UniformTypeIdentifiers

extension NewTaskDraftViewModel {
    /// True when the draft targets the "No project" scratch location (`NewTaskDraftScreen.tsx:1036`).
    public var isScratchDraft: Bool {
        project?.isScratch == true || record?.projectId == newTaskNoProjectStartLocationID
    }

    /// True when workspace mode & branch controls are offered (`new-task-flow-provider.tsx:315`).
    public var canChooseWorkspace: Bool {
        !isScratchDraft
    }

    /// Active workspace path for the draft header Files action (RN `flow.workspaceCwd`, `DraftThreadHeader.tsx:40-47`).
    public var workspaceCwd: String? {
        guard let project else { return nil }
        let raw = (workspace.worktreePath ?? project.workspaceRoot).trimmingCharacters(in: .whitespacesAndNewlines)
        return raw.isEmpty ? nil : raw
    }

    /// True when the draft header offers the Files button (`DraftThreadHeader.tsx:40-47,76`).
    public var canOpenFiles: Bool {
        workspaceCwd != nil
    }

    /// True before the first projects/models context finishes loading (`NewTaskDraftScreen.tsx:991-993`):
    /// holds the canvas instead of flashing `noModelStateView`.
    public var isWaitingForInitialContext: Bool {
        flow.context == nil && flow.isLoadingContext
    }

    /// Display label for the target machine (`NewTaskDraftScreen.tsx:725-728`).
    public var resolvedMachineLabel: String {
        environment?.label ?? fleetTarget?.machineLabel ?? GoatL10n.sourceText("Environment")
    }

    /// Display label for the selected project or "No project" when scratch.
    public var resolvedProjectLabel: String {
        if isScratchDraft {
            return GoatL10n.sourceText("No project")
        }
        return project?.title ?? GoatL10n.sourceText("No project")
    }

    /// True when the draft text contains a newline (expands the floating capsule into 2-row mode).
    var isMultilineDraft: Bool {
        text.contains("\n")
    }

    /// Toggles between Local and New worktree modes when the project is a Git repository.
    public func toggleWorkspaceMode() {
        guard !isInteractionLocked, project?.isGitRepository == true else { return }
        let current = workspace
        switch current.mode {
        case .local:
            workspace = NewTaskWorkspaceSelection(
                mode: .worktree,
                branch: current.branch,
                worktreePath: nil,
                startFromOrigin: flow.startsNewWorktreesFromRemote(record?.environmentId)
            )
        case .worktree:
            workspace = NewTaskWorkspaceSelection(
                mode: .local,
                branch: current.branch,
                worktreePath: current.branch?.worktreePath,
                startFromOrigin: false
            )
        }
    }

    /// Resolves the initial current/default branch when entering a connected Git project draft without a branch yet.
    public func loadInitialBranchIfNeeded() async {
        guard let project,
              project.isGitRepository,
              isEnvironmentConnected,
              workspace.branch == nil
        else { return }
        let mode = workspace.mode
        do {
            let page = try await flow.client.loadNewTaskBranches(
                environmentId: project.environmentId,
                cwd: project.workspaceRoot,
                query: "",
                refKind: mode == .worktree ? .all : .local,
                cursor: nil,
                refresh: false
            )
            // The project, its default or the mode may have changed while the host answered; the screen then asks again.
            guard !Task.isCancelled, let current = record, current.workspace.branch == nil, current.workspace.mode == mode,
                  current.environmentId == project.environmentId, current.projectId == project.id else { return }
            let picked: NewTaskBranchRef?
            switch mode {
            case .local:
                picked = page.refs.first(where: { !$0.isRemote && $0.current })
                    ?? page.refs.first(where: { !$0.isRemote && $0.isDefault })
            case .worktree:
                picked = page.refs.first(where: { $0.isDefault })
                    ?? page.refs.first(where: { !$0.isRemote && $0.current })
            }
            guard let picked else { return }
            let resolvedWorktreePath: String?
            if mode == .local, let path = picked.worktreePath, !path.isEmpty, path != project.workspaceRoot {
                resolvedWorktreePath = path
            } else {
                resolvedWorktreePath = nil
            }
            flow.store.update(draftId, keepsProjectDefault: true) { record in
                record.workspace.branch = picked
                record.workspace.worktreePath = resolvedWorktreePath
            }
            storeRevision &+= 1
        } catch {
            // Silent fallback: branch control shows "Choose branch" so the user can open the picker.
        }
    }

    /// Copies user-picked files into a temporary folder off the main actor and feeds `addAttachment`.
    public func importPickedFileURLs(_ urls: [URL]) {
        guard !urls.isEmpty else { return }
        let scopedInputs = urls.map { url in
            DraftScopedURL(url: url, didStartScope: url.startAccessingSecurityScopedResource())
        }
        flow.addPastedImages(draftId: draftId) { [weak self] in
            let outcome = await Task.detached(priority: .userInitiated) {
                Self.stagePickedFiles(scopedInputs)
            }.value
            // A draft discarded meanwhile stays gone.
            guard let self, self.flow.store.record(self.draftId) != nil else { return }
            for item in outcome.items {
                self.addAttachment(item)
            }
            if let errorMessage = outcome.lastError {
                self.alert = NewTaskDraftAlert(
                    title: GoatL10n.sourceText("Could not attach file"),
                    message: errorMessage
                )
            }
        }
    }

    /// Writes picked photo/camera bytes to a temporary file and feeds `addAttachment`.
    public func importPickedData(_ data: Data, fileExtension: String) {
        let ext = fileExtension.isEmpty ? "jpg" : fileExtension
        let fileID = makeID()
        flow.addPastedImages(draftId: draftId) { [weak self] in
            let result = await Task.detached(priority: .userInitiated) { () -> Result<ComposerAttachmentItem, any Error> in
                let dir = FileManager.default.temporaryDirectory
                    .appendingPathComponent("goat-newtask-picks", isDirectory: true)
                do {
                    try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
                    let picked = try ComposerImageFit.sendable(
                        data, name: "photo-\(fileID.prefix(8)).\(ext)",
                        mimeType: UTType(filenameExtension: ext)?.preferredMIMEType ?? "image/jpeg"
                    )
                    let url = dir.appendingPathComponent("\(fileID)-\(picked.name)")
                    try picked.data.write(to: url, options: .atomic)
                    let item = ComposerAttachmentItem(
                        id: "att-\(fileID)",
                        fileName: picked.name,
                        mimeType: picked.mimeType,
                        sizeLabel: StorageCacheBreakdown.formatBytes(Int64(picked.data.count)),
                        localURI: url.absoluteString
                    )
                    return .success(item)
                } catch {
                    return .failure(error)
                }
            }.value
            guard let self, self.flow.store.record(self.draftId) != nil else { return }
            switch result {
            case .success(let item):
                self.addAttachment(item)
            case .failure(let error):
                self.alert = NewTaskDraftAlert(
                    title: GoatL10n.sourceText("Could not attach file"),
                    message: error.localizedDescription
                )
            }
        }
    }

    private struct DraftScopedURL: Sendable {
        let url: URL
        let didStartScope: Bool
    }

    private struct DraftPickOutcome: Sendable {
        let items: [ComposerAttachmentItem]
        let lastError: String?
    }

    private nonisolated static func stagePickedFiles(_ inputs: [DraftScopedURL]) -> DraftPickOutcome {
        defer {
            for input in inputs where input.didStartScope {
                input.url.stopAccessingSecurityScopedResource()
            }
        }
        let fm = FileManager.default
        let dir = fm.temporaryDirectory.appendingPathComponent("goat-newtask-picks", isDirectory: true)
        do {
            try fm.createDirectory(at: dir, withIntermediateDirectories: true)
        } catch {
            return DraftPickOutcome(items: [], lastError: error.localizedDescription)
        }

        var items: [ComposerAttachmentItem] = []
        var lastError: String?
        for input in inputs {
            let url = input.url
            guard url.isFileURL else {
                lastError = GoatL10n.sourceText("Only local files can be attached.")
                continue
            }
            guard fm.fileExists(atPath: url.path), fm.isReadableFile(atPath: url.path) else {
                lastError = GoatL10n.sourceText("Selected file '\(url.lastPathComponent)' could not be read.")
                continue
            }
            do {
                let values = try url.resourceValues(forKeys: [.isRegularFileKey, .contentTypeKey, .fileSizeKey])
                guard values.isRegularFile == true else {
                    lastError = GoatL10n.sourceText("Folders cannot be attached directly.")
                    continue
                }
                var sanitized = url.lastPathComponent.replacingOccurrences(of: "/", with: "_")
                var mimeType = values.contentType?.preferredMIMEType ?? "application/octet-stream"
                let resized = try ComposerImageFit.resizedIfTooLarge(url, name: sanitized, mimeType: mimeType)
                if let resized { (sanitized, mimeType) = (resized.name, resized.mimeType) }
                let uniqueID = UUID().uuidString.lowercased()
                let destination = dir.appendingPathComponent("\(uniqueID.prefix(8))-\(sanitized)")
                if let resized { try resized.data.write(to: destination, options: .atomic) } else { try fm.copyItem(at: url, to: destination) }
                let sizeBytes: Int64
                if let resized {
                    sizeBytes = Int64(resized.data.count)
                } else if let size = values.fileSize {
                    sizeBytes = Int64(size)
                } else if let attrs = try? fm.attributesOfItem(atPath: destination.path),
                          let num = attrs[.size] as? NSNumber {
                    sizeBytes = num.int64Value
                } else {
                    sizeBytes = 0
                }
                items.append(
                    ComposerAttachmentItem(
                        id: "att-\(uniqueID)",
                        fileName: sanitized,
                        mimeType: mimeType,
                        sizeLabel: StorageCacheBreakdown.formatBytes(sizeBytes),
                        localURI: destination.absoluteString
                    )
                )
            } catch {
                lastError = error.localizedDescription
            }
        }
        return DraftPickOutcome(items: items, lastError: lastError)
    }
}
