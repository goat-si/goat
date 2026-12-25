import Foundation

/// Outcome of choosing a start location ("No project" or "Folder path") from the project picker.
public enum NewTaskPickerSelectionOutcome: Sendable, Equatable {
    /// The active draft was retargeted in place; caller goes back to it.
    case retargeted
    /// No draft was open; caller opens the new draft route.
    case opened(GoatRoute)
    /// The operation was cancelled.
    case cancelled
    /// Validation or host RPC failed; `flow.alert` has been populated.
    case failed
}

// MARK: - The default machine

extension NewTaskFlowStore {
    /// Moves a new draft to the "Default machine" (RN initialDraftMachine.ts): the same project there, else No project, never
    /// another checkout. One reached through a paired computer is opened first. One that is away leaves the draft where it is
    /// and says so.
    func startOnDefaultMachine(_ draftId: String) {
        guard let target = context?.environments.first(where: \.isDefault), let record = store.record(draftId),
              let environmentId = record.environmentId, environmentId != target.id else { return }
        let suggested = project(for: record)
        let current = context?.environment(environmentId)?.label ?? environmentId
        guard target.isConnected else {
            return setDraftNotice(GoatL10n.sourceText("\(target.label) is not connected, so this task starts on \(current)."), draftId: draftId)
        }
        guard let fleet = client as? any GoatCoreNewTaskFleetClient, fleet.fleetTarget(environmentId: target.id) != nil else {
            return place(draftId, on: target.id, carrying: suggested)
        }
        defaultMachineMoves[draftId] = Task { @MainActor in
            defer { self.defaultMachineMoves[draftId] = nil }
            let opened = try? await fleet.openFleetMachine(environmentId: target.id)
            // The person may have chosen a project, machine or workspace while it opened.
            guard !Task.isCancelled, let latest = self.store.record(draftId), latest.environmentId == record.environmentId,
                  latest.projectId == record.projectId, latest.workspaceFollowsProject == true else { return }
            guard let opened else {
                return self.setDraftNotice(GoatL10n.sourceText("Could not open \(target.label), so this task starts on \(current)."), draftId: draftId)
            }
            self.replaceProjects(opened, onMachine: target.id)
            self.place(draftId, on: target.id, carrying: suggested)
        }
    }

    /// The person chose where this draft starts, so the default machine no longer decides it.
    private func cancelDefaultMachineMove(_ draftId: String) {
        defaultMachineMoves.removeValue(forKey: draftId)?.cancel()
    }

    private func place(_ draftId: String, on environmentId: String, carrying suggested: NewTaskProjectOption?) {
        let there = context?.projects.filter { $0.environmentId == environmentId && !$0.isArchived } ?? []
        let match = suggested?.isScratch == true ? nil
            : matchCarriedNewTaskFleetProject(projectsOnTarget: there.filter { !$0.isScratch }, selectedProject: suggested)
        retarget(draftId, environmentId: environmentId, projectId: match?.id ?? newTaskNoProjectStartLocationID)
    }
}

// MARK: - The project's default workspace

extension NewTaskFlowStore {
    /// Moves a draft to a project and takes that project's default workspace.
    func retarget(_ draftId: String, environmentId: String, projectId: String) {
        cancelDefaultMachineMove(draftId)
        store.retarget(draftId, environmentId: environmentId, projectId: projectId)
        applyProjectWorkspaceDefault(draftId)
    }

    func applyProjectWorkspaceDefaults() {
        for record in store.records { applyProjectWorkspaceDefault(record.draftId) }
    }

    /// Gives a draft the project's Local or New worktree default until the person chooses (web newThreadDraft.ts:204-215,
    /// 775-795). A submitted draft and one whose branch is being checked out stay as they are.
    func applyProjectWorkspaceDefault(_ draftId: String) {
        guard let record = store.record(draftId), record.workspaceFollowsProject == true, record.pendingSubmission == nil,
              !checkoutsInFlight.contains(draftId), let project = project(for: record) else { return }
        let usesWorktree = project.defaultWorkspaceMode == .worktree && project.isGitRepository && !project.isScratch
        let mode: NewTaskWorkspaceMode = usesWorktree ? .worktree : .local
        let fromRemote = usesWorktree && startsNewWorktreesFromRemote(project.environmentId)
        guard record.workspace.mode != mode || record.workspace.startFromOrigin != fromRemote else { return }
        store.update(draftId, keepsProjectDefault: true) { record in
            if record.workspace.mode == mode {
                record.workspace.startFromOrigin = fromRemote
            } else {
                record.workspace = NewTaskWorkspaceSelection(mode: mode, startFromOrigin: fromRemote)
            }
        }
    }
}

extension NewTaskFlowStore {
    /// The folders of a computer. One that is reached through another computer does not show them to a phone (`phone_policy.rs`).
    func folderBrowser(on machine: NewTaskEnvironmentOption) -> NewTaskFolderBrowserModel {
        let isReachedThroughAnother = (client as? any GoatCoreNewTaskFleetClient)?.fleetTarget(environmentId: machine.id) != nil
        return NewTaskFolderBrowserModel(
            client: LiveProjectFolderBrowsingClient(client: client), environmentID: machine.id, machine: machine.label, isListed: !isReachedThroughAnother
        )
    }

    /// Starts a "No project" thread on `environmentId` via `client.openScratchLocation`
    /// (`NewTaskRouteScreen.tsx:517-538`).
    @discardableResult
    public func startWithoutProject(environmentId: String, retargeting draftId: String?? = .none) async -> NewTaskPickerSelectionOutcome {
        let target = draftId ?? activeDraftId
        do {
            let location = try await client.openScratchLocation(environmentId: environmentId)
            if let route = chooseProject(environmentId: location.environmentId, projectId: location.projectId, retargeting: target) {
                return .opened(route)
            }
            return .retargeted
        } catch is CancellationError {
            return .cancelled
        } catch {
            let message = error.localizedDescription.trimmingCharacters(in: .whitespacesAndNewlines)
            alert = NewTaskFlowAlert(
                title: GoatL10n.sourceText("Could not start without a project"),
                message: message.isEmpty
                    ? GoatL10n.sourceText("The folder for threads without a project could not be created.")
                    : message
            )
            return .failed
        }
    }

    /// Validates `path`, ensures the machine's scratch/start capability via `client.openScratchLocation`,
    /// and retargets the open draft or opens a new draft at the folder start location
    /// (`NewTaskRouteScreen.tsx:544-571`).
    @discardableResult
    public func startFromFolder(
        path rawPath: String,
        environmentId: String,
        retargeting draftId: String?? = .none
    ) async -> NewTaskPickerSelectionOutcome {
        let target = draftId ?? activeDraftId
        let normalizedPath: String
        switch normalizeNewTaskStartFolderPath(rawPath) {
        case .success(let validPath):
            normalizedPath = validPath
        case .failure(let validationError):
            alert = NewTaskFlowAlert(
                title: validationError.alertTitle,
                message: validationError.alertMessage
            )
            return .failed
        }

        do {
            let location = try await client.openScratchLocation(environmentId: environmentId)
            let folderProjectId = newTaskFolderStartLocationID(path: normalizedPath)
            if let draftId = target, store.record(draftId) != nil {
                retarget(draftId, environmentId: location.environmentId, projectId: folderProjectId)
                return .retargeted
            }
            let route = newDraftRoute(
                environmentId: location.environmentId,
                projectId: folderProjectId,
                title: newTaskFolderStartLocationTitle(path: normalizedPath)
            )
            return .opened(route)
        } catch is CancellationError {
            return .cancelled
        } catch {
            let message = error.localizedDescription.trimmingCharacters(in: .whitespacesAndNewlines)
            alert = NewTaskFlowAlert(
                title: GoatL10n.sourceText("Could not start in folder"),
                message: message.isEmpty ? GoatL10n.sourceText("The folder could not be opened.") : message
            )
            return .failed
        }
    }
}

/// Outcome of switching the active draft's machine from `NewTaskEnvironmentScreen` (P11N-07).
public enum NewTaskEnvironmentSelectionOutcome: Sendable, Equatable {
    case switched
    case chooseProject
    case failed
}

extension NewTaskFlowStore {
    /// Switches the active (or specified) draft to `environmentId`, keeping the same draft record and picking
    /// the matching project checkout on the target machine (`new-task-flow-provider.tsx:522-607`).
    /// When the target machine has no matching project, keeps the draft intact and opens `.newTaskProject` (P11N-07).
    @discardableResult
    public func selectEnvironment(environmentId: String, draftId: String? = nil) async -> Bool {
        switch await selectEnvironmentOutcome(environmentId: environmentId, draftId: draftId) {
        case .switched:
            return true
        case .chooseProject:
            openRoute(.newTaskProject(defaultMachine: false))
            return false
        case .failed:
            return false
        }
    }

    /// Detailed outcome for switching the active draft to `environmentId`.
    public func selectEnvironmentOutcome(
        environmentId: String,
        draftId: String? = nil
    ) async -> NewTaskEnvironmentSelectionOutcome {
        pendingProjectPickerMachineId = nil
        guard let targetDraftId = draftId ?? activeDraftId,
              let record = store.record(targetDraftId) else {
            return .failed
        }
        cancelDefaultMachineMove(targetDraftId)
        if record.environmentId == environmentId {
            return .switched
        }

        let selectedProject = project(for: record)
        let isNoProjectDraft = record.projectId == newTaskNoProjectStartLocationID
            || selectedProject?.isScratch == true
        let isFolderPathDraft = (record.projectId?.hasPrefix(newTaskFolderStartLocationPrefix) ?? false)
            && !isNoProjectDraft

        if isNoProjectDraft {
            do {
                let location = try await client.openScratchLocation(environmentId: environmentId)
                retarget(targetDraftId, environmentId: location.environmentId, projectId: location.projectId)
                return .switched
            } catch is CancellationError {
                return .failed
            } catch {
                let message = error.localizedDescription.trimmingCharacters(in: .whitespacesAndNewlines)
                alert = NewTaskFlowAlert(
                    title: GoatL10n.sourceText("Could not switch machine"),
                    message: message.isEmpty
                        ? GoatL10n.sourceText("The folder for threads without a project could not be created.")
                        : message
                )
                return .failed
            }
        }

        if isFolderPathDraft, let folderProjectId = record.projectId {
            retarget(targetDraftId, environmentId: environmentId, projectId: folderProjectId)
            return .switched
        }

        // A fleet machine is opened first (its projects load when it is picked), then takes the draft only to its one
        // copy of the draft's project; otherwise the draft stays and Choose project lists that machine's projects
        // (RN `new-task-flow-provider.tsx:539-566`).
        if let fleet = client as? any GoatCoreNewTaskFleetClient,
           let target = fleet.fleetTarget(environmentId: environmentId) {
            let opened: [NewTaskProjectOption]
            do {
                opened = try await fleet.openFleetMachine(environmentId: environmentId)
            } catch is CancellationError {
                return .failed
            } catch {
                let message = error.localizedDescription.trimmingCharacters(in: .whitespacesAndNewlines)
                alert = NewTaskFlowAlert(
                    title: GoatL10n.sourceText("Could not open \(target.machineLabel)"),
                    message: message.isEmpty ? GoatL10n.sourceText("The machine's projects could not be loaded.") : message
                )
                return .failed
            }
            // The draft may have moved while the machine opened; act on what it is now.
            guard store.record(targetDraftId)?.environmentId == record.environmentId else { return .failed }
            replaceProjects(opened, onMachine: environmentId)
            let projectsOnTarget = opened.filter { $0.environmentId == environmentId }
            if let match = matchCarriedNewTaskFleetProject(projectsOnTarget: projectsOnTarget, selectedProject: selectedProject) {
                retarget(targetDraftId, environmentId: match.environmentId, projectId: match.id)
                return .switched
            }
            pendingProjectPickerMachineId = environmentId
            return .chooseProject
        }
        let projectsOnTarget = (context?.projects ?? []).filter { $0.environmentId == environmentId }
        if let match = resolveNewTaskEnvironmentProjectMatch(
            projectsOnTarget: projectsOnTarget,
            selectedProject: selectedProject
        ) {
            retarget(targetDraftId, environmentId: match.environmentId, projectId: match.id)
            return .switched
        }
        return .chooseProject
    }
}
