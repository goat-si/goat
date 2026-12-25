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

    /// The host starts in the home folder without a `cwd`.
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
    /// tasks of earlier builds hold paths such as `~/project`. The thread gets the full path when the computer tells it to this
    /// phone. Otherwise the path goes out as it is, and the computer that runs the thread expands it (`home_path.rs`).
    func placedStart(_ params: [String: Any], transportEnvironmentID: String) async throws -> [String: Any]? {
        let project = params["projectId"] as? String, folder = params["cwd"] as? String
        let worktree = (params["workspaceStrategy"] as? [String: Any])?["worktreePath"] as? String
        let place = StartThreadPlace(projectID: project, cwd: folder, worktreePath: worktree)
        let startsAtHome = place.cwd.map { $0.hasPrefix("~/") || $0.hasPrefix("~\\") } ?? false
        // A queued start that has no such ID may have reached the computer already, and is repeated word for word.
        guard startsAtHome || project?.hasPrefix(newTaskFolderStartLocationPrefix) == true else { return nil }
        var placed = params
        place.apply(to: &placed)
        // A computer shows its folders to a phone only over their own connection (`phone_policy.rs`).
        if startsAtHome, params["machine"] == nil, let path = place.cwd {
            placed["cwd"] = try await fullPath(of: path, transportEnvironmentID: transportEnvironmentID)
        }
        return placed
    }

    private func fullPath(of folder: String, transportEnvironmentID: String) async throws -> String {
        let listing: ProjectFolderListing
        do {
            listing = try await LiveProjectFolderBrowsingClient(client: self)
                .browse(environmentID: transportEnvironmentID, partialPath: folderEnsureDirectoryPath(folder))
        } catch let failure as ProjectFolderBrowseFailure {
            if failure.isRefusal { return folder }
            if failure.pathMissing { throw GoatCoreError.rpcFailure(message: NewTaskFolderBrowserL10n.missing(folder)) }
            throw GoatCoreError.rpcFailure(message: failure.message.trimmedNonEmpty ?? NewTaskFolderBrowserL10n.unreadable())
        }
        guard splitAbsolutePath(listing.parentPath) != nil else {
            throw GoatCoreError.rpcFailure(message: NewTaskFolderBrowserL10n.unreadable())
        }
        return normalizeProjectPathForDispatch(listing.parentPath)
    }
}

extension ProjectFolderBrowseFailure {
    /// The computer does not show its folders to this phone at all, whichever folder is asked for.
    var isRefusal: Bool { ["not_authorized", "unknown_frame", "bad_frame", "unsupported"].contains(failure) }
}
