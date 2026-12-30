import Foundation
import Observation

@Observable
@MainActor
public final class ProjectsManagerViewModel {
    public let client: any ProjectsManagerClient
    public let now: @Sendable () -> Int64

    public internal(set) var projects: [ManagedProjectGroup] = []
    public private(set) var environments: [AddProjectEnvironment] = []
    public var selectedEnvironmentID: String?
    public private(set) var alert: UserVisibleAlert?
    public private(set) var pathError: String?
    public private(set) var removalConfirmation: ProjectRemovalConfirmation?
    public private(set) var removalPending = false
    public private(set) var removalPresentationCount = 0
    /// Set when Add project should open the new task draft (RN openNewTaskDraft); the screen hands it to the host
    /// and calls consumeDraftHandoff().
    public internal(set) var draftHandoff: NewTaskDraftHandoff?
    /// One provider lookup at a time (RN AddProjectScreen.tsx:452-458, `pendingLookup`).
    public internal(set) var isLookingUpRepository = false

    private var generation: UInt64 = 0
    private static let maxQueuedAlerts = 16
    private var queuedAlerts: [UserVisibleAlert] = []
    /// The in-flight publish started by submitNewProject (RN fires it without awaiting, AddProjectScreen.tsx:782).
    public internal(set) var pendingPublish: Task<Void, Never>?
    public internal(set) var isCreatingProject = false
    private var removalMembers: [ManagedProjectMember]?

    public init(
        client: any ProjectsManagerClient,
        folderBrowsingClient: (any ProjectFolderBrowsingClient)? = nil,
        now: @escaping @Sendable () -> Int64 = { Int64(Date().timeIntervalSince1970 * 1000) }
    ) {
        self.client = client
        self.folderBrowsingClient = folderBrowsingClient
        self.now = now
    }

    /// Host folder browsing for Local folder and Clone destination; nil until wired, which shows RN's refusal.
    public let folderBrowsingClient: (any ProjectFolderBrowsingClient)?

    @ObservationIgnored private var folderBrowsers: [String: ProjectFolderBrowserViewModel] = [:]

    /// The browser for one environment and screen (RN FolderBrowser props: environment, pinnedDirectoryName, cloning),
    /// kept so its listing and New folder sheet survive re-renders.
    public func folderBrowser(for environment: AddProjectEnvironment, pinnedDirectoryName: String, cloning: Bool) -> ProjectFolderBrowserViewModel {
        let key = [environment.id, pinnedDirectoryName, cloning ? "clone" : "local",
                   environment.isConnected ? "on" : "off",
                   environment.canReadFilesystem ? "r" : "-", environment.canWriteFilesystem ? "w" : "-"].joined(separator: "|")
        if let existing = folderBrowsers[key] { return existing }
        let browser = ProjectFolderBrowserViewModel(
            client: folderBrowsingClient,
            environmentID: environment.id,
            isWindows: environment.isWindows,
            canReadFiles: environment.canReadFilesystem,
            canWriteFiles: environment.canWriteFilesystem,
            isConnected: environment.isConnected,
            pinnedDirectoryName: pinnedDirectoryName,
            cloning: cloning
        )
        folderBrowsers[key] = browser
        return browser
    }

    public func refresh() async {
        generation &+= 1
        let token = generation
        do {
            let loadedProjects = try await client.loadProjects()
            let loadedEnvironments = try await client.loadEnvironments()
            guard token == generation else { return }
            projects = loadedProjects
            environments = loadedEnvironments
            if let current = selectedEnvironmentID,
               let existing = loadedEnvironments.first(where: { $0.id == current }),
               existing.isConnected || !loadedEnvironments.contains(where: \.isConnected) {
                selectedEnvironmentID = existing.id
            } else {
                selectedEnvironmentID = loadedEnvironments.first(where: \.isConnected)?.id ?? loadedEnvironments.first?.id
            }
        } catch {
            guard token == generation else { return }
            alert = UserVisibleAlert(title: ProjectCopy.failedToUpdate, message: visible(error))
        }
    }

    /// RN Dialog.alert calls stack; the next queued alert shows once the current one is dismissed.
    public func dismissAlert() {
        alert = queuedAlerts.isEmpty ? nil : queuedAlerts.removeFirst()
    }

    func presentAlert(_ next: UserVisibleAlert) {
        if alert == nil {
            alert = next
        } else {
            queuedAlerts = (queuedAlerts + [next]).suffix(Self.maxQueuedAlerts)
        }
    }

    public func requestRemoval(
        groupID: String,
        threads: [ProjectRemovalThread],
        unloadedThreadCount: ProjectUnloadedThreadCount = .known(0)
    ) {
        guard let group = projects.first(where: { $0.id == groupID }) else { return }
        if !group.canOperate {
            alert = UserVisibleAlert(
                title: ProjectCopy.failedToRemove,
                message: ProjectCopy.cannotChangeProjects(in: environmentName(for: group))
            )
            return
        }
        guard !removalPending else { return }
        removalPending = true
        let plan = planProjectRemoval(
            members: group.members,
            groupMemberCount: group.groupMemberCount,
            hasOtherMembers: group.hasOtherMembers,
            displayName: group.displayName,
            threads: threads,
            unloadedThreadCount: unloadedThreadCount
        )
        let title = projectRemovalConfirmTitle(plan.targetKind)
        removalConfirmation = ProjectRemovalConfirmation(
            groupID: groupID,
            title: title,
            message: plan.confirmationMessage,
            confirmButton: title
        )
        removalPresentationCount += 1
    }

    public func cancelRemoval() {
        guard removalPending else { return }
        finishRemoval()
    }

    // RN: SettingsProjectOverviewRouteScreen.tsx:242-264, 427-432.
    public func requestCheckoutRemoval(groupID: String, member: ManagedProjectMember, threads: [ProjectRemovalThread], unloadedThreadCount: ProjectUnloadedThreadCount = .known(0)) {
        guard !removalPending, let group = projects.first(where: { $0.id == groupID }), group.members.contains(member) else { return }
        guard group.canOperate else {
            alert = UserVisibleAlert(title: ProjectCopy.failedToRemove, message: ProjectCopy.cannotChangeProjects(in: member.environmentLabel ?? ProjectCopy.thisEnvironment))
            return
        }
        let plan = planProjectRemoval(members: [member], groupMemberCount: group.groupMemberCount, hasOtherMembers: group.hasOtherMembers, displayName: group.displayName, threads: threads, unloadedThreadCount: unloadedThreadCount)
        let title = projectRemovalConfirmTitle(plan.targetKind)
        removalMembers = [member]
        removalPending = true
        removalConfirmation = ProjectRemovalConfirmation(groupID: groupID, title: title, message: plan.confirmationMessage, confirmButton: title)
        removalPresentationCount += 1
    }

    public func confirmRemoval() async {
        guard removalPending, let confirmation = removalConfirmation else { return }
        guard let group = projects.first(where: { $0.id == confirmation.groupID }), group.canOperate else {
            let name = projects.first(where: { $0.id == confirmation.groupID }).map(environmentName) ?? ProjectCopy.thisEnvironment
            alert = UserVisibleAlert(title: ProjectCopy.failedToRemove, message: ProjectCopy.cannotChangeProjects(in: name))
            finishRemoval()
            return
        }
        do {
            if let members = removalMembers {
                try await client.removeMembers(groupID: confirmation.groupID, members: members)
                if let index = projects.firstIndex(where: { $0.id == confirmation.groupID }) {
                    let ids = Set(members.map(\.id))
                    projects[index].members.removeAll { ids.contains($0.id) }
                    projects[index].groupMemberCount -= members.count
                    if projects[index].members.isEmpty { projects.remove(at: index) }
                }
            } else {
                try await client.remove(groupID: confirmation.groupID)
                projects.removeAll { $0.id == confirmation.groupID }
            }
        } catch {
            alert = UserVisibleAlert(title: ProjectCopy.failedToRemoveTitle(group.displayName), message: visible(error))
        }
        finishRemoval()
    }

    public func setPinned(groupID: String, pinned: Bool) async {
        guard let group = projects.first(where: { $0.id == groupID }) else { return }
        if !group.canOrganize || group.isOrganizeOffline { return }
        if !group.canOperate {
            alert = UserVisibleAlert(title: ProjectCopy.failedToUpdate, message: ProjectCopy.cannotChangeIt)
            return
        }
        do {
            try await client.setPinned(groupID: groupID, pinned: pinned)
            if let index = projects.firstIndex(where: { $0.id == groupID }) {
                projects[index].isPinned = pinned
            }
        } catch {
            alert = UserVisibleAlert(title: ProjectCopy.failedToUpdateTitle(group.displayName), message: visible(error))
        }
    }

    public func setArchived(groupID: String, archived: Bool) async {
        guard let group = projects.first(where: { $0.id == groupID }) else { return }
        if !group.canOrganize || group.isOrganizeOffline { return }
        if !group.canOperate {
            alert = UserVisibleAlert(title: ProjectCopy.failedToUpdate, message: ProjectCopy.cannotChangeIt)
            return
        }
        do {
            try await client.setArchived(groupID: groupID, archived: archived)
            if let index = projects.firstIndex(where: { $0.id == groupID }) {
                projects[index].isArchived = archived
            }
        } catch {
            alert = UserVisibleAlert(title: ProjectCopy.failedToUpdateTitle(group.displayName), message: visible(error))
        }
    }

    public func rename(groupID: String, title: String) async {
        let trimmed = title.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let group = projects.first(where: { $0.id == groupID }), !trimmed.isEmpty, trimmed != group.displayName else { return }
        guard group.canOperate else {
            alert = UserVisibleAlert(title: ProjectCopy.failedToUpdate, message: ProjectCopy.cannotChangeIt)
            return
        }
        do {
            try await client.rename(groupID: groupID, title: trimmed)
            if let index = projects.firstIndex(where: { $0.id == groupID }) {
                projects[index].displayName = trimmed
            }
        } catch {
            alert = UserVisibleAlert(title: ProjectCopy.failedToUpdateTitle(group.displayName), message: visible(error))
        }
    }

    public func setThreadEnvMode(groupID: String, mode: ProjectThreadEnvMode) async {
        guard let group = projects.first(where: { $0.id == groupID }), group.canOperate else { return }
        let effective = effectiveProjectThreadEnvMode(mode, isScratch: group.isScratch)
        do {
            try await client.setThreadEnvMode(groupID: groupID, mode: effective)
            if let index = projects.firstIndex(where: { $0.id == groupID }) {
                projects[index].threadEnvMode = effective
            }
        } catch {
            alert = UserVisibleAlert(title: ProjectCopy.failedToUpdate, message: visible(error))
        }
    }

    public func setSubmoduleMode(groupID: String, mode: ProjectWorktreeSubmoduleMode) async {
        guard let group = projects.first(where: { $0.id == groupID }), group.canOperate else { return }
        do {
            try await client.setSubmoduleMode(groupID: groupID, mode: mode)
            if let index = projects.firstIndex(where: { $0.id == groupID }) {
                projects[index].submoduleMode = mode
            }
        } catch {
            alert = UserVisibleAlert(title: ProjectCopy.failedToUpdate, message: visible(error))
        }
    }

    /// `lookupPath` is the home-expanded path used only to find an existing project; the create sends `rawPath`
    /// as typed (RN AddProjectScreen.tsx:987-991).
    public func addLocalProject(environmentID: String, rawPath: String, lookupPath: String? = nil) async {
        guard let environment = environments.first(where: { $0.id == environmentID }) else {
            alert = UserVisibleAlert(title: ProjectCopy.projectNotAdded, message: ProjectCopy.notAddedBody(workspaceRoot: rawPath))
            return
        }
        switch resolveAddProjectPath(rawPath, isWindowsHost: environment.isWindows, activeProjectRoot: environment.activeProjectRoot) {
        case .invalid(let message):
            pathError = message
            return
        case .valid(let path):
            pathError = nil
            if !environment.isConnected || !environment.canOperate {
                alert = UserVisibleAlert(title: ProjectCopy.projectNotAdded, message: ProjectCopy.notAddedBody(workspaceRoot: path))
                return
            }
            let existingPath: String
            if let lookupPath, case .valid(let resolved) = resolveAddProjectPath(
                lookupPath,
                isWindowsHost: environment.isWindows,
                activeProjectRoot: environment.activeProjectRoot
            ) {
                existingPath = resolved
            } else {
                existingPath = path
            }
            if await openExisting(environmentID: environmentID, path: existingPath, cloneCanonicalKey: nil) { return }
            do {
                let created = try await client.addLocalProject(environmentID: environmentID, path: path)
                await openDraftOnArrival(created, environmentID: environmentID, fallbackTitle: inferProjectTitle(fromPath: path))
            } catch {
                alert = UserVisibleAlert(title: ProjectCopy.projectNotAdded, message: visible(error))
            }
        }
    }

    public func cloneRepository(environmentID: String, remoteURL: String, destinationPath: String, repositoryCanonicalKey: String?) async {
        guard let environment = environments.first(where: { $0.id == environmentID }) else { return }
        let canClone = environment.isConnected && !environment.isPenSocket && environment.canWriteSourceControl && environment.canOperate
        guard canClone else { return }
        switch resolveAddProjectPath(destinationPath, isWindowsHost: environment.isWindows, activeProjectRoot: nil) {
        case .invalid(let message):
            pathError = message
            return
        case .valid(let path):
            pathError = nil
            if await openExisting(environmentID: environmentID, path: path, cloneCanonicalKey: repositoryCanonicalKey) { return }
            if environment.supportsCloneTracking {
                await startTrackedClone(environmentID: environmentID, remoteURL: remoteURL, destinationPath: path)
                return
            }
            do {
                // RN: apps/mobile/src/features/projects/AddProjectScreen.tsx:1148-1153
                let created = try await client.cloneRepository(environmentID: environmentID, remoteURL: remoteURL, destinationPath: path)
                await openDraftOnArrival(created, environmentID: environmentID, fallbackTitle: inferProjectTitle(fromPath: path))
            } catch {
                alert = UserVisibleAlert(title: ProjectCopy.projectNotAdded, message: visible(error))
            }
        }
    }

    private func openExisting(environmentID: String, path: String, cloneCanonicalKey: String?) async -> Bool {
        let needle = normalizeProjectPathForComparison(path)
        guard let match = projects.compactMap({ group -> (ManagedProjectGroup, ManagedProjectMember)? in
            guard let member = group.members.first(where: {
                $0.environmentId == environmentID && normalizeProjectPathForComparison($0.workspaceRoot) == needle
            }) else { return nil }
            return (group, member)
        }).first else { return false }
        if let cloneCanonicalKey, match.1.repositoryCanonicalKey != cloneCanonicalKey {
            return false
        }
        var unarchived = !match.0.isArchived
        if match.0.isArchived {
            do {
                try await client.setArchived(groupID: match.0.id, archived: false)
                if let index = projects.firstIndex(where: { $0.id == match.0.id }) {
                    projects[index].isArchived = false
                }
                unarchived = true
            } catch {
                unarchived = false
            }
        }
        let body = unarchived ? match.1.title : ProjectCopy.stillArchived(match.1.title)
        alert = UserVisibleAlert(title: ProjectCopy.projectAlreadyExists, message: body)
        // RN use-create-project.ts:168-185: the alert, then the existing project's draft.
        draftHandoff = NewTaskDraftHandoff(environmentID: environmentID, projectID: match.1.projectId, title: match.1.title)
        return true
    }

    /// RN use-create-project.ts:229-251: wait for the project to reach this device, then open its draft.
    private func openDraftOnArrival(_ created: ManagedProjectGroup, environmentID: String, fallbackTitle: String) async {
        let member = created.members.first { $0.environmentId == environmentID }
        let projectID = member?.projectId ?? created.id
        guard let project = await client.waitForProject(
            environmentID: environmentID,
            projectID: projectID,
            timeoutMs: NewProjectCopy.waitForProjectTimeoutMs
        ) else {
            alert = UserVisibleAlert(title: ProjectCopy.projectAdded, message: NewProjectCopy.notReachedYet)
            return
        }
        if !projects.contains(where: { $0.id == project.id }) {
            projects.insert(project, at: 0)
        }
        let arrivedTitle = project.members.first { $0.projectId == projectID }?.title ?? project.displayName
        let title = [arrivedTitle, member?.title ?? "", fallbackTitle].first { !$0.isEmpty } ?? fallbackTitle
        draftHandoff = NewTaskDraftHandoff(environmentID: environmentID, projectID: projectID, title: title)
    }

    /// RN AddProjectScreen.tsx:1100-1143: a tracked clone on hosts that support it, followed by its cloning draft.
    private func startTrackedClone(environmentID: String, remoteURL: String, destinationPath: String) async {
        let title = inferProjectTitle(fromPath: destinationPath)
        let projectID: String
        do {
            projectID = try await client.startProjectClone(
                environmentID: environmentID,
                projectID: UUID().uuidString.lowercased(),
                title: title,
                remoteURL: remoteURL,
                destinationPath: destinationPath
            )
        } catch {
            pathError = visible(error)
            return
        }
        guard let project = await client.waitForProject(
            environmentID: environmentID,
            projectID: projectID,
            timeoutMs: NewProjectCopy.waitForProjectTimeoutMs
        ) else {
            pathError = NewProjectCopy.notReachedYet
            return
        }
        if !projects.contains(where: { $0.id == project.id }) {
            projects.insert(project, at: 0)
        }
        draftHandoff = NewTaskDraftHandoff(environmentID: environmentID, projectID: projectID, title: title, cloning: true)
    }

    private func finishRemoval() {
        removalMembers = nil
        removalPending = false
        removalConfirmation = nil
    }

    private func environmentName(for group: ManagedProjectGroup) -> String {
        group.members.first?.environmentLabel ?? ProjectCopy.thisEnvironment
    }

    private func visible(_ error: any Error) -> String {
        if let localized = error as? any LocalizedError, let text = localized.errorDescription, !text.isEmpty {
            return text
        }
        let text = error.localizedDescription.trimmingCharacters(in: .whitespacesAndNewlines)
        return text.isEmpty ? ProjectCopy.genericError : text
    }
}
