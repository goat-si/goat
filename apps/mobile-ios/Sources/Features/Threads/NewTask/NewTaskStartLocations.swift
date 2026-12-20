import Foundation

/// RN `startLocationFromRef` (`new-task-start-locations.ts:58-68`): a draft started in a folder or with No project
/// keeps a synthetic project id (`goat2-folder:<path>`) that no catalog lists; it resolves to the start location.
public func newTaskStartLocation(environmentId: String?, projectId: String?) -> NewTaskProjectOption? {
    guard let environmentId, let projectId, projectId.hasPrefix(newTaskFolderStartLocationPrefix) else { return nil }
    let path = String(projectId.dropFirst(newTaskFolderStartLocationPrefix.count))
    if projectId == newTaskNoProjectStartLocationID {
        // RN `noProjectStartLocation`: GOAT2_NO_PROJECT_ROOT, scratch.
        return NewTaskProjectOption(
            id: projectId, environmentId: environmentId, title: "No project", workspaceRoot: path,
            isGitRepository: false, isScratch: true
        )
    }
    // RN `folderStartLocation`, only for a path that is already normalized.
    guard case .success(let normalized) = normalizeNewTaskStartFolderPath(path), normalized == path else { return nil }
    return NewTaskProjectOption(
        id: projectId, environmentId: environmentId, title: newTaskFolderStartLocationTitle(path: path), workspaceRoot: path,
        isGitRepository: false
    )
}
