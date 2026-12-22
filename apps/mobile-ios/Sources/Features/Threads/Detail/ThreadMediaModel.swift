import Foundation
import UniformTypeIdentifiers

/// The kind of media a path names, by extension (RN `resolveMarkdownMediaPreview`, `lib/markdownMedia.ts:38-86`, with the
/// extension lists of `packages/goat2-client/src/shared/mediaPreview.ts:27-70` and `video.ts:3-11`). Images, video, PDF and
/// audio open the media viewer (PDF and audio through the Files lane's `FilePdfPreview` and `FileAudioPreview`), anything
/// else is a file. A document (CSV, TSV, Office) is a media kind only behind a direct URL (`web(path:)`): in the workspace RN
/// treats it as a plain file (`markdownMedia.ts:79-86`).
enum ThreadMediaKind: Equatable {
    case image, video, pdf, audio, document, file

    private static let imageExtensions: Set<String> = ["avif", "bmp", "gif", "ico", "heic", "heif", "jpeg", "jpg", "png", "svg", "tif", "tiff", "webp"]
    private static let videoExtensions: Set<String> = ["avi", "m4v", "mkv", "mov", "mp4", "ogv", "webm"]
    private static let audioExtensions: Set<String> = ["mp3", "wav", "ogg", "oga", "flac", "aac", "m4a", "opus", "aiff", "webm-audio", "weba"]
    /// RN `DOCUMENT_MIME_TYPES` without PDF (`lib/markdownMedia.ts:26-36`).
    private static let documentExtensions: Set<String> = ["csv", "tsv", "doc", "docx", "xls", "xlsx", "ppt", "pptx"]
    /// RN kinds the native viewer cannot draw yet: SVG and icon images (`AsyncImage` decodes neither) and video containers
    /// AVFoundation does not play. Behind a direct URL an SVG is downloaded and draws through `ThreadSafeSVG`, and an icon
    /// draws in the Files lane's web view.
    private static let withoutNativePreview: Set<String> = ["svg", "ico", "avi", "mkv", "ogv"]
    /// Images the Files lane's web view draws for the viewer (`FileWebPreview`, which loads only http(s) URLs). That view runs
    /// scripts, so an SVG never goes there.
    static let webViewImageExtensions: Set<String> = ["ico"]

    init(path: String) {
        let ext = Self.fileExtension(path)
        if Self.imageExtensions.contains(ext) {
            self = .image
        } else if Self.videoExtensions.contains(ext) {
            self = .video
        } else if ext == "pdf" {
            self = .pdf
        } else if Self.audioExtensions.contains(ext) {
            self = .audio
        } else {
            self = .file
        }
    }

    /// The kind of a direct URL's path: a document type is a document here, as RN's direct branch makes it.
    static func web(path: String) -> ThreadMediaKind {
        let kind = ThreadMediaKind(path: path)
        return kind == .file && documentExtensions.contains(fileExtension(path)) ? .document : kind
    }

    /// Whether the native media viewer can show this workspace path.
    static func hasNativePreview(path: String) -> Bool {
        switch ThreadMediaKind(path: path) {
        case .image, .video: !withoutNativePreview.contains(fileExtension(path))
        case .pdf, .audio, .document: true
        case .file: false
        }
    }

    /// Whether the native media viewer can show a direct URL with this path: an SVG through `ThreadSafeSVG`, an icon through
    /// the web view, documents through the Files lane's table or web view.
    static func hasNativeWebPreview(path: String) -> Bool {
        switch web(path: path) {
        case .image: true
        case .video: !withoutNativePreview.contains(fileExtension(path))
        case .pdf, .audio, .document: true
        case .file: false
        }
    }

    static func fileExtension(_ path: String) -> String {
        // The literal extension of a decoded path (RN mediaPreview.ts:77-84): link queries are gone by now, so a "?" here is
        // part of the file name.
        (path as NSString).pathExtension.lowercased()
    }
}

/// Where a workspace link in prose goes (RN `useThreadFeedMarkdown.tsx:196-260`): a media kind opens its preview, and only a
/// plain file, or any link with a line (`markdownMedia.ts:57`), opens the file screen. A media kind the native viewer cannot
/// show stays plain text; it never falls back to the file screen.
enum ThreadFeedLinkTarget: Equatable {
    case file(path: String, line: Int?)
    case media(ThreadMediaKind)
    /// Drawn as text that does not leave the app: RN previews it in the app and the native viewer for its kind is missing,
    /// or its screen cannot open here.
    case inert
    /// An ordinary web link.
    case link

    static func resolve(path: String, line: Int?, canOpenFile: Bool, canLoadMedia: Bool) -> ThreadFeedLinkTarget {
        let kind = ThreadMediaKind(path: path)
        if line == nil, kind != .file {
            return canLoadMedia && ThreadMediaKind.hasNativePreview(path: path) ? .media(kind) : .inert
        }
        return canOpenFile ? .file(path: path, line: line) : .inert
    }

    /// A direct web link (RN `resolveMarkdownMediaPreview`, `lib/markdownMedia.ts:58-120,158-185`): images (SVG and icons
    /// included), video, PDF, audio and documents (CSV, TSV, Office) open the viewer; a video container AVFoundation cannot play
    /// stays in the app as plain text; a media URL on the host's loopback address cannot be reached from the phone (RN routes
    /// it through the host, `lib/environmentMediaUri.ts:30-70`), so it stays text too. Everything else is a normal link.
    static func web(_ url: URL) -> ThreadFeedLinkTarget {
        let kind = ThreadMediaKind.web(path: url.path)
        guard kind != .file else { return .link }
        if isLoopback(url) { return .inert }
        return ThreadMediaKind.hasNativeWebPreview(path: url.path) ? .media(kind) : .inert
    }

    static func isLoopback(_ url: URL) -> Bool {
        guard let host = url.host?.lowercased().trimmingCharacters(in: CharacterSet(charactersIn: "[]")) else { return false }
        return host == "localhost" || host.hasSuffix(".localhost") || host.hasPrefix("127.") || host == "::1" || host == "0.0.0.0"
    }
}

/// One media action (RN `state/mediaActions.ts:168-236`, in RN's order).
enum ThreadMediaAction: Equatable {
    case copyFullPath(String)
    case copyRelativePath(String)
    case copyURL(String)
    case openInFileViewer(String)
    case copyImage
    case saveOrShare

    var title: String {
        switch self {
        case .copyFullPath: GoatL10n.sourceText("Copy full path", ko: "전체 경로 복사")
        case .copyRelativePath: GoatL10n.sourceText("Copy relative path", ko: "상대 경로 복사")
        case .copyURL: GoatL10n.sourceText("Copy URL", ko: "URL 복사")
        case .openInFileViewer: GoatL10n.sourceText("Open in file viewer", ko: "파일 뷰어에서 열기")
        case .copyImage: GoatL10n.sourceText("Copy image", ko: "이미지 복사")
        case .saveOrShare: GoatL10n.sourceText("Save or share", ko: "저장 또는 공유")
        }
    }

    var systemImage: String {
        switch self {
        case .copyFullPath, .copyRelativePath: "doc.on.doc"
        case .copyURL: "link"
        case .openInFileViewer: "doc.text"
        case .copyImage: "photo.on.rectangle"
        case .saveOrShare: "square.and.arrow.up"
        }
    }
}

/// One item of the media viewer: a web URL, a workspace path the client loads, or a file the app exported itself.
struct ThreadMediaItem: Identifiable, Equatable {
    enum Source: Equatable {
        case web(URL)
        case workspace(path: String)
        /// A file the app made (an exported Mermaid diagram); it has no source to copy (RN `MermaidCodeBlock.tsx:194-205`).
        case localExport(URL)
        /// A `data:` image, a kept screenshot or a remote SVG; the loader writes its bytes to a file when it is shown.
        case deferred(ThreadDeferredMediaSource)
    }

    /// What the item points at (RN `MediaReference`, `runtime/mediaReference.ts:5-58`).
    enum Reference: Equatable {
        /// `fullPath` is nil only for a relative path when the thread's workspace root is unknown.
        case file(fullPath: String?, relativePath: String?)
        case url(String)
    }

    let id: Int
    let title: String
    let source: Source
    let kind: ThreadMediaKind

    /// How the viewer draws the item: images and video itself, the rest with the Files lane's views (#6651).
    enum Page: Equatable {
        case image, video, pdf, audio
        case svg
        /// `DelimitedTableView` over the downloaded text.
        case table(delimiter: Character)
        /// `FileWebPreview`: Office documents and icon images behind a direct URL.
        case webView
    }

    var page: Page {
        let ext = ThreadMediaKind.fileExtension(pathForExtension)
        switch kind {
        case .image:
            // `ThreadSafeSVG` draws only a local file, so an SVG that was not downloaded first shows as unavailable.
            if ext == "svg" { return .svg }
            if case .web = source { return ThreadMediaKind.webViewImageExtensions.contains(ext) ? .webView : .image }
            return .image
        case .video: return .video
        case .pdf: return .pdf
        case .audio: return .audio
        case .document, .file:
            if let delimiter = filePreviewDelimiter(name: pathForExtension) { return .table(delimiter: delimiter) }
            return .webView
        }
    }

    private var pathForExtension: String {
        switch source {
        case .web(let url), .localExport(let url): url.path
        case .workspace(let path): path
        case .deferred(let source): source.fileName
        }
    }

    /// An embedded PDF, audio file, video or document shows as a file row that opens its viewer; only an image the thumbnail
    /// can decode draws one.
    var drawsAsFileRow: Bool { page != .image && page != .svg }

    /// A page that scrolls its own content (PDF, table, web page), where a vertical swipe must not close the viewer.
    var scrollsItself: Bool {
        switch page {
        case .pdf, .table, .webView, .svg: true
        case .image, .video, .audio: false
        }
    }

    /// What the loader caches by: the same image loads once whatever its position in a gallery.
    var sourceKey: String {
        switch source {
        case .web(let url): "web:" + url.absoluteString
        case .workspace(let path): "workspace:" + path
        case .localExport(let url): "local:" + url.path
        case .deferred(let source): "deferred:" + source.key
        }
    }

    /// RN resolves a relative path against the workspace root (`markdownImages.ts:26-31,80-84`) and derives the relative
    /// path of an absolute one inside it (`mediaReference.ts:33-58`).
    func reference(workspaceRoot: String?) -> Reference? {
        switch source {
        case .web(let url):
            return .url(url.absoluteString)
        case .deferred(let source):
            return source.remoteURL.map { .url($0.absoluteString) }
        case .localExport:
            return nil
        case .workspace(let path):
            let resolved = ThreadWorkspacePath.resolve(path, root: workspaceRoot)
            return .file(fullPath: resolved.fullPath, relativePath: resolved.relativePath)
        }
    }

    /// RN `MediaSourceCaption` under the viewer header: the full path or the URL.
    func caption(workspaceRoot: String?) -> String? {
        switch reference(workspaceRoot: workspaceRoot) {
        case .file(let fullPath, let relativePath): fullPath ?? relativePath
        case .url(let url): url
        case nil: nil
        }
    }

    func actions(workspaceRoot: String?, canOpenFile: Bool) -> [ThreadMediaAction] {
        var actions: [ThreadMediaAction] = []
        let reference = reference(workspaceRoot: workspaceRoot)
        switch reference {
        case .file(let fullPath, let relativePath):
            if let fullPath { actions.append(.copyFullPath(fullPath)) }
            if let relativePath { actions.append(.copyRelativePath(relativePath)) }
            if canOpenFile, let panelPath = relativePath ?? fullPath { actions.append(.openInFileViewer(panelPath)) }
        case .url(let url):
            actions.append(.copyURL(url))
        case nil:
            break
        }
        // RN copies any image but SVG (`state/mediaActions.ts:31`).
        if kind == .image, ThreadMediaKind.fileExtension(pathForExtension) != "svg" { actions.append(.copyImage) }
        actions.append(.saveOrShare)
        return actions
    }

    /// The file name a shared copy carries.
    var shareFileName: String {
        let name: String = switch source {
        case .web(let url): url.lastPathComponent.removingPercentEncoding ?? url.lastPathComponent
        case .workspace(let path): (path as NSString).lastPathComponent
        case .localExport(let url): url.lastPathComponent
        case .deferred(let source): source.fileName
        }
        let clean = name.replacingOccurrences(of: "/", with: "_").replacingOccurrences(of: ":", with: "_")
        return clean.isEmpty || clean == "/" ? (title.isEmpty ? "Image" : title) : clean
    }

    /// The viewer item for a direct web link to media or a document (RN `resolveMarkdownMediaPreview`,
    /// `lib/markdownMedia.ts:58-120,158-185`), or nil when the link stays a web link or a kind the native viewer cannot show.
    static func webPreview(for url: URL) -> ThreadMediaItem? {
        guard let scheme = url.scheme?.lowercased(), scheme == "http" || scheme == "https", url.host != nil else { return nil }
        guard case .media(let kind) = ThreadFeedLinkTarget.web(url) else { return nil }
        return ThreadMediaItem(id: 0, title: url.lastPathComponent, source: remoteSource(url), kind: kind)
    }

    private static func remoteSource(_ url: URL) -> Source {
        ThreadRemoteSVG.matches(url) ? .deferred(ThreadRemoteSVG.source(for: url)) : .web(url)
    }

    /// The viewer items for a paragraph's images, ids by position: web images always, workspace images only when the client
    /// can load workspace media. An image never becomes a file-screen destination (P5B1-04); a kind the viewer cannot draw
    /// keeps its alt text.
    static func gallery(_ images: [ThreadMarkdownImage], canLoadWorkspace: Bool) -> [ThreadMediaItem] {
        images.enumerated().compactMap { offset, image in item(image, id: offset, canLoadWorkspace: canLoadWorkspace) }
    }

    /// The viewer's gallery when `selected` is tapped: the message's images in order, each source once, videos left out,
    /// and the tapped image kept (first when the group lacks it); a tapped video opens alone (RN `filePreviewGallery`,
    /// `lib/filePreviewGallery.ts:38-51`, over `messageImageGallery`). Nil when the tapped image cannot open.
    static func viewerGallery(
        selected: ThreadMarkdownImage, group: [ThreadMarkdownImage], canLoadWorkspace: Bool
    ) -> (items: [ThreadMediaItem], index: Int)? {
        guard let tapped = item(selected, id: 0, canLoadWorkspace: canLoadWorkspace) else { return nil }
        guard tapped.kind == .image else { return ([tapped], 0) }
        var seen = Set<String>()
        var members: [ThreadMediaItem] = []
        for image in group {
            guard let member = item(image, id: 0, canLoadWorkspace: canLoadWorkspace), member.kind == .image,
                  seen.insert(member.sourceKey).inserted else { continue }
            members.append(member.sourceKey == tapped.sourceKey ? tapped : member)
        }
        if !seen.contains(tapped.sourceKey) { members.insert(tapped, at: 0) }
        let items = members.enumerated().map { offset, member in
            ThreadMediaItem(id: offset, title: member.title, source: member.source, kind: member.kind)
        }
        let index = items.firstIndex { $0.sourceKey == tapped.sourceKey } ?? 0
        return (items, index)
    }

    private static func item(_ image: ThreadMarkdownImage, id: Int, canLoadWorkspace: Bool) -> ThreadMediaItem? {
        if ThreadDataImage.isDataURL(image.source) {
            return ThreadDataImage.mediaSource(image.source, contentID: image.contentID).map {
                ThreadMediaItem(id: id, title: image.alt, source: .deferred($0), kind: .image)
            }
        }
        if let url = image.webURL {
            // A host loopback address is not reachable from the phone; the embed shows its alt text.
            if ThreadFeedLinkTarget.isLoopback(url) { return nil }
            let kind = ThreadMediaKind.web(path: url.path)
            switch kind {
            case .file: return ThreadMediaItem(id: id, title: image.alt, source: .web(url), kind: .image)
            case .image, .video, .pdf, .audio, .document:
                return ThreadMediaKind.hasNativeWebPreview(path: url.path)
                    ? ThreadMediaItem(id: id, title: image.alt, source: remoteSource(url), kind: kind) : nil
            }
        }
        guard canLoadWorkspace, case .file(let path, _) = ThreadFeedLink.classify(image.source) else { return nil }
        let kind = ThreadMediaKind(path: path)
        switch kind {
        case .file: return ThreadMediaItem(id: id, title: image.alt, source: .workspace(path: path), kind: .image)
        case .image, .video, .pdf, .audio, .document:
            // An embedded workspace SVG draws through `ThreadSafeSVG`; a link to one stays text.
            let drawable = ThreadMediaKind.hasNativePreview(path: path) || ThreadMediaKind.fileExtension(path) == "svg"
            return drawable ? ThreadMediaItem(id: id, title: image.alt, source: .workspace(path: path), kind: kind) : nil
        }
    }
}

/// The file "Save or share" hands to the share sheet: RN downloads the media and shares the file, named like it
/// (`lib/attachmentDownload` `downloadAndShareAttachment`), so a web image is shared as an image and not as its link.
enum ThreadMediaShare {
    private static let folderPrefix = "goat-share-"

    @MainActor static func generatedFile(data: Data, name: String, mimeType: String? = nil) throws -> URL {
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent(folderPrefix + UUID().uuidString, isDirectory: true)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        let cleaned = ThreadMcpAppHost.downloadName(uri: nil, name: name)
        // "." and ".." name directories, not files (RN `downloadFileName`, `attachmentDownload.ts:33`).
        let baseName = cleaned.trimmingCharacters(in: .whitespaces).allSatisfy { $0 == "." } ? "attachment" : cleaned
        let safeName = appendPreferredExtensionIfNeeded(to: baseName, mimeType: mimeType)
        let destination = folder.appendingPathComponent(safeName)
        do {
            try data.write(to: destination, options: .atomic)
            return destination
        } catch {
            try? FileManager.default.removeItem(at: folder)
            throw error
        }
    }

    /// Appends the UTType preferred filename extension when the sanitized name has none and `mimeType` resolves to one
    /// (P17C-12; RN `McpAppWebView.tsx:611-634`, `attachmentDownload.ts:138-140`).
    private static func appendPreferredExtensionIfNeeded(to name: String, mimeType: String?) -> String {
        guard (name as NSString).pathExtension.isEmpty,
              let rawMime = mimeType?.split(separator: ";", maxSplits: 1).first?
                  .trimmingCharacters(in: .whitespacesAndNewlines),
              !rawMime.isEmpty,
              let utType = UTType(mimeType: rawMime),
              let ext = utType.preferredFilenameExtension,
              !ext.isEmpty else {
            return name
        }
        return name.hasSuffix(".") ? "\(name)\(ext)" : "\(name).\(ext)"
    }

    static func shareableFile(for item: ThreadMediaItem, loadedURL: URL) async throws -> URL {
        if case .localExport = item.source { return loadedURL }
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent(folderPrefix + UUID().uuidString, isDirectory: true)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        let destination = folder.appendingPathComponent(item.shareFileName)
        do {
            if loadedURL.isFileURL {
                try FileManager.default.copyItem(at: loadedURL, to: destination)
            } else {
                let (downloaded, response) = try await URLSession.shared.download(from: loadedURL)
                if let http = response as? HTTPURLResponse, !(200..<300).contains(http.statusCode) {
                    try? FileManager.default.removeItem(at: downloaded)
                    throw URLError(.badServerResponse)
                }
                try FileManager.default.moveItem(at: downloaded, to: destination)
            }
            return destination
        } catch {
            // A failed copy or download leaves nothing behind.
            try? FileManager.default.removeItem(at: folder)
            throw error
        }
    }

    /// Removes a copy `shareableFile` made, with its folder, once the share sheet is done; anything else is left alone.
    static func discard(_ file: URL) {
        let folder = file.deletingLastPathComponent()
        guard folder.lastPathComponent.hasPrefix(folderPrefix),
              folder.deletingLastPathComponent().standardizedFileURL == FileManager.default.temporaryDirectory.standardizedFileURL else { return }
        try? FileManager.default.removeItem(at: folder)
    }
}

/// A workspace path split the way RN's media and file menus need it (`shared/markdownImages.ts:26-31` joinWorkspacePath,
/// `runtime/mediaReference.ts:33-58`, `features/threads/fileChipMenu.ts:28-47`): the full path is the root joined to the path as
/// written, and the relative path exists only while the normalized full path stays inside the root. Without a root a relative
/// path is all there is. A home path expands from the home folder the root lies in, and names nothing when the root is outside
/// one; Windows drive and UNC paths are absolute, join with backslashes under a Windows root and compare without case
/// (`features/files/filePath.ts:37-46,68-117`, `goat2-client mediaPath.ts:30-67`, `shared/path.ts:1-30,201-203`).
enum ThreadWorkspacePath {
    static func resolve(_ path: String, root workspaceRoot: String?) -> (fullPath: String?, relativePath: String?) {
        let root = workspaceRoot.map(trimTrailingSeparators).flatMap { $0.isEmpty ? nil : $0 }
        var path = path
        if isHomeRelative(path) {
            // Without a known home the written path stays, for the host to expand (RN `expandHomeWithCwd`,
            // `mediaReference.ts` `mediaFileReference`).
            guard let expanded = expandHome(path, root: root) else { return (path, nil) }
            path = expanded
        }
        let fullPath: String
        if isAbsolute(path) {
            fullPath = path
        } else if let root {
            fullPath = isWindowsAbsolute(root)
                ? root + "\\" + path.replacingOccurrences(of: "/", with: "\\")
                : root + "/" + path
        } else {
            return (nil, path)
        }
        guard let root, isAbsolute(root) else { return (fullPath, nil) }
        let caseInsensitive = isWindowsAbsolute(fullPath) || isWindowsAbsolute(root)
        let target = segments(fullPath, caseInsensitive: caseInsensitive), base = segments(root, caseInsensitive: caseInsensitive)
        guard target.count > base.count, Array(target.prefix(base.count)) == base else { return (fullPath, nil) }
        // The relative path keeps the case it was written in.
        return (fullPath, segments(fullPath, caseInsensitive: false).dropFirst(base.count).joined(separator: "/"))
    }

    static func isHomeRelative(_ path: String) -> Bool {
        path == "~" || path.hasPrefix("~/") || path.hasPrefix("~\\")
    }

    /// A drive path (C:\ or c:/) or a UNC path (\\server\share).
    static func isWindowsAbsolute(_ path: String) -> Bool {
        path.hasPrefix("\\\\") || path.range(of: #"^[A-Za-z]:([/\\]|$)"#, options: .regularExpression) != nil
    }

    static func isAbsolute(_ path: String) -> Bool { path.hasPrefix("/") || isWindowsAbsolute(path) }

    private static func trimTrailingSeparators(_ path: String) -> String {
        var path = path
        while path.count > 1, let last = path.last, last == "/" || last == "\\" { path.removeLast() }
        return path
    }

    /// RN `inferHomeFromCwd` and `expandHomeWithCwd`: the home is the user folder the root lies in.
    private static func expandHome(_ path: String, root: String?) -> String? {
        guard path.count > 2, let root else { return nil }
        let patterns = [#"^/(Users|home)/[^/]+"#, #"^[A-Za-z]:[\\/][Uu][Ss][Ee][Rr][Ss][\\/][^\\/]+"#]
        guard let match = patterns.lazy.compactMap({ root.range(of: $0, options: .regularExpression) }).first else { return nil }
        let home = String(root[match])
        var rest = String(path.dropFirst(2))
        while rest.hasPrefix("/") || rest.hasPrefix("\\") { rest.removeFirst() }
        return isWindowsAbsolute(home)
            ? home + "\\" + rest.replacingOccurrences(of: "/", with: "\\")
            : home + "/" + rest.replacingOccurrences(of: "\\", with: "/")
    }

    private static func segments(_ path: String, caseInsensitive: Bool) -> [String] {
        var segments: [String] = []
        let normalized = isWindowsAbsolute(path) ? path.replacingOccurrences(of: "\\", with: "/") : path
        for segment in normalized.split(separator: "/", omittingEmptySubsequences: true) where segment != "." {
            if segment == ".." { _ = segments.popLast() } else { segments.append(caseInsensitive ? segment.lowercased() : String(segment)) }
        }
        return segments
    }
}
