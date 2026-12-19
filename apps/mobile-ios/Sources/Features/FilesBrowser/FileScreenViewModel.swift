import Foundation
import Observation

/// Screen state for RN `ThreadFilesRouteScreen.tsx:100-118,203-225`.
@Observable @MainActor
final class FileScreenViewModel {
    enum Action: Equatable { case preview, source, wordWrap, selectText, copyPath, copyContents, copyPreview, refresh }
    enum State { case loading, directory, content(GoatFileContent), image(Data), failed(String) }
    let scope: FilesScope
    /// The route's context, so a folder opened here pushes its files through the navigator.
    let context: GoatFilesContext?
    let client: any GoatCoreClientProtocol
    let path: String
    let presentation: FilePresentation
    var mode: FilePresentation.Mode
    var state: State = .loading
    /// RN keeps word wrap in the appearance preferences (`appearance.codeWordBreak`, `ThreadFilesRouteScreen.tsx:779`),
    /// so it carries to every file and to Settings > Appearance.
    var wordWrap: Bool {
        didSet { preferences.update { $0.codeWordBreak = wordWrap } }
    }
    @ObservationIgnored private let preferences: SettingsPreferences
    var selectingText = false
    var imageRevision = 0
    var imagePresented = false

    /// RN `WorkspaceFileImagePreview.tsx:43-57,80`: only a rendered image opens the viewer.
    func openImage() {
        if case .image = state { imagePresented = true }
    }

    func closeImage() { imagePresented = false }

    /// A path that turned out to be a folder: the Files browser for that folder, titled Files with the folder path
    /// as its subtitle (RN passes the directory as `projectName`, `ThreadFilesRouteScreen.tsx:906-933`).
    func directoryBrowser() -> FilesBrowserViewModel {
        let browser: FilesBrowserViewModel
        if let context {
            browser = FilesBrowserViewModel(
                context: GoatFilesContext(
                    environmentId: context.environmentId,
                    threadId: context.threadId,
                    projectId: context.projectId,
                    cwd: context.cwd,
                    projectName: path
                ),
                client: client
            )
        } else {
            browser = FilesBrowserViewModel(scope: scope, client: client)
        }
        browser.currentDirectoryPath = path
        return browser
    }

    /// The Markdown preview's blocks. RN `FileMarkdownPreview` omits `preserveSoftBreaks`, so a single newline inside a
    /// paragraph reads as a space (`FileMarkdownPreview.tsx`, compare `AssistantReader.tsx:61`).
    var markdownBlocks: [MarkdownBlock] {
        guard case .content(let file) = state else { return [] }
        return MarkdownBlockParser.parseCached(file.contents, preserveSoftBreaks: false)
    }

    init(
        scope: FilesScope,
        client: any GoatCoreClientProtocol,
        path: String,
        line: Int?,
        context: GoatFilesContext? = nil,
        preferences: SettingsPreferences = .app
    ) {
        self.scope = scope
        self.context = context
        self.client = client
        self.preferences = preferences
        wordWrap = preferences.document.resolvedCodeWordBreak
        self.path = path
        presentation = FilePresentation(path: path, line: line)
        mode = presentation.mode
    }

    /// RN `ThreadFilesRouteScreen.tsx:751-824,851-859` selects actions from the current state.
    var actions: [Action] {
        var result: [Action] = []
        if presentation.hasModeSwitch { result += [.preview, .source] }
        if mode == .source {
            result.append(.wordWrap)
            if case .content = state { result.append(.selectText) }
        }
        result.append(.copyPath)
        if case .content(let file) = state { result.append(file.truncated ? .copyPreview : .copyContents) }
        if presentation.isImage { result.append(.refresh) }
        return result
    }

    func load() async {
        state = .loading
        do {
            if try await client.fileKind(scope: scope, path: path) == .directory {
                state = .directory
            } else if presentation.isImage {
                let url = try await client.fileAssetURL(scope: scope, path: path)
                if url.isFileURL {
                    state = .image(try Data(contentsOf: url))
                } else {
                    let (data, response) = try await URLSession.shared.data(from: url)
                    guard let http = response as? HTTPURLResponse, (200..<300).contains(http.statusCode) else {
                        throw GoatCoreError.rpcFailure(message: "Image could not be loaded.")
                    }
                    state = .image(data)
                }
            } else {
                state = .content(try await client.loadFileContent(scope: scope, path: path))
            }
        } catch { state = .failed(error.localizedDescription) }
    }
}
