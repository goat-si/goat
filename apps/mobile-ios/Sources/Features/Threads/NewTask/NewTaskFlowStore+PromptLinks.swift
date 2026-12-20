import Foundation

/// RN `usePromptLinkResolver` (`apps/mobile/src/features/prompt-links/usePromptLinkResolver.ts`) for
/// `goat2://new?prompt=&repo=&pr=&provider=&model=`.
extension NewTaskFlowStore {
    /// Takes a link from `GoatNavigator.promptLinkHandler`. It waits while the snapshot loads or a machine is still
    /// connecting (RN `waitingForShells`), then opens a draft.
    public func receivePromptLink(_ link: Result<NewThreadLink, PromptLinkError>) {
        pendingPromptLink = link
        if context == nil || needsContextReload {
            Task { await self.reloadIfNeeded() }
        }
        processPendingPromptLink()
    }

    func processPendingPromptLink() {
        guard let link = pendingPromptLink, context != nil, !isLoadingContext, !isAnyEnvironmentConnecting else { return }
        pendingPromptLink = nil
        switch link {
        case .failure(let error):
            alert = NewTaskFlowAlert(title: "Could not open link", message: error.message)
        case .success(let parsed):
            resolve(parsed)
        }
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
        alert = NewTaskFlowAlert(title: "You don't have \(repository.fullName)", actions: actions)
        // RN asks with a global dialog; here Choose project shows the choices, and is where the person goes next.
        openRoute(.newTaskProject(defaultMachine: true))
    }

    /// RN `findPromptLinkProjects`: live checkouts of the repository, connected machines first.
    func linkedProject(for repository: PromptLinkRepository) -> NewTaskProjectOption? {
        guard let context else { return nil }
        let identity = repository.fullName.lowercased()
        let matches = context.projects.filter { !$0.isArchived && !$0.isScratch && $0.repositoryIdentity?.lowercased() == identity }
        return matches.first { context.environment($0.environmentId)?.isConnected == true } ?? matches.first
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
                title: "Could not start without a project",
                message: "No connected environment offers threads without a project."
            )
            return
        }
        do {
            let location = try await client.openScratchLocation(environmentId: environmentId)
            openProjectDraft(environmentId: location.environmentId, projectId: location.projectId, title: nil, request: request)
        } catch is CancellationError {
            return
        } catch {
            let message = error.localizedDescription
            alert = NewTaskFlowAlert(
                title: "Could not start without a project",
                message: message.isEmpty ? "The folder for threads without a project could not be created." : message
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
            alert = NewTaskFlowAlert(title: "Could not clone", message: "Connect an environment first.")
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
        store.update(draftId) { record in
            if let prompt = request.prompt { record.text = prompt.text }
            if let resolved {
                var configuration = record.configuration?.configuration ?? ComposerConfiguration()
                configuration.modelID = resolved.model.id
                configuration.modelLabel = resolved.model.displayName
                record.configuration = NewTaskStoredConfiguration(configuration)
            }
        }
        // Native has no pull request lookup yet, so a pr link starts from the default branch as RN does when the
        // lookup fails (`usePromptLinkResolver.ts:166-185`).
        let pullRequestUnavailable = request.pullRequest?.number
        if request.prompt != nil || pullRequestUnavailable != nil || modelUnavailable {
            setDraftNotice(
                PromptLinksResolver.notice(
                    hiddenCharacters: request.prompt?.hiddenCharacters ?? 0,
                    modelUnavailable: modelUnavailable,
                    pullRequestUnavailable: pullRequestUnavailable
                ),
                draftId: draftId
            )
        }
    }

    /// RN `resolvePromptLinkModelSelection`: the provider's named model when it exists (exact), else the provider's
    /// first model (not exact, the notice says the default is used).
    func resolveLinkedModel(environmentId: String, provider: String, model: String?) -> (model: ComposerModelOption, exact: Bool)? {
        let models = context?.modelsByEnvironment[environmentId]?.models ?? []
        let providerModels = models.filter { $0.providerLabel.lowercased() == provider.lowercased() }
        if let model, let exact = providerModels.first(where: { $0.id == model || $0.displayName == model }) {
            return (exact, true)
        }
        guard let first = providerModels.first else { return nil }
        return (first, model == nil)
    }
}
