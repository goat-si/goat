import Foundation
import Observation
import UniformTypeIdentifiers

/// Screen state for RN `ThreadFilesRouteScreen.tsx:100-118,203-225`.
@Observable @MainActor
final class FileScreenViewModel {
    enum Action: Equatable {
        case preview, source, edit, find, goToLine, wordWrap, selectText, copyPath, copyContents, copyPreview
        case openPDF, openSafari, quickLook, share, refresh
    }
    /// `document` is a file that is not text, downloaded for Quick Look and the share sheet.
    enum State { case loading, directory, content(GoatFileContent), image(Data), asset(URL), document(URL), failed(String) }
    let scope: FilesScope
    /// The route's context, so a folder opened here pushes its files through the navigator.
    let context: GoatFilesContext?
    let client: any GoatCoreClientProtocol
    let path: String
    private(set) var presentation: FilePresentation
    var mode: FilePresentation.Mode
    var state: State = .loading
    /// Cached syntax-highlighted lines for `.content`, invalidated on content load to avoid re-tokenizing on every SwiftUI body pass.
    private(set) var cachedSourceTokens: [[SourceSyntaxToken]] = []
    /// RN keeps word wrap in the appearance preferences (`appearance.codeWordBreak`, `ThreadFilesRouteScreen.tsx:779`),
    /// so it carries to every file and to Settings > Appearance.
    var wordWrap: Bool {
        didSet { preferences.update { $0.codeWordBreak = wordWrap } }
    }
    @ObservationIgnored private let preferences: SettingsPreferences
    var codeFontSize: Double { Double(preferences.document.resolvedCodeFontSize) }
    @ObservationIgnored let filesStore = RustFilesStoreBridge()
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
    /// Quick Look and the share sheet for a downloaded file that has no media actions.
    @ObservationIgnored private(set) lazy var document = FileDocumentActions(source: mediaSource(), platform: platform) { [weak self] in
        guard let self else { throw CancellationError() }
        if let url = self.assetURL { return url }
        return try await self.resolveAssetURL()
    }
    @ObservationIgnored private let platform: FileMediaActionsPlatform
    /// The text on screen as the host sent it, with the version a save has to name.
    private(set) var loadedFile: GoatEditableFile?
    var canWriteFiles = false
    var editor: FileEditModel?
    @ObservationIgnored let drafts: FileDraftStore
    var find: FileFindModel?
    /// Lines chosen for a comment.
    var lineSelection: ClosedRange<Int>?
    @ObservationIgnored var lineSelectionAnchor: Int?
    /// Grows with every request to show a line, so asking for the same line again scrolls again.
    var scrollRequest = 0
    /// Where the links of a preview start from.
    var place = GoatWorkspacePlace()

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

    /// RN `fileHeaderSubtitle(projectName, relativePath)` (`ThreadFilesRouteScreen.tsx:947`):
    /// e.g. `"goat-mobile-demo"` for `README.md` or `"goat-mobile-demo · src"` for `src/pairing.ts`.
    var headerSubtitle: String {
        let project: String? = {
            if let name = context?.projectName?.trimmingCharacters(in: .whitespacesAndNewlines), !name.isEmpty {
                return name
            }
            if let cwd = (context?.cwd ?? scope.cwd)?.trimmingCharacters(in: .whitespacesAndNewlines), !cwd.isEmpty {
                let parts = cwd.replacingOccurrences(of: "\\", with: "/").split(separator: "/").map(String.init)
                return parts.last
            }
            return nil
        }()
        let subtitle = FilePresentation.headerSubtitle(projectName: project, relativePath: path)
        return subtitle.isEmpty ? path : subtitle
    }

    /// The Markdown preview's blocks. RN `FileMarkdownPreview` omits `preserveSoftBreaks`, so a single newline inside a
    /// paragraph reads as a space (`FileMarkdownPreview.tsx`, compare `AssistantReader.tsx:61`), and masks leading YAML frontmatter.
    var markdownBlocks: [MarkdownBlock] {
        guard case .content(let file) = state else { return [] }
        return MarkdownBlockParser.parseCached(
            FilePresentation.maskMarkdownFrontmatter(file.contents),
            preserveSoftBreaks: false
        )
    }

    init(
        scope: FilesScope,
        client: any GoatCoreClientProtocol,
        path: String,
        line: Int?,
        context: GoatFilesContext? = nil,
        preferences: SettingsPreferences = .app,
        platform: FileMediaActionsPlatform = .live,
        drafts: FileDraftStore? = nil
    ) {
        let drafts = drafts ?? .shared
        self.scope = scope
        self.context = context
        self.client = client
        self.preferences = preferences
        self.platform = platform
        self.drafts = drafts
        wordWrap = preferences.document.resolvedCodeWordBreak
        self.path = path
        let presentation = FilePresentation(path: path, line: line)
        self.presentation = presentation
        mode = presentation.mode
        editor = drafts.editor(scope: scope, path: path, client: client as? any GoatWorkspaceFilesClientProtocol)
        // The editor hides the preview, and the text that was saved is shown as text.
        if editor != nil { mode = .source }
    }

    /// A new line for the open file: the screen scrolls to it, and a mode chosen for the old line resets to the new
    /// line's default (RN `modeTarget` includes the line, `ThreadFilesRouteScreen.tsx:585-593`). The loaded file stays.
    func showLine(_ line: Int?) {
        let next = FilePresentation(path: path, line: line)
        guard next.line != presentation.line else { return }
        presentation = next
        mode = next.mode
        scrollRequest += 1
    }

    /// Go to line: shows the text whatever the mode was, at a line the file has.
    func goToLine(_ line: Int) {
        presentation = FilePresentation(path: path, line: min(max(1, line), max(1, sourceLineCount)))
        mode = .source
        scrollRequest += 1
    }

    var sourceLineCount: Int { cachedSourceTokens.count }
    var sourceLines: [String] { cachedSourceTokens.map { $0.map(\.text).joined() } }

    /// RN `ThreadFilesRouteScreen.tsx:751-824,851-859` selects actions from the current state.
    var actions: [Action] {
        var result: [Action] = []
        if presentation.canToggleMode { result += [.preview, .source] }
        if canEdit { result.append(.edit) }
        if case .content = state { result += [.find, .goToLine] }
        if mode == .source {
            result.append(.wordWrap)
            if case .content = state { result.append(.selectText) }
        }
        if mediaActions == nil { result.append(.copyPath) }
        if case .content(let file) = state { result.append(file.truncated ? .copyPreview : .copyContents) }
        if presentation.isPDF && assetURL != nil { result.append(.openPDF) }
        result += documentLinkActions
        if mode == .preview && (presentation.isImage || presentation.isBrowser || presentation.isVideo || presentation.isAudio) {
            result.append(.refresh)
        }
        return result
    }

    /// Safari opens web addresses only. A file that was downloaded to this phone goes to Quick Look and the share sheet.
    private var documentLinkActions: [Action] {
        if case .document = state { return [.quickLook, .share] }
        guard presentation.isBrowser, let assetURL else { return [] }
        if FileNavigationPolicy.allowsExternal(assetURL.absoluteString) { return [.openSafari] }
        guard assetURL.isFileURL else { return [] }
        // Open PDF is Quick Look already.
        return presentation.isPDF ? [.share] : [.quickLook, .share]
    }

    /// The machine's name for the disconnected notice (RN `environment.presentation.entry.target.label`,
    /// `WorkspaceFilePreviewError.tsx:30`); RN falls back to "Environment".
    var environmentLabel = "Environment" { didSet { hasExplicitEnvironmentLabel = true } }
    private(set) var hasExplicitEnvironmentLabel = false

    /// RN `retryConnection` (`WorkspaceFilePreviewError.tsx:20-24`): Retry now asks the machine to reconnect and
    /// retries the preview at the same time; the preview's own result shows whether it worked.
    func retryConnection() async {
        let machine = scope.environmentId
        if !machine.isEmpty {
            Task { [client] in _ = try? await client.reconnectMachine(id: machine) }
        }
        await retryPreview()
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
        // RN starts from the session's read grant; `load` reads it from the host before the menu offers the actions.
        return FileMediaActionsModel(
            source: mediaSource(),
            canReadMedia: false,
            loadData: { [weak self] in
                guard let self else { throw CancellationError() }
                return try await self.mediaData()
            },
            readAccess: { [weak self] in await self?.readGranted() ?? false }
        )
    }

    private func mediaSource() -> FileMediaActionsSource {
        let ext = (path as NSString).pathExtension
        let mime = UTType(filenameExtension: ext)?.preferredMIMEType ?? "application/octet-stream"
        // RN `mediaFileReference(resource.path, cwd)`: Copy relative path only for a file inside the workspace root.
        let reference = FileMediaReference.reference(
            path: FileMediaReference.resolvedPath(path, workspaceRoot: scope.cwd),
            workspaceRoot: scope.cwd
        )
        return FileMediaActionsSource(
            name: (path as NSString).lastPathComponent,
            mimeType: mime,
            fullPath: reference.path,
            relativePath: reference.relativePath,
            environmentId: scope.environmentId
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

    /// Shows text that was just read or saved. A read still on its way is older, so its answer is dropped.
    func showText(_ file: GoatEditableFile) {
        loadGeneration += 1
        loadedFile = file
        _ = filesStore.cacheFilePreview(
            path: path, content: file.contents, isBinary: false, totalBytes: UInt64(file.contents.utf8.count)
        )
        cachedSourceTokens = SourceCodeSyntaxHighlighter.tokenizeLines(
            file.contents, language: SourceSyntaxLanguage.detect(path: path)
        )
        // Lines moved, so a choice made on the old text may point at other lines now.
        if let lineSelection, lineSelection.upperBound > cachedSourceTokens.count { clearLineSelection() }
        find?.update(lines: sourceLines)
        state = .content(GoatFileContent(contents: file.contents, truncated: file.truncated))
    }

    /// The host names a binary file as such only in the refusal of a text read, which the plain read turns into a sentence.
    private func readText() async throws -> GoatEditableFile {
        if let filesClient = client as? any GoatWorkspaceFilesClientProtocol {
            return try await filesClient.readTextFile(scope: scope, path: path)
        }
        let file = try await client.loadFileContent(scope: scope, path: path)
        return GoatEditableFile(contents: file.contents, truncated: file.truncated)
    }

    /// A file missing from its folder's list is read as text to learn its kind, and a binary one is refused there.
    private func resolveKind() async throws -> FileEntryKind {
        do {
            return try await client.fileKind(scope: scope, path: path)
        } catch let error where !(error is CancellationError) && client is any GoatWorkspaceFilesClientProtocol {
            return .file
        }
    }

    /// Pull-to-refresh for `.content` views: keeps the ScrollView mounted while reloading so SwiftUI's
    /// `.refreshable` task is never cancelled by swapping in a loading spinner, and ignores `CancellationError`.
    func refresh() async {
        await load(preservingContent: true)
    }

    func load(preservingContent: Bool = false) async {
        loadGeneration += 1
        let generation = loadGeneration
        func current() -> Bool { generation == loadGeneration }
        let keepContent: Bool = {
            guard preservingContent, case .content = state else { return false }
            return true
        }()
        if !keepContent {
            state = .loading
            cachedSourceTokens = []
            loadedFile = nil
            assetFailure = nil
            assetURL = nil
        }
        let needsAsset = presentation.isVideo || presentation.isAudio ||
            (mode == .preview && (presentation.isImage || presentation.isBrowser))
        do {
            let kind = try await resolveKind()
            guard current() else { return }
            if kind == .directory {
                cachedSourceTokens = []
                state = .directory
            } else if needsAsset {
                // RN builds the media source once metadata resolves, before and regardless of the URL mint
                // (`ThreadFilesRouteScreen.tsx:636-668`, `workspaceFileAssetUrl.ts:20-50`), so the path copies stay
                // available while the URL is pending or failed.
                if mediaActions == nil { mediaActions = makeMediaActions() }
                if let media = mediaActions {
                    // Every load refreshes the grant; a superseded load leaves the newer value alone.
                    let granted = await readGranted()
                    guard current() else { return }
                    media.canReadMedia = granted
                }
                let url = FileAssetState.revised(try await client.fileAssetURL(scope: scope, path: path), revision: previewRevision)
                guard current() else { return }
                assetURL = url
                cachedSourceTokens = []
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
                // RN resolves a browser file's asset URL in either mode (`ThreadFilesRouteScreen.tsx:636-649`), so Open in
                // Safari and Open PDF stay in Source, even when the text itself cannot be read (a PDF). The text does not
                // depend on it and RN runs the two reads independently (`:596-613,636-648`); without a URL RN simply
                // omits those two actions (`:826-849`).
                let asset: Task<URL?, Never>? = presentation.isBrowser
                    ? Task { [client, scope, path] in try? await client.fileAssetURL(scope: scope, path: path) }
                    : nil
                let content: GoatEditableFile
                do {
                    content = try await readText()
                } catch let refusal as GoatFileRefusal where refusal.isBinary && !presentation.isBrowser {
                    guard current() else { return }
                    let url = try await resolveAssetURL()
                    guard current() else { return }
                    loadedFile = nil
                    cachedSourceTokens = []
                    assetURL = url
                    state = .document(url)
                    return
                } catch {
                    if let url = await asset?.value, current() { assetURL = FileAssetState.revised(url, revision: previewRevision) }
                    throw error
                }
                guard current() else { return }
                showText(content)
                let shown = loadGeneration
                if let url = await asset?.value {
                    guard shown == loadGeneration else { return }
                    assetURL = FileAssetState.revised(url, revision: previewRevision)
                }
            }
        } catch is CancellationError {
            // Pull-to-refresh cancellation must not overwrite already-loaded content with an error screen.
            return
        } catch {
            guard current() else { return }
            if needsAsset { assetFailure = FileAssetState.failure(error) }
            if !keepContent {
                cachedSourceTokens = []
                state = .failed(error.localizedDescription)
            }
            // A failed reload still asks the grant, so a revoked one never leaves Copy image and Save or share enabled.
            if let media = mediaActions {
                let granted = await readGranted()
                guard current() else { return }
                media.canReadMedia = granted
            }
        }
    }
}
