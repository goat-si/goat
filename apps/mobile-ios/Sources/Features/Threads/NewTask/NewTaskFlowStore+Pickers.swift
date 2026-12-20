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

extension NewTaskFlowStore {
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
                title: "Could not start without a project",
                message: message.isEmpty
                    ? "The folder for threads without a project could not be created."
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
                store.retarget(draftId, environmentId: location.environmentId, projectId: folderProjectId)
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
                title: "Could not start in folder",
                message: message.isEmpty ? "The folder could not be opened." : message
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
                store.retarget(targetDraftId, environmentId: location.environmentId, projectId: location.projectId)
                return .switched
            } catch is CancellationError {
                return .failed
            } catch {
                let message = error.localizedDescription.trimmingCharacters(in: .whitespacesAndNewlines)
                alert = NewTaskFlowAlert(
                    title: "Could not switch machine",
                    message: message.isEmpty
                        ? "The folder for threads without a project could not be created."
                        : message
                )
                return .failed
            }
        }

        if isFolderPathDraft, let folderProjectId = record.projectId {
            store.retarget(targetDraftId, environmentId: environmentId, projectId: folderProjectId)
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
                    title: "Could not open \(target.machineLabel)",
                    message: message.isEmpty ? "The machine's projects could not be loaded." : message
                )
                return .failed
            }
            // The draft may have moved while the machine opened; act on what it is now.
            guard store.record(targetDraftId)?.environmentId == record.environmentId else { return .failed }
            replaceProjects(opened, onMachine: environmentId)
            let projectsOnTarget = opened.filter { $0.environmentId == environmentId }
            if let match = matchCarriedNewTaskFleetProject(projectsOnTarget: projectsOnTarget, selectedProject: selectedProject) {
                store.retarget(targetDraftId, environmentId: match.environmentId, projectId: match.id)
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
            store.retarget(targetDraftId, environmentId: match.environmentId, projectId: match.id)
            return .switched
        }
        return .chooseProject
    }
}
