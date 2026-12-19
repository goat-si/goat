import Foundation
import Observation
import UniformTypeIdentifiers

/// Screen state for RN `ThreadFilesRouteScreen.tsx:100-118,203-225`.
@Observable @MainActor
final class FileScreenViewModel {
    enum Action: Equatable { case preview, source, wordWrap, selectText, copyPath, copyContents, copyPreview, openPDF, openSafari, refresh }
    enum State { case loading, directory, content(GoatFileContent), image(Data), asset(URL), failed(String) }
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
    var previewRevision = 0
    var assetFailure: FileAssetState.Failure?
    var assetURL: URL?
    var pdfPresented = false
    /// RN `mediaSource` + `useMediaActions` (`ThreadFilesRouteScreen.tsx:655-668,791-816`): images and videos get the
    /// media actions (Copy full path, Copy relative path, Copy image, Save or share) in place of Copy path.
    private(set) var mediaActions: FileMediaActionsModel?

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
        if presentation.canToggleMode { result += [.preview, .source] }
        if mode == .source {
            result.append(.wordWrap)
            if case .content = state { result.append(.selectText) }
        }
        if mediaActions == nil { result.append(.copyPath) }
        if case .content(let file) = state { result.append(file.truncated ? .copyPreview : .copyContents) }
        if presentation.isPDF && assetURL != nil { result.append(.openPDF) }
        if presentation.isBrowser && assetURL != nil { result.append(.openSafari) }
        if mode == .preview && (presentation.isImage || presentation.isBrowser || presentation.isVideo || presentation.isAudio) {
            result.append(.refresh)
        }
        return result
    }

    func retryPreview() async {
        previewRevision += 1
        await load()
    }

    /// The video player re-resolves the asset URL on each play (RN `MediaVideoPlayer.tsx` `resolvePlaybackUri`).
    func resolveAssetURL() async throws -> URL {
        FileAssetState.revised(try await client.fileAssetURL(scope: scope, path: path), revision: previewRevision)
    }

    private func makeMediaActions() -> FileMediaActionsModel? {
        guard presentation.isImage || presentation.isVideo else { return nil }
        let ext = (path as NSString).pathExtension
        let mime = UTType(filenameExtension: ext)?.preferredMIMEType ?? "application/octet-stream"
        let full = scope.cwd.map { ($0 as NSString).appendingPathComponent(path) } ?? path
        let source = FileMediaActionsSource(
            name: (path as NSString).lastPathComponent,
            mimeType: mime,
            fullPath: full,
            relativePath: path,
            environmentId: scope.environmentId
        )
        // RN starts from the session's read grant; `load` reads it from the host before the menu offers the actions.
        return FileMediaActionsModel(
            source: source,
            canReadMedia: false,
            loadData: { [weak self] in
                guard let self else { throw CancellationError() }
                return try await self.mediaData()
            },
            readAccess: { [weak self] in await self?.readGranted() ?? false }
        )
    }

    /// The media file's bytes for Copy image and Save or share; the model asks the read grant before and after.
    func mediaData() async throws -> Data {
        let url = try await resolveAssetURL()
        return url.isFileURL ? try Data(contentsOf: url) : try await URLSession.shared.data(from: url).0
    }

    private func readGranted() async -> Bool {
        (try? await client.canReadFiles(scope: scope)) ?? false
    }

    /// Each load supersedes the one before; a load that finishes after a newer one started leaves no trace.
    private(set) var loadGeneration = 0

    func load() async {
        loadGeneration += 1
        let generation = loadGeneration
        func current() -> Bool { generation == loadGeneration }
        state = .loading
        assetFailure = nil
        assetURL = nil
        let needsAsset = presentation.isVideo || presentation.isAudio ||
            (mode == .preview && (presentation.isImage || presentation.isBrowser))
        do {
            let kind = try await client.fileKind(scope: scope, path: path)
            guard current() else { return }
            if kind == .directory {
                state = .directory
            } else if needsAsset {
                let url = FileAssetState.revised(try await client.fileAssetURL(scope: scope, path: path), revision: previewRevision)
                guard current() else { return }
                assetURL = url
                if mediaActions == nil { mediaActions = makeMediaActions() }
                if let media = mediaActions {
                    // Every load refreshes the grant; a superseded load leaves the newer value alone.
                    let granted = await readGranted()
                    guard current() else { return }
                    media.canReadMedia = granted
                }
                if presentation.isBrowser || presentation.isSVG || presentation.isAudio || presentation.isVideo {
                    state = .asset(url)
                } else if url.isFileURL {
                    state = .image(try Data(contentsOf: url))
                } else {
                    let (data, response) = try await URLSession.shared.data(from: url)
                    guard current() else { return }
                    guard let http = response as? HTTPURLResponse, (200..<300).contains(http.statusCode) else {
                        throw GoatCoreError.rpcFailure(message: "Image could not be loaded.")
                    }
                    state = .image(data)
                }
            } else {
                let content = try await client.loadFileContent(scope: scope, path: path)
                guard current() else { return }
                state = .content(content)
            }
        } catch {
            guard current() else { return }
            if needsAsset { assetFailure = FileAssetState.failure(error) }
            state = .failed(error.localizedDescription)
        }
    }
}
