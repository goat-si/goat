import Foundation

/// Result of creating a new project (RN projectEnvironment.createNew result: projectId, workspaceRoot, commitError).
public struct NewProjectCreation: Sendable, Equatable {
    public var projectID: String
    public var workspaceRoot: String
    public var commitError: String?

    public init(projectID: String, workspaceRoot: String, commitError: String? = nil) {
        self.projectID = projectID
        self.workspaceRoot = workspaceRoot
        self.commitError = commitError
    }
}

public enum NewProjectSubmitOutcome: Sendable, Equatable {
    /// Created and arrived: the host opens the new task draft (RN openNewTaskDraft, AddProjectScreen.tsx:819-826).
    case opened(projectID: String, title: String)
    /// Created but not on this device after the wait; the name field clears and the notice shows.
    case notReached
    case failed(String)
    /// Empty name or a create already running (RN submittingRef, AddProjectScreen.tsx:752-756).
    case ignored
}

public enum NewProjectCopy {
    // RN: apps/mobile/src/features/projects/AddProjectScreen.tsx:780, :794-796, :810-813, :867-869
    public static var createdWithoutFirstCommit: String { GoatL10n.sourceText("Created without a first commit") }
    public static func couldNotCreateRepository(provider: String) -> String {
        GoatL10n.sourceText("Could not create the \(provider) repository")
    }
    public static var notReachedYet: String { GoatL10n.sourceText("The project was created but has not reached this device yet. It will appear in the project list once the connection catches up.") }
    public static func createPrivateRepository(provider: String) -> String {
        GoatL10n.sourceText("Create private repository on \(provider)")
    }
    /// RN waitForProject timeout (AddProjectScreen.tsx:803).
    public static let waitForProjectTimeoutMs = 15_000
}

/// RN getNewProjectPublishTarget (projects.ts:309-314): the chosen kind, else the first target.
public func selectedNewProjectPublishTarget(_ targets: [NewProjectPublishTarget], selectedID: String?) -> NewProjectPublishTarget? {
    targets.first { $0.id == selectedID } ?? targets.first
}

/// RN getNewProjectRepository (projects.ts:316-322): "owner/folder", or the folder alone without an owner.
public func newProjectRepositoryName(owner: String?, workspaceRoot: String) -> String {
    let folderName = workspaceRoot.split(whereSeparator: { $0 == "/" || $0 == "\\" }).last.map(String.init) ?? ""
    guard let owner, !owner.isEmpty else { return folderName }
    return owner + "/" + folderName
}

extension ProjectsManagerViewModel {
    public func submitNewProject(
        environmentID: String,
        name: String,
        publishTarget: NewProjectPublishTarget?
    ) async -> NewProjectSubmitOutcome {
        // RN: AddProjectScreen.tsx:752-756 (submittingRef blocks a second create).
        let trimmed = name.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, !isCreatingProject else { return .ignored }
        isCreatingProject = true
        defer { isCreatingProject = false }
        let created: NewProjectCreation
        do {
            // RN: AddProjectScreen.tsx:763-775
            created = try await client.createNewProject(environmentID: environmentID, name: trimmed)
        } catch {
            return .failed(newProjectErrorMessage(error))
        }
        // RN: AddProjectScreen.tsx:777-781
        if let commitError = created.commitError {
            presentAlert(UserVisibleAlert(title: NewProjectCopy.createdWithoutFirstCommit, message: commitError))
        }
        // RN: AddProjectScreen.tsx:782-799. Started, not awaited; a failure alerts on its own.
        if let publishTarget {
            let client = client
            let repository = newProjectRepositoryName(owner: publishTarget.owner, workspaceRoot: created.workspaceRoot)
            let workspaceRoot = created.workspaceRoot
            pendingPublish = Task { [weak self] in
                do {
                    try await client.publishRepository(
                        environmentID: environmentID,
                        cwd: workspaceRoot,
                        providerID: publishTarget.id,
                        repository: repository
                    )
                } catch {
                    guard let self else { return }
                    self.presentAlert(UserVisibleAlert(
                        title: NewProjectCopy.couldNotCreateRepository(provider: publishTarget.label),
                        message: self.newProjectErrorMessage(error)
                    ))
                }
            }
        }
        // RN: AddProjectScreen.tsx:800-818. The draft opens only once the project reached this device.
        guard let project = await client.waitForProject(
            environmentID: environmentID,
            projectID: created.projectID,
            timeoutMs: NewProjectCopy.waitForProjectTimeoutMs
        ) else {
            return .notReached
        }
        if !projects.contains(where: { $0.id == project.id }) {
            projects.insert(project, at: 0)
        }
        draftHandoff = NewTaskDraftHandoff(environmentID: environmentID, projectID: created.projectID, title: trimmed)
        return .opened(projectID: created.projectID, title: trimmed)
    }

    func newProjectErrorMessage(_ error: any Error) -> String {
        if let localized = error as? any LocalizedError, let text = localized.errorDescription, !text.isEmpty {
            return text
        }
        let text = error.localizedDescription.trimmingCharacters(in: .whitespacesAndNewlines)
        return text.isEmpty ? ProjectCopy.genericError : text
    }
}


/// What RN passes to openNewTaskDraft (use-create-project.ts:168-185, :239-249; AddProjectScreen.tsx:819-825, :1117-1131).
public struct NewTaskDraftHandoff: Sendable, Equatable {
    public var environmentID: String
    public var projectID: String
    public var title: String
    /// RN `cloning: "1"`: the draft follows a tracked clone.
    public var cloning: Bool

    public init(environmentID: String, projectID: String, title: String, cloning: Bool = false) {
        self.environmentID = environmentID
        self.projectID = projectID
        self.title = title
        self.cloning = cloning
    }
}

extension ProjectsManagerViewModel {
    public func consumeDraftHandoff() {
        draftHandoff = nil
    }
}


/// RN inferProjectTitleFromPath (goat2-client shared/projectPaths.ts:152-160): the path's last folder name.
func inferProjectTitle(fromPath value: String) -> String {
    let normalized = normalizeProjectPathForDispatch(value)
    if let absolute = splitAbsolutePath(normalized) {
        return absolute.segments.last { !$0.isEmpty } ?? normalized
    }
    return normalized.split(whereSeparator: { $0 == "/" || $0 == "\\" }).last.map(String.init) ?? normalized
}
