import Foundation

/// The kind of media a path names, by extension (RN `resolveMarkdownMediaPreview`, `lib/markdownMedia.ts:38-86`, with the
/// extension lists of `packages/goat2-client/src/shared/mediaPreview.ts:27-70` and `video.ts:3-11`). Images and video open
/// the media viewer, PDF and audio their own previews, anything else is a file.
enum ThreadMediaKind: Equatable {
    case image, video, pdf, audio, file

    private static let imageExtensions: Set<String> = ["avif", "bmp", "gif", "ico", "heic", "heif", "jpeg", "jpg", "png", "svg", "tif", "tiff", "webp"]
    private static let videoExtensions: Set<String> = ["avi", "m4v", "mkv", "mov", "mp4", "ogv", "webm"]
    private static let audioExtensions: Set<String> = ["mp3", "wav", "ogg", "oga", "flac", "aac", "m4a", "opus", "aiff", "webm-audio", "weba"]
    /// RN kinds the native viewer cannot draw yet: SVG and icon images (`AsyncImage` decodes neither) and video containers
    /// AVFoundation does not play. PDF and audio wait for the Files lane's viewers.
    private static let withoutNativePreview: Set<String> = ["svg", "ico", "avi", "mkv", "ogv"]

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

    /// Whether the native media viewer can show this path.
    static func hasNativePreview(path: String) -> Bool {
        switch ThreadMediaKind(path: path) {
        case .image, .video: !withoutNativePreview.contains(fileExtension(path))
        case .pdf, .audio, .file: false
        }
    }

    private static func fileExtension(_ path: String) -> String {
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

    /// RN document types a direct URL previews in the app (`lib/markdownMedia.ts:26-36`); native has no viewer for them yet.
    private static let webDocumentExtensions: Set<String> = ["pdf", "csv", "tsv", "doc", "docx", "xls", "xlsx", "ppt", "pptx"]

    /// A direct web link (RN `resolveMarkdownMediaPreview`, `lib/markdownMedia.ts:58-120,158-185`): an image or video the native
    /// viewer can show opens it; audio, documents and media kinds without a native viewer stay in the app as plain text; a
    /// media URL on the host's loopback address cannot be reached from the phone (RN routes it through the host,
    /// `lib/environmentMediaUri.ts:30-70`), so it stays text too. Everything else is a normal link.
    static func web(_ url: URL) -> ThreadFeedLinkTarget {
        let ext = (url.path as NSString).pathExtension.lowercased()
        let kind = ThreadMediaKind(path: url.path)
        let isMedia = kind != .file || webDocumentExtensions.contains(ext)
        guard isMedia else { return .link }
        if isLoopback(url) { return .inert }
        if (kind == .image || kind == .video) && ThreadMediaKind.hasNativePreview(path: url.path) { return .media(kind) }
        return .inert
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
        case .copyFullPath: "Copy full path"
        case .copyRelativePath: "Copy relative path"
        case .copyURL: "Copy URL"
        case .openInFileViewer: "Open in file viewer"
        case .copyImage: "Copy image"
        case .saveOrShare: "Save or share"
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

    /// What the loader caches by: the same image loads once whatever its position in a gallery.
    var sourceKey: String {
        switch source {
        case .web(let url): "web:" + url.absoluteString
        case .workspace(let path): "workspace:" + path
        case .localExport(let url): "local:" + url.path
        }
    }

    /// RN resolves a relative path against the workspace root (`markdownImages.ts:26-31,80-84`) and derives the relative
    /// path of an absolute one inside it (`mediaReference.ts:33-58`).
    func reference(workspaceRoot: String?) -> Reference? {
        switch source {
        case .web(let url):
            return .url(url.absoluteString)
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
        if kind == .image { actions.append(.copyImage) }
        actions.append(.saveOrShare)
        return actions
    }

    /// The file name a shared copy carries.
    var shareFileName: String {
        let name: String = switch source {
        case .web(let url): url.lastPathComponent.removingPercentEncoding ?? url.lastPathComponent
        case .workspace(let path): (path as NSString).lastPathComponent
        case .localExport(let url): url.lastPathComponent
        }
        let clean = name.replacingOccurrences(of: "/", with: "_").replacingOccurrences(of: ":", with: "_")
        return clean.isEmpty || clean == "/" ? (title.isEmpty ? "Image" : title) : clean
    }

    /// The viewer item for a direct web link to an image or video (RN `resolveMarkdownMediaPreview`, `lib/markdownMedia.ts:58-120,
    /// 158-185`), or nil when the link stays a web link: a page, or a kind the native viewer cannot show (PDF, audio, SVG).
    static func webPreview(for url: URL) -> ThreadMediaItem? {
        guard let scheme = url.scheme?.lowercased(), scheme == "http" || scheme == "https", url.host != nil else { return nil }
        guard case .media(let kind) = ThreadFeedLinkTarget.web(url) else { return nil }
        return ThreadMediaItem(id: 0, title: url.lastPathComponent, source: .web(url), kind: kind)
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
        if let url = image.webURL {
            // A host loopback address is not reachable from the phone; the embed shows its alt text.
            if ThreadFeedLinkTarget.isLoopback(url) { return nil }
            let kind = ThreadMediaKind(path: url.path)
            switch kind {
            case .file: return ThreadMediaItem(id: id, title: image.alt, source: .web(url), kind: .image)
            case .image, .video:
                return ThreadMediaKind.hasNativePreview(path: url.path) ? ThreadMediaItem(id: id, title: image.alt, source: .web(url), kind: kind) : nil
            case .pdf, .audio: return nil
            }
        }
        guard canLoadWorkspace, case .file(let path, _) = ThreadFeedLink.classify(image.source) else { return nil }
        let kind = ThreadMediaKind(path: path)
        switch kind {
        case .file: return ThreadMediaItem(id: id, title: image.alt, source: .workspace(path: path), kind: .image)
        case .image, .video:
            return ThreadMediaKind.hasNativePreview(path: path) ? ThreadMediaItem(id: id, title: image.alt, source: .workspace(path: path), kind: kind) : nil
        case .pdf, .audio: return nil
        }
    }
}

/// The file "Save or share" hands to the share sheet: RN downloads the media and shares the file, named like it
/// (`lib/attachmentDownload` `downloadAndShareAttachment`), so a web image is shared as an image and not as its link.
enum ThreadMediaShare {
    private static let folderPrefix = "goat-share-"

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
/// path is all there is.
enum ThreadWorkspacePath {
    static func resolve(_ path: String, root workspaceRoot: String?) -> (fullPath: String?, relativePath: String?) {
        let root = workspaceRoot.map { $0.hasSuffix("/") && $0.count > 1 ? String($0.dropLast()) : $0 }.flatMap { $0.isEmpty ? nil : $0 }
        let fullPath: String
        if path.hasPrefix("/") {
            fullPath = path
        } else if let root {
            fullPath = root + "/" + path
        } else {
            return (nil, path)
        }
        guard let root, root.hasPrefix("/") else { return (fullPath, nil) }
        let target = segments(fullPath), base = segments(root)
        guard target.count > base.count, Array(target.prefix(base.count)) == base else { return (fullPath, nil) }
        return (fullPath, target.dropFirst(base.count).joined(separator: "/"))
    }

    private static func segments(_ path: String) -> [String] {
        var segments: [String] = []
        for segment in path.split(separator: "/", omittingEmptySubsequences: true) where segment != "." {
            if segment == ".." { _ = segments.popLast() } else { segments.append(String(segment)) }
        }
        return segments
    }
}
