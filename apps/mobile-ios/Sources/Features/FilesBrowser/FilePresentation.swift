import Foundation

/// RN `ThreadFilesRouteScreen.tsx:108-118,568-592,948`.
struct FilePresentation: Equatable {
    enum Mode: String, CaseIterable { case preview, source }
    let isMarkdown: Bool
    let isImage: Bool
    let isBrowser: Bool
    let isPDF: Bool
    let isSVG: Bool
    let isVideo: Bool
    let isAudio: Bool
    let delimiter: Character?
    let line: Int?
    let mode: Mode

    var hasModeSwitch: Bool { isMarkdown || (isBrowser && !isPDF) }
    var canToggleMode: Bool { isMarkdown || isBrowser || delimiter != nil }

    init(path: String, line: Int?) {
        let ext = (path as NSString).pathExtension.lowercased()
        isMarkdown = ["md", "mdx", "markdown", "mdown", "mkd"].contains(ext)
        isImage = ["avif", "bmp", "gif", "ico", "heic", "heif", "jpeg", "jpg", "png", "svg", "tif", "tiff", "webp"].contains(ext)
        isBrowser = ["htm", "html", "pdf"].contains(ext)
        isPDF = ext == "pdf"
        isSVG = ext == "svg"
        isVideo = ["avi", "m4v", "mkv", "mov", "mp4", "ogv", "webm"].contains(ext)
        isAudio = ["mp3", "wav", "ogg", "oga", "flac", "aac", "m4a", "opus", "aiff", "webm-audio", "weba"].contains(ext)
        // RN `filePreviewDelimiter` (`delimitedPreview.ts`), one implementation with the table parser.
        delimiter = filePreviewDelimiter(name: path)
        self.line = line.flatMap { $0 > 0 ? $0 : nil }
        let previewable = isMarkdown || isImage || isBrowser || isVideo || isAudio || delimiter != nil
        mode = previewable && !(self.line != nil && (isMarkdown || delimiter != nil)) ? .preview : .source
    }
}
