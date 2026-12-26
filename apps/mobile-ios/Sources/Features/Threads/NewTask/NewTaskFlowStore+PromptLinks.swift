import Foundation

/// RN `usePromptLinkResolver` (`apps/mobile/src/features/prompt-links/usePromptLinkResolver.ts`) for
/// `goat2://new?prompt=&repo=&pr=&provider=&model=`.
extension NewTaskFlowStore {
    /// Takes a link from `GoatNavigator.promptLinkHandler`. It waits while the snapshot loads, a machine is still
    /// connecting, or the first one did not answer with its projects yet (RN `waitingForShells`), then opens a draft.
    public func receivePromptLink(_ link: Result<NewThreadLink, PromptLinkError>) {
        pendingPromptLink = link
        endPromptLinkWait()
        if context == nil || needsContextReload {
            Task { await self.reloadIfNeeded() }
        }
        processPendingPromptLink()
    }

    func processPendingPromptLink() {
        guard let link = pendingPromptLink, context != nil, !isLoadingContext, !isAnyEnvironmentConnecting else { return }
        if case .success = link, context?.isAwaitingMachines == true, !hasPromptLinkWaitExpired {
            waitForMachines()
            return
        }
        pendingPromptLink = nil
        endPromptLinkWait()
        switch link {
        case .failure(let error):
            alert = NewTaskFlowAlert(title: GoatL10n.sourceText("Could not open link"), message: error.message)
        case .success(let parsed):
            resolve(parsed)
        }
    }

    /// Looks again until the machines answered. The list of projects can arrive without a new workspace snapshot, so this
    /// does not only wait for one. A machine that never sends its projects does not hold the link for longer than the limit;
    /// one that is connecting gets the time its dial takes.
    private func waitForMachines() {
        guard promptLinkWait == nil else { return }
        let limit = promptLinkWaitLimit, interval = promptLinkWaitInterval
        promptLinkWait = Task { @MainActor [weak self] in
            var deadline = ContinuousClock.now + limit
            while ContinuousClock.now < deadline {
                try? await Task.sleep(for: interval)
                guard !Task.isCancelled, let self, self.pendingPromptLink != nil else { return }
                await self.refreshContext()
                if self.isAnyEnvironmentConnecting { deadline = ContinuousClock.now + limit }
            }
            guard !Task.isCancelled, let self else { return }
            self.hasPromptLinkWaitExpired = true
            self.processPendingPromptLink()
        }
    }

    private func endPromptLinkWait() {
        promptLinkWait?.cancel()
        promptLinkWait = nil
        hasPromptLinkWaitExpired = false
    }

    private func resolve(_ link: NewThreadLink) {
        let request: NewTaskLinkedDraftRequest
        let repository: PromptLinkRepository?
        switch link {
        case .new(let prompt, let repo, let provider, let model):
            request = NewTaskLinkedDraftRequest(prompt: prompt, provider: provider, model: model, pullRequest: nil)
            repository = repo
        case .pullRequest(let pullRequest, let prompt):
            request = NewTaskLinkedDraftRequest(prompt: prompt, provider: nil, model: nil, pullRequest: pullRequest)
            repository = pullRequest.repository
        }
        guard let repository else {
            Task { await openScratchDraft(request) }
            return
        }
        if let project = linkedProject(for: repository) {
            openProjectDraft(environmentId: project.environmentId, projectId: project.id, title: project.title, request: request)
            return
        }
        setMissingRepository(repository, request)
        var actions: [NewTaskFlowAlert.Action] = [.cancel]
        if request.prompt != nil { actions.append(.useWithoutProject) }
        if canOpenAddProject() { actions.append(.clone) }
        alert = NewTaskFlowAlert(title: GoatL10n.sourceText("You don't have \(repository.fullName)"), actions: actions)
        // RN asks with a global dialog; here Choose project shows the choices, and is where the person goes next.
        openRoute(.newTaskProject(defaultMachine: true))
    }

    /// RN `findPromptLinkProjects`: live checkouts of the repository, connected machines first.
    func linkedProject(for repository: PromptLinkRepository) -> NewTaskProjectOption? {
        guard let context else { return nil }
        // Hosts send the canonical key (`github.com/owner/repo`); prompt links only name GitHub repositories.
        let name = repository.fullName.lowercased()
        let matches = context.projects.filter { project in
            guard !project.isArchived, !project.isScratch, let identity = project.repositoryIdentity?.lowercased() else { return false }
            return identity == name || identity == "github.com/" + name
        }
        // A directly paired machine first: a relayed one cannot check out a pull request without a thread.
        let connected = matches.filter { context.environment($0.environmentId)?.isConnected == true }
        return connected.first { !isRelayed($0.environmentId) } ?? connected.first ?? matches.first
    }

    /// The person's answer to "You don't have <repo>".
    public func answerMissingRepository(_ action: NewTaskFlowAlert.Action) {
        alert = nil
        guard let (repository, request) = takeMissingRepository() else { return }
        switch action {
        case .cancel:
            return
        case .useWithoutProject:
            Task { await openScratchDraft(request) }
        case .clone:
            clone(repository, request: request)
        }
    }

    /// RN `openScratchDraft`: a no-project draft on the most recent connected machine that offers one.
    func openScratchDraft(_ request: NewTaskLinkedDraftRequest) async {
        guard let environmentId = scratchEnvironmentId() else {
            alert = NewTaskFlowAlert(
                title: GoatL10n.sourceText("Could not start without a project"),
                message: GoatL10n.sourceText("No connected environment offers threads without a project.")
            )
            return
        }
        do {
            let location = try await client.openScratchLocation(environmentId: environmentId)
            // RN openScratchDraft drops the pull request: there is no repository to check it out in.
            var request = request
            request.pullRequest = nil
            openProjectDraft(environmentId: location.environmentId, projectId: location.projectId, title: nil, request: request)
        } catch is CancellationError {
            return
        } catch {
            let message = error.localizedDescription
            alert = NewTaskFlowAlert(
                title: GoatL10n.sourceText("Could not start without a project"),
                message: message.isEmpty ? GoatL10n.sourceText("The folder for threads without a project could not be created.") : message
            )
        }
    }

    private func scratchEnvironmentId() -> String? {
        guard let context else { return nil }
        let connected = context.environments.filter { $0.isConnected && $0.canOperate }
        let preferred = activeRecord?.environmentId
        return connected.first { $0.id == preferred }?.id ?? connected.first { $0.isDefault }?.id ?? connected.first?.id
    }

    /// RN `cloneRepository`: Add project's destination step with the GitHub remote. The prompt waits in this store and
    /// fills the draft the Add project hand-off opens.
    private func clone(_ repository: PromptLinkRepository, request: NewTaskLinkedDraftRequest) {
        let connected = context?.environments.first { $0.isConnected }?.id
        guard let environmentId = activeRecord?.environmentId ?? connected else {
            alert = NewTaskFlowAlert(title: GoatL10n.sourceText("Could not clone"), message: GoatL10n.sourceText("Connect an environment first."))
            return
        }
        let name = repository.fullName
        if request.prompt != nil, request.pullRequest == nil {
            setMissingRepository(repository, request)
        }
        openRoute(.addProjectDestination(GoatRouteParams([
            "environmentId": environmentId,
            "remoteUrl": "https://github.com/\(name).git",
            "repositoryTitle": name,
            "repositoryName": repository.name,
        ])))
    }

    /// RN `openProjectDraft`: a new draft with the prompt (and model when the link names one), then the notice.
    func openProjectDraft(environmentId: String, projectId: String, title: String?, request: NewTaskLinkedDraftRequest) {
        let pullTitle = request.pullRequest.map { "PR #\($0.number)" }
        let route = newDraftRoute(environmentId: environmentId, projectId: projectId, title: pullTitle ?? title)
        if let draftId = activeDraftId {
            fill(draftId: draftId, environmentId: environmentId, request: request)
        }
        openRoute(route)
    }

    /// Writes the linked prompt and model into a draft and records RN's notice for it.
    func fill(draftId: String, environmentId: String, request: NewTaskLinkedDraftRequest) {
        var modelUnavailable = false
        let resolved = request.provider.flatMap { provider in
            resolveLinkedModel(environmentId: environmentId, provider: provider, model: request.model)
        }
        if request.provider != nil { modelUnavailable = resolved?.exact != true }
        let linkedText = request.prompt.map { mentionDraft($0.text) }
        store.update(draftId) { record in
            if let linkedText { record.text = linkedText }
            if let resolved {
                var configuration = record.configuration?.configuration ?? ComposerConfiguration()
                configuration.modelID = resolved.model.id
                configuration.modelLabel = resolved.model.displayName
                configuration.providerInstanceID = resolved.model.providerInstanceID
                record.configuration = NewTaskStoredConfiguration(configuration)
            }
        }
        if request.prompt != nil || modelUnavailable {
            setDraftNotice(
                PromptLinksResolver.notice(
                    hiddenCharacters: request.prompt?.hiddenCharacters ?? 0,
                    modelUnavailable: modelUnavailable
                ),
                draftId: draftId
            )
        }
        if let pullRequest = request.pullRequest, let projectId = store.record(draftId)?.projectId {
            attachPullRequest(
                NewTaskPullRequestLink(
                    environmentId: environmentId, projectId: projectId,
                    repository: pullRequest.repository.fullName, number: pullRequest.number
                ),
                draftId: draftId
            )
        }
    }

    // MARK: Pull request lookup

    func isRelayed(_ environmentId: String) -> Bool {
        (client as? any GoatCoreNewTaskFleetClient)?.fleetTarget(environmentId: environmentId) != nil
    }

    func isPullRequestPending(_ draftId: String) -> Bool {
        guard let link = pullRequestLinks[draftId], link.headBranch == nil else { return false }
        return store.record(draftId).map(link.matches) == true
    }

    /// Remembers the pull request a draft starts from and looks it up.
    func attachPullRequest(_ link: NewTaskPullRequestLink, draftId: String) {
        guard !isRelayed(link.environmentId) else {
            // Hosts answer pull request and checkout calls for a relayed machine only from one of its threads.
            return startWithoutPullRequest(
                draftId: draftId,
                notice: GoatL10n.sourceText("Pull request #\(link.number) cannot be checked out on this machine, so this task starts from your default branch.")
            )
        }
        setPullRequestLink(link, draftId: draftId)
        resumePullRequestLookup(draftId: draftId)
    }

    private func startWithoutPullRequest(draftId: String, notice: String) {
        setPullRequestLink(nil, draftId: draftId)
        setDraftNotice([draftNotices[draftId], notice].compactMap { $0 }.joined(separator: "\n\n"), draftId: draftId)
    }

    /// Starts the lookup of a link that has none yet (a new draft, or one restored after a restart).
    func resumePullRequestLookup(draftId: String) {
        guard isPullRequestPending(draftId), let link = pullRequestLinks[draftId], pullRequestLookups[draftId] == nil else { return }
        pullRequestLookups[draftId] = Task { @MainActor in
            let found = await self.lookUp(link, draftId: draftId)
            self.pullRequestLookups[draftId] = nil
            return found
        }
    }

    /// RN `openProjectDraft` (`usePromptLinkResolver.ts:160-186`): a found pull request sets a new worktree on its head
    /// branch; one that cannot be loaded leaves the default branch and says so.
    private func lookUp(_ link: NewTaskPullRequestLink, draftId: String) async -> Bool {
        let entry = try? await client.loadPullRequestDetailV2(target: GoatPullRequestTarget(
            environmentId: link.environmentId, projectId: link.projectId, repository: link.repository, number: link.number
        )).entry
        // The person may have chosen another project or branch while the host answered, or be switching to one now.
        await finishCheckout(draftId: draftId)
        guard pullRequestLinks[draftId] == link, let record = store.record(draftId), link.matches(record) else { return false }
        guard let entry, !entry.url.isEmpty, !entry.headBranch.isEmpty else {
            // An unreachable machine answers later; a connected one that cannot load it will not.
            if context?.environment(link.environmentId)?.isConnected == true {
                startWithoutPullRequest(
                    draftId: draftId,
                    notice: GoatL10n.sourceText("Pull request #\(link.number) could not be loaded, so this task starts from your default branch.")
                )
            }
            return false
        }
        var resolved = link
        resolved.url = entry.url
        resolved.headBranch = entry.headBranch
        setPullRequestLink(resolved, draftId: draftId)
        store.update(draftId) {
            $0.workspace = NewTaskWorkspaceSelection(mode: .worktree, branch: NewTaskBranchRef(name: entry.headBranch))
        }
        return true
    }

    /// Waits for an unfinished lookup before a send. False when the pull request could not be loaded.
    func finishPullRequestLookup(draftId: String) async -> Bool {
        guard isPullRequestPending(draftId) else { return true }
        resumePullRequestLookup(draftId: draftId)
        return await pullRequestLookups[draftId]?.value ?? true
    }

    /// The pull request this draft checks out: only while it still starts a worktree from that head branch.
    func activePullRequest(for record: NewTaskDraftRecord) -> NewTaskPullRequestLink? {
        guard let link = pullRequestLinks[record.draftId], link.matches(record), link.url != nil, let head = link.headBranch,
              record.workspace.mode == .worktree, record.workspace.branch?.name == head else { return nil }
        return link
    }

    /// Saves the checked-out worktree with the message that starts in it, before that message leaves.
    func rememberCheckout(_ workspace: NewTaskWorkspaceSelection, messageId: String, draftId: String) {
        guard var link = store.record(draftId).flatMap(activePullRequest), let path = workspace.worktreePath, let branch = workspace.branch?.name
        else { return }
        link.prepared = NewTaskPullRequestLink.Prepared(messageId: messageId, branch: branch, worktreePath: path)
        setPullRequestLink(link, draftId: draftId)
    }

    /// The draft's own workspace when no pull request applies. Switching a pull request draft to Local keeps the head
    /// branch name (`toggleWorkspaceMode`), which the project folder does not have checked out.
    func plainWorkspace(for record: NewTaskDraftRecord) -> NewTaskWorkspaceSelection {
        var workspace = record.workspace
        if workspace.mode == .local, workspace.worktreePath == nil, let link = pullRequestLinks[record.draftId],
           link.headBranch != nil, link.headBranch == workspace.branch?.name {
            workspace.branch = nil
        }
        return workspace
    }

    /// RN `resolvePromptLinkModelSelection`: the provider's named model when it exists (exact), else the provider's
    /// first model (not exact, the notice says the default is used).
    func resolveLinkedModel(environmentId: String, provider: String, model: String?) -> (model: ComposerModelOption, exact: Bool)? {
        let models = context?.modelsByEnvironment[environmentId]?.models ?? []
        let providerModels = Self.linkedModels(models, provider: provider)
        if let model, let exact = providerModels.first(where: { $0.id == model || $0.displayName == model }) {
            return (exact, true)
        }
        guard let first = providerModels.first else { return nil }
        return (first, model == nil)
    }

    /// A link names an account, a driver ("claudeAgent") or a shown name, in that order. A paused account takes no new work.
    nonisolated static func linkedModels(_ models: [ComposerModelOption], provider: String) -> [ComposerModelOption] {
        let name = provider.lowercased(), open = models.filter { !$0.isProviderPaused }
        let keys: [(ComposerModelOption) -> String?] = [{ $0.providerInstanceID }, { $0.providerDriver }, { $0.providerLabel }]
        for key in keys {
            let found = open.filter { key($0)?.lowercased() == name }
            if !found.isEmpty { return found }
        }
        return []
    }
}
