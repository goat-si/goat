import Foundation

/// Browser scope switching, project/import wiring, detail presentation, and live change handling
/// for SettingsMemoryLegacyViewModel.
/// RN truth: origin/goat2 apps/mobile/src/features/settings/SettingsMemoryRouteScreen.tsx:650-1221.
extension SettingsMemoryLegacyViewModel {
    /// SettingsMemoryRouteScreen.tsx:679-722
    public func chooseScope(_ selection: ScopeSelection) async {
        guard let spaceID = memorySpaceID else { return }
        scopeGeneration += 1
        let attempt = scopeGeneration
        importSettings?.invalidateSelection()
        browsing = true
        scopeSelection = selection
        scopeError = nil
        selectedMemoryID = nil
        detail = nil
        cursor = nil
        page = nil
        loadedPageKey = nil
        pageError = nil
        pageRequestGeneration += 1

        let targetProjectRef: GoatCoreLegacyMemoryProjectRef?
        switch selection {
        case .user:
            targetProjectRef = nil
            browseScope = .user
        case .thread:
            targetProjectRef = paramProjectRef
            if targetProjectRef == nil {
                browseScope = SettingsMemoryLegacyPresentation.scopeForSelection(
                    kind: "thread", projectKey: nil, thread: paramThreadRef
                )
            } else {
                browseScope = nil
            }
        case .project(let projectID):
            targetProjectRef = GoatCoreLegacyMemoryProjectRef(environmentId: environmentID, projectId: projectID)
            browseScope = nil
        }
        syncBatchFilterKey()

        if let targetProjectRef {
            do {
                let loaded = try await client.loadLegacyMemoryProjectBinding(
                    environmentID: environmentID,
                    input: .init(memorySpaceId: spaceID, project: targetProjectRef)
                )
                guard scopeGeneration == attempt else { return }
                let resolvedKey = loaded.projectKey ?? loaded.repositoryKey
                if case .thread = selection {
                    browseScope = SettingsMemoryLegacyPresentation.scopeForSelection(
                        kind: "thread", projectKey: resolvedKey, thread: paramThreadRef
                    )
                } else {
                    browseScope = resolvedKey.map { .project(projectKey: $0) }
                }
                if browseScope == nil {
                    scopeError = GoatL10n.sourceText("This project needs a repository or an explicit shared memory key.")
                }
            } catch {
                guard scopeGeneration == attempt else { return }
                scopeError = GoatL10n.sourceText("Could not load project memory scope. Choose the project again to retry.")
                return
            }
        }
        await loadPage()
    }

    public func selectProject(projectID: String) async {
        importSettings?.invalidateSelection()
        projectBinding = nil
        importScopeKind = nil
        projectRef = GoatCoreLegacyMemoryProjectRef(environmentId: environmentID, projectId: projectID)
        await configureProjectAndImportSections()
    }

    public func clearSelectedProject() {
        importSettings?.invalidateSelection()
        projectRef = nil
        projectBinding = nil
        importScopeKind = nil
        projectSettings = nil
        bindingProjectPicker = nil
        syncImportSettings()
    }

    public func setImportScopeKind(_ kind: ImportScopeKind?) {
        importScopeKind = kind
        cursor = nil
        syncImportSettings()
    }

    public func submitSearch() async {
        activeSearch = query.trimmingCharacters(in: .whitespacesAndNewlines)
        cursor = nil
        await loadPage()
    }

    public func clearSearch() async {
        query = ""
        activeSearch = ""
        cursor = nil
        await loadPage()
    }

    public func setOriginFilter(_ origin: GoatCoreLegacyMemoryThreadRef?) async {
        originFilter = origin
        cursor = nil
        await loadPage()
    }

    public func setIncludeQuarantined(_ include: Bool) async {
        includeQuarantined = include
        cursor = nil
        await loadPage()
    }

    public func nextPage() async {
        guard let next = page?.nextCursor else { return }
        cursor = next
        await loadPage()
    }

    public func firstPage() async {
        guard cursor != nil else { return }
        cursor = nil
        await loadPage()
    }

    public func openMemory(_ memoryID: String) async {
        selectedMemoryID = memoryID
        await openDetailIfSelected()
    }

    public func closeDetail() {
        selectedMemoryID = nil
        detail = nil
    }

    public func beginCreate() {
        guard permissions.canWrite, memoryEnabled, let spaceID = memorySpaceID, let scope = browseScope else { return }
        let label = selectedProjectTitle ?? SettingsMemoryScreenParts.scopeLabel(scope)
        creatingEditor = SettingsMemoryEditorViewModel(
            environmentID: environmentID,
            memorySpaceID: spaceID,
            scope: scope,
            scopeLabel: label,
            canWrite: permissions.canWrite && memoryEnabled,
            client: client,
            onSaveSettled: { [weak self] settled in
                if settled == .pending { self?.notice = SettingsMemorySaveStatus.pending.message }
            },
            onClose: { [weak self] in
                self?.creatingEditor = nil
                Task { await self?.loadPage() }
            }
        )
    }

    /// SettingsMemoryRouteScreen.tsx:925-955: key page and batch state to space, scope, search,
    /// cursor, origin, quarantine, and permissions so late responses never overwrite newer inputs.
    var currentPageKey: PageQueryKey? {
        guard let spaceID = memorySpaceID, let scope = browseScope, permissions.canRead else { return nil }
        return PageQueryKey(
            memorySpaceID: spaceID,
            scope: scope,
            search: activeSearch,
            cursor: cursor,
            origin: originFilter,
            includeQuarantined: activeSearch.isEmpty ? includeQuarantined : false,
            canRead: permissions.canRead
        )
    }

    var batchFilterKey: String {
        let space = memorySpaceID ?? ""
        let scopeDesc = browseScope.map { String(describing: $0) } ?? "none"
        let originDesc = originFilter.map { "\($0.environmentId):\($0.threadId)" } ?? "all"
        let cursorDesc = cursor ?? ""
        let quarantine = activeSearch.isEmpty ? includeQuarantined : false
        return "\(space)|\(scopeDesc)|\(activeSearch)|\(originDesc)|\(cursorDesc)|\(quarantine)|\(permissions.canRead)|\(permissions.canWrite)"
    }

    func syncBatchFilterKey() {
        batch?.allowed = permissions.canWrite
        batch?.syncFilterKey(batchFilterKey)
        syncBatchMoveModel()
    }

    public func loadPage() async {
        syncBatchFilterKey()
        guard let key = currentPageKey else {
            pageRequestGeneration += 1
            page = nil
            loadedPageKey = nil
            pageError = nil
            syncBatchMoveModel()
            return
        }
        pageRequestGeneration += 1
        let requestGeneration = pageRequestGeneration
        if loadedPageKey != key {
            page = nil
            loadedPageKey = nil
        }
        pageError = nil
        do {
            let fetched: GoatCoreLegacyMemoryPage
            if !key.search.isEmpty {
                fetched = try await client.searchLegacyMemory(
                    environmentID: environmentID,
                    input: .init(
                        memorySpaceId: key.memorySpaceID,
                        limit: 30,
                        cursor: key.cursor,
                        scope: key.scope,
                        query: key.search,
                        mode: "fts",
                        includeMarks: true,
                        includeScopeVersion: true,
                        origin: key.origin
                    )
                )
            } else {
                fetched = try await client.listLegacyMemory(
                    environmentID: environmentID,
                    input: .init(
                        memorySpaceId: key.memorySpaceID,
                        limit: 30,
                        cursor: key.cursor,
                        scope: key.scope,
                        includeQuarantined: key.includeQuarantined,
                        includeMarks: true,
                        includeScopeVersion: true,
                        origin: key.origin
                    )
                )
            }
            guard !Task.isCancelled,
                  requestGeneration == pageRequestGeneration,
                  currentPageKey == key else {
                return
            }
            page = fetched
            loadedPageKey = key
            pageError = nil
            syncBatchMoveModel()
        } catch is CancellationError {
            return
        } catch {
            guard !Task.isCancelled,
                  requestGeneration == pageRequestGeneration,
                  currentPageKey == key else {
                return
            }
            page = nil
            loadedPageKey = nil
            pageError = GoatL10n.sourceText("Could not load memory. Refresh to try again.")
            syncBatchMoveModel()
        }
    }

    func prepareBrowser() async {
        guard let spaceID = memorySpaceID else { return }
        if batch == nil {
            let created = SettingsMemoryBatchViewModel(
                environmentID: environmentID,
                memorySpaceID: spaceID,
                allowed: permissions.canWrite,
                client: client,
                refresh: { [weak self] in Task { await self?.loadPage() } }
            )
            created.syncFilterKey(batchFilterKey)
            batch = created
        } else {
            syncBatchFilterKey()
        }
        if suggestions == nil {
            suggestions = SettingsMemorySuggestionsViewModel(
                environmentID: environmentID,
                memorySpaceID: spaceID,
                canAccept: permissions.canMutateSuggestions,
                canDismiss: permissions.canMutateSuggestions,
                client: client,
                onSaved: { [weak self] in Task { await self?.loadPage() } }
            )
        }
        startChangesSubscription(spaceID: spaceID)
        await configureProjectAndImportSections()
        await loadPage()
        await openDetailIfSelected()
    }

    func configureProjectAndImportSections() async {
        guard let spaceID = memorySpaceID else { return }
        if let projectRef {
            let picker = SettingsMemoryProjectPickerViewModel(
                environmentID: environmentID,
                excludeProjectID: projectRef.projectId,
                projects: projects.map { .init(id: $0.id, environmentID: $0.environmentID, title: $0.title) },
                onSelect: { [weak self] otherID in
                    Task { await self?.projectSettings?.adoptSharedBinding(fromProjectID: otherID) }
                }
            )
            bindingProjectPicker = picker
            let settingsVM = SettingsMemoryProjectSettingsViewModel(
                environmentID: environmentID,
                memorySpaceID: spaceID,
                project: projectRef,
                allowed: permissions.canWrite,
                client: client,
                onBinding: { [weak self] binding in
                    self?.projectBinding = binding
                    self?.syncImportSettings()
                },
                beforeChange: { [weak self] in
                    self?.importSettings?.invalidateSelection()
                }
            )
            projectSettings = settingsVM
            await settingsVM.load()
        } else {
            projectSettings = nil
            bindingProjectPicker = nil
            projectBinding = nil
        }
        syncImportSettings()
    }

    func syncImportSettings() {
        guard let spaceID = memorySpaceID else {
            importSettings = nil
            return
        }
        guard projectRef == nil || projectBinding != nil else {
            importSettings = nil
            return
        }
        if let existing = importSettings, existing.memorySpaceID == spaceID {
            existing.scope = importScope
            existing.projectRef = projectRef
            existing.allowed = permissions.canImport
            existing.canCompare = permissions.canCompareImports
            existing.enabled = memoryEnabled
            return
        }
        importSettings = SettingsMemoryImportViewModel(
            environmentID: environmentID,
            environmentLabel: deviceLabel,
            memorySpaceID: spaceID,
            scope: importScope,
            projectRef: projectRef,
            allowed: permissions.canImport,
            canCompare: permissions.canCompareImports,
            enabled: memoryEnabled,
            supportsAsideImport: true,
            client: client
        )
    }

    func syncBatchMoveModel() {
        guard let spaceID = memorySpaceID, let batch else { return }
        let items = page?.items ?? []
        let candidates = batch.moveCandidates
        let admitted = Set(candidates.filter { $0.isCurrent(in: items) }.map(\.memoryID))
        if let existing = batchMoveModel {
            existing.allowed = memoryEnabled && permissions.canWrite
            existing.candidates = candidates
            existing.admitted = admitted
            existing.projects = projects
            existing.threads = threads
            return
        }
        batchMoveModel = SettingsMemoryMoveViewModel(
            environmentID: environmentID,
            memorySpaceID: spaceID,
            allowed: memoryEnabled && permissions.canWrite,
            candidates: candidates,
            admitted: admitted,
            projects: projects,
            threads: threads,
            client: client,
            isCurrent: { [weak self] candidate in
                candidate.isCurrent(in: self?.page?.items ?? [])
            },
            onMoved: { [weak self] _ in
                self?.batch?.reset()
                Task { await self?.loadPage() }
            }
        )
    }

    func openDetailIfSelected() async {
        guard let spaceID = memorySpaceID, let memoryID = selectedMemoryID, permissions.canRead else {
            detail = nil
            return
        }
        let labels = Dictionary(machines.map { ($0.id, $0.label) }, uniquingKeysWith: { _, latest in latest })
        let detailVM = SettingsMemoryLegacyDetailViewModel(
            environmentID: environmentID,
            memorySpaceID: spaceID,
            memoryID: memoryID,
            selectedResolutionID: browsing ? nil : params["resolutionId"],
            memoryEnabled: memoryEnabled,
            permissions: permissions,
            exposure: exposure,
            deviceLabels: labels,
            projects: projects,
            threads: threads,
            client: client,
            onClose: { [weak self] in
                self?.closeDetail()
            },
            onMoved: { [weak self] in
                self?.notice = GoatL10n.sourceText("Memory moved.")
                self?.closeDetail()
                Task { await self?.loadPage() }
            },
            onForgotten: { [weak self] forgottenID, imported in
                if self?.selectedMemoryID == forgottenID { self?.closeDetail() }
                let suffix = imported ? " \(SettingsMemoryLegacyPresentation.forgetImportNotice)" : ""
                self?.notice = GoatL10n.sourceText("Forgotten. Other devices remove it when they sync.") + suffix
                Task { await self?.loadPage() }
            }
        )
        detail = detailVM
        await detailVM.load()
    }

    func startChangesSubscription(spaceID: String) {
        changesTask?.cancel()
        exposure = exposure.applying(.reset)
        lastForgetGeneration = exposure.forgetGeneration
        changesTask = Task { [weak self] in
            guard let self else { return }
            do {
                let stream = try await self.client.subscribeLegacyMemoryChanges(
                    environmentID: self.environmentID,
                    memorySpaceID: spaceID
                )
                for try await signal in stream {
                    guard !Task.isCancelled else { break }
                    self.applyChangeSignal(signal)
                }
            } catch {
                // Change stream is best-effort live refresh; explicit refreshes still work.
            }
        }
    }

    func applyChangeSignal(_ signal: GoatCoreLegacyMemoryChangeSignal) {
        switch signal.kind {
        case "reset":
            exposure = exposure.applying(.reset)
        case "forget":
            if let memoryID = signal.memoryId {
                exposure = exposure.applying(.forget(memoryID: memoryID))
            }
        default:
            if let memoryID = signal.memoryId {
                exposure = exposure.applying(.changed(memoryID: memoryID))
            }
        }
        if let previous = lastForgetGeneration, previous != exposure.forgetGeneration {
            lastForgetGeneration = exposure.forgetGeneration
            selectedMemoryID = nil
            detail = nil
            creatingEditor = nil
        }
        detail?.updateExposure(exposure)
    }

    /// SettingsMemoryRouteScreen.tsx:661-664: derive environment projects from the project collection
    /// (including projects without threads), supplementing with thread-referenced projects as fallback.
    func loadWorkspaceOptions() async {
        let envThreads: [ThreadSummary]
        if let workspace = try? await client.loadWorkspaceSnapshot() {
            envThreads = workspace.threads.filter { $0.machineID == environmentID }
        } else {
            envThreads = []
        }
        threads = envThreads.map {
            SettingsMemoryMoveThreadOption(id: $0.id, environmentID: environmentID, title: $0.title)
        }
        var seenProjects = Set<String>()
        var collectedProjects: [SettingsMemoryMoveProjectOption] = []
        func appendProject(id: String, title: String) {
            guard !id.isEmpty, seenProjects.insert(id).inserted else { return }
            collectedProjects.append(SettingsMemoryMoveProjectOption(
                id: id,
                environmentID: environmentID,
                title: title.isEmpty ? id : title
            ))
        }

        var loadedFromCollection = false
        if let context = try? await client.loadNewTaskContext() {
            loadedFromCollection = true
            for project in context.projects where project.environmentId == environmentID && !project.isScratch {
                appendProject(id: project.id, title: project.title)
            }
        }
        if let managedGroups = try? await client.projectsManagerClient?.loadProjects() {
            loadedFromCollection = true
            for group in managedGroups where !group.isScratch {
                for member in group.members where member.environmentId == environmentID {
                    appendProject(id: member.projectId, title: member.title)
                }
            }
        }
        if !loadedFromCollection, let libraryClient = client as? any GoatLibraryClientProtocol {
            let libraryProjects = await libraryClient.loadLibraryProjects(machineID: environmentID)
            for project in libraryProjects where project.machineID == environmentID {
                appendProject(id: project.id, title: project.title)
            }
        }
        for thread in envThreads {
            appendProject(id: thread.projectID, title: thread.projectTitle ?? thread.projectName)
        }

        projects = collectedProjects
        let pickerProjects = collectedProjects.map {
            SettingsMemoryProjectOption(id: $0.id, environmentID: $0.environmentID, title: $0.title)
        }
        projectPicker.projects = pickerProjects
        bindingProjectPicker?.projects = pickerProjects
        detail?.updateWorkspaceOptions(projects: projects, threads: threads)
        syncBatchMoveModel()
    }
}
