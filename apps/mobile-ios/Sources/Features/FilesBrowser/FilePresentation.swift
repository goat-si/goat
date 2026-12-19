import Foundation

/// PR 1 supports Markdown and image preview. RN's defaultViewMode is in
/// `apps/mobile/src/features/files/ThreadFilesRouteScreen.tsx:108-118`.
struct FilePresentation: Equatable {
    enum Mode: String, CaseIterable { case preview, source }
    let isMarkdown: Bool
    let isImage: Bool
    let line: Int?
    let mode: Mode

    var hasModeSwitch: Bool { isMarkdown }

    init(path: String, line: Int?) {
        let ext = (path as NSString).pathExtension.lowercased()
        isMarkdown = ["md", "mdx", "markdown", "mdown", "mkd"].contains(ext)
        // RN sends SVG to its web viewer (ThreadFilesRouteScreen.tsx:188-189), deferred to PR 2.
        isImage = ["avif", "bmp", "gif", "ico", "heic", "heif", "jpeg", "jpg", "png", "tif", "tiff", "webp"].contains(ext)
        self.line = line.flatMap { $0 > 0 ? $0 : nil }
        mode = isImage || (isMarkdown && self.line == nil) ? .preview : .source
    }
}
