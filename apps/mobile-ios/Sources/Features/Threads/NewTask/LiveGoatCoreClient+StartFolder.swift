import Foundation

/// The project and the folder of a `start_thread` command. A draft in a folder or with No project has an ID of the app's own
/// (`goat2-folder:<path>`) that no computer knows. Its folder goes out as `cwd`, and the home folder as neither.
struct StartThreadPlace: Equatable, Sendable {
    let projectID: String?
    let cwd: String?

    init(projectID: String?, cwd: String?, worktreePath: String? = nil) {
        let project = projectID?.trimmedNonEmpty, worktree = worktreePath?.trimmedNonEmpty
        guard let project, project.hasPrefix(newTaskFolderStartLocationPrefix) else {
            self.projectID = project
            self.cwd = worktree ?? Self.folder(cwd)
            return
        }
        self.projectID = nil
        self.cwd = worktree ?? Self.folder(String(project.dropFirst(newTaskFolderStartLocationPrefix.count)))
    }

    /// The host starts in its default folder without a `cwd`. It would take `~` for a folder of that name.
    private static func folder(_ path: String?) -> String? {
        guard let path = path?.trimmedNonEmpty, !["~", "~/", "~\\"].contains(path) else { return nil }
        return path
    }

    func apply(to params: inout [String: Any]) {
        params.removeValue(forKey: "projectId")
        params.removeValue(forKey: "cwd")
        if let projectID { params["projectId"] = projectID }
        if let cwd { params["cwd"] = cwd }
    }
}

extension LiveGoatCoreClient {
    /// The command with a project and a folder the computer understands, or nil when it has them already. Drafts and queued
    /// tasks of earlier builds hold paths such as `~/project`, and only the computer knows where that is.
    func placedStart(_ params: [String: Any], transportEnvironmentID: String) async throws -> [String: Any]? {
        let project = params["projectId"] as? String, folder = params["cwd"] as? String
        let worktree = (params["workspaceStrategy"] as? [String: Any])?["worktreePath"] as? String
        let place = StartThreadPlace(projectID: project, cwd: folder, worktreePath: worktree)
        let startsAtHome = place.cwd.map { $0.hasPrefix("~/") || $0.hasPrefix("~\\") } ?? false
        guard startsAtHome || place.projectID != project || place.cwd != folder else { return nil }
        var placed = params
        place.apply(to: &placed)
        if startsAtHome, let path = place.cwd {
            // A computer shows its folders to a phone only over their own connection.
            guard params["machine"] == nil else { throw GoatCoreError.rpcFailure(message: NewTaskFolderBrowserL10n.homeUnknown()) }
            placed["cwd"] = try await fullPath(of: path, transportEnvironmentID: transportEnvironmentID)
        }
        return placed
    }

    private func fullPath(of folder: String, transportEnvironmentID: String) async throws -> String {
        let listing: ProjectFolderListing
        do {
            listing = try await LiveProjectFolderBrowsingClient(client: self)
                .browse(environmentID: transportEnvironmentID, partialPath: folderEnsureDirectoryPath(folder))
        } catch let failure as ProjectFolderBrowseFailure where failure.pathMissing {
            throw GoatCoreError.rpcFailure(message: NewTaskFolderBrowserL10n.missing(folder))
        }
        guard splitAbsolutePath(listing.parentPath) != nil else {
            throw GoatCoreError.rpcFailure(message: NewTaskFolderBrowserL10n.unreadable())
        }
        return normalizeProjectPathForDispatch(listing.parentPath)
    }
}
