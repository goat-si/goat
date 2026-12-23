import SwiftUI

/// Where a link or image in a workspace Markdown file points (RN FileMarkdownPreview.tsx and resolveMarkdownFileLinkPath).
enum FileLinkPath {
    /// The path to ask the host for: inside the workspace where that is known, else absolute. Nil when the link climbs out
    /// of a folder whose own place is unknown.
    static func resolve(_ target: String, inFile file: String, workspaceRoot: String?) -> String? {
        let target = target.replacingOccurrences(of: "\\", with: "/")
        let root = workspaceRoot.map { $0.replacingOccurrences(of: "\\", with: "/") }.flatMap(trimmedRoot)
        guard !target.isEmpty else { return nil }
        if target.hasPrefix("~/") { return target.split(separator: "/").contains("..") ? nil : target }
        if isAbsolute(target) { return relative(target, to: root) }
        let file = file.replacingOccurrences(of: "\\", with: "/")
        let folder = file.lastIndex(of: "/").map { String(file[..<$0]) } ?? ""
        if !isAbsolute(file), !file.hasPrefix("~/"), let inside = normalized(folder + "/" + target) { return inside }
        let base = isAbsolute(file) ? folder : root.map { folder.isEmpty ? $0 : "\($0)/\(folder)" }
        guard let base, let path = normalized(base + "/" + target) else { return nil }
        return relative(base.hasPrefix("/") ? "/" + path : path, to: root)
    }

    /// The folder relative paths of the file start from, as an absolute path.
    static func folder(ofFile file: String, workspaceRoot: String?) -> String? {
        let folder = (file as NSString).deletingLastPathComponent
        if isAbsolute(file) { return folder }
        guard let root = workspaceRoot.flatMap(trimmedRoot) else { return nil }
        return folder.isEmpty ? root : "\(root)/\(folder)"
    }

    private static func trimmedRoot(_ root: String) -> String? {
        var root = root.trimmingCharacters(in: .whitespacesAndNewlines)
        while root.count > 1, root.hasSuffix("/") { root.removeLast() }
        return isAbsolute(root) ? root : nil
    }

    private static func isAbsolute(_ path: String) -> Bool {
        if path.hasPrefix("/") { return true }
        let start = path.prefix(3).map { $0 }
        return start.count == 3 && start[0].isASCII && start[0].isLetter && start[1] == ":" && "/\\".contains(start[2])
    }

    private static func relative(_ path: String, to root: String?) -> String? {
        guard let clean = normalized(path) else { return nil }
        let absolute = path.hasPrefix("/") ? "/" + clean : clean
        guard let root, absolute.hasPrefix(root + "/") else { return absolute }
        return String(absolute.dropFirst(root.count + 1))
    }

    /// Without "." and "..", or nil when the path leaves its start.
    private static func normalized(_ path: String) -> String? {
        var segments: [Substring] = []
        for segment in path.split(separator: "/") where segment != "." {
            if segment == ".." {
                guard segments.popLast() != nil else { return nil }
            } else {
                segments.append(segment)
            }
        }
        return segments.isEmpty ? nil : segments.joined(separator: "/")
    }
}

extension FileScreenViewModel {
    var workspaceRoot: String? { scope.cwd ?? place.folder }

    /// The project a pull request opens in and the folder links start from. A thread's files route names neither.
    func resolveLinkContext() async {
        guard let filesClient = client as? any GoatWorkspaceFilesClientProtocol else { return }
        place = await filesClient.workspacePlace(scope: scope)
    }

    private var linkProjectID: String? {
        [scope.projectId, place.projectID].compactMap { $0?.trimmingCharacters(in: .whitespacesAndNewlines) }
            .first { !$0.isEmpty }
    }

    /// The route of a link to another file, at its line.
    func fileRoute(link: String, line: Int?) -> GoatRoute? {
        guard let target = FileLinkPath.resolve(link, inFile: path, workspaceRoot: workspaceRoot) else { return nil }
        let files = context ?? GoatFilesContext(
            environmentId: scope.environmentId, threadId: scope.threadId, projectId: scope.projectId, cwd: scope.cwd
        )
        return .threadFile(files, path: target, line: line)
    }

    /// The app's own screen for a web link, when it has one: a pull or merge request.
    func appRoute(web url: URL) -> GoatRoute? {
        guard let linkProjectID, !scope.environmentId.isEmpty else { return nil }
        return PullRequestLinkParser.route(
            fromURL: url.absoluteString, environmentId: scope.environmentId, projectId: linkProjectID, threadId: scope.threadId
        )
    }

    /// Which computer and project the file's links belong to.
    var webLinkContext: InAppWebLinkContext? {
        guard !scope.environmentId.isEmpty else { return nil }
        return InAppWebLinkContext(environmentID: scope.environmentId, projectID: linkProjectID, threadID: scope.threadId)
    }

    var markdownFolder: String? { FileLinkPath.folder(ofFile: path, workspaceRoot: workspaceRoot) }

    /// Loads an image or video the file shows. Nil while no computer can serve one, and then its description is shown.
    var linkedMediaLoader: (@MainActor @Sendable (String) async throws -> URL)? {
        guard client.canLoadWorkspaceMedia else { return nil }
        return { [client, scope, path, workspaceRoot] source in
            guard let target = FileLinkPath.resolve(source, inFile: path, workspaceRoot: workspaceRoot) else {
                throw GoatCoreError.rpcFailure(message: FilesL10n.text("This file is outside the workspace.", ko: "작업 공간 밖에 있는 파일이에요."))
            }
            return try await client.fileAssetURL(scope: scope, path: target)
        }
    }
}

/// Links in a file's preview: other files, pull requests, issues and links into the app open in the app, everything else where
/// the screen around it opens links.
struct FilePreviewLinks: ViewModifier {
    @Environment(\.openURL) private var openURL
    @Environment(\.goatOpenWebLink) private var openWebLink
    @Environment(GoatNavigator.self) private var navigator: GoatNavigator?
    let viewModel: FileScreenViewModel

    func body(content: Content) -> some View {
        content
            .environment(\.goatOpenFeedFile, openFile)
            .environment(\.threadWorkspaceMediaLoader, viewModel.linkedMediaLoader)
            .environment(\.threadWorkspaceRoot, viewModel.markdownFolder)
            .environment(\.openURL, OpenURLAction { url in
                if SettingsPreferences.app.document.resolvedPullRequestLinksOpenInApp, let navigator,
                   let route = viewModel.appRoute(web: url), navigator.canOpen(.pullRequest), navigator.navigate(route) {
                    return .handled
                }
                if openWebLink?(url, viewModel.webLinkContext) == true { return .handled }
                openURL(url)
                return .handled
            })
    }

    private var openFile: (@MainActor @Sendable (String, Int?) -> Void)? {
        guard let navigator, navigator.canOpen(.threadFile) else { return nil }
        return { [viewModel] link, line in
            if let route = viewModel.fileRoute(link: link, line: line) { navigator.navigate(route) }
        }
    }
}
