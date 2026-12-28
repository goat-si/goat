import SwiftUI
import UniformTypeIdentifiers
import WebKit
#if canImport(UIKit)
import QuickLook
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif

/// Copy for the attachment viewers.
enum AttachmentViewerL10n {
    static func pick(_ en: GoatL10nSourceText, _ ko: String) -> String {
        GoatL10n.sourceText(en, ko: ko)
    }

    /// Bytes below one kilobyte stay bytes, where the shared formatter rounds a small file to 0.0 KB.
    static func size(_ bytes: Int) -> String {
        bytes < 1024 ? "\(max(0, bytes)) B" : StorageCacheBreakdown.formatBytes(Int64(bytes))
    }
}

/// Where an attachment's bytes come from: memory (sent), a local draft file, or a ZIP entry.
enum AttachmentDocumentSource: Sendable {
    case data(Data)
    case file(URL)
    case zipEntry(ZipArchive, ZipArchiveEntry)

    /// Reads off the main actor. maxBytes bounds a file read, so a large log never fills memory for its first megabyte.
    func read(maxBytes: Int? = nil) async throws -> Data {
        try await Task.detached(priority: .userInitiated) {
            switch self {
            case .data(let data):
                return maxBytes.map { Data(data.prefix($0)) } ?? data
            case .file(let url):
                guard let maxBytes else { return try Data(contentsOf: url, options: .mappedIfSafe) }
                let handle = try FileHandle(forReadingFrom: url)
                defer { try? handle.close() }
                return try handle.read(upToCount: maxBytes) ?? Data()
            case .zipEntry(let archive, let entry):
                // Larger ones are only ever written to a file.
                guard entry.sizeBytes <= ZipArchiveLimits.entryPreviewBytes else { throw ZipArchiveError.expands }
                let data = try archive.contents(of: entry)
                return maxBytes.map { Data(data.prefix($0)) } ?? data
            }
        }.value
    }

    /// The attachment as a file of its own, written off the main actor. A large file or ZIP entry never comes into memory for it.
    func staged(name: String) async throws -> SentAttachmentFile {
        try await Task.detached(priority: .userInitiated) {
            switch self {
            case .data(let data): try SentAttachmentFile(data: data, name: name)
            case .file(let url): try SentAttachmentFile(name: name) { try FileManager.default.copyItem(at: url, to: $0) }
            case .zipEntry(let archive, let entry): try SentAttachmentFile(name: name) { try archive.write(entry, to: $0) }
            }
        }.value
    }
}

/// What a file is and which modes it offers. Port of filePreviewKind and attachmentDocumentPresentation
/// (packages/goat2-client/src/shared/filePreview.ts, apps/mobile/src/lib/attachmentDocumentPresentation.ts).
struct AttachmentDocument: Equatable, Sendable {
    enum Kind: Equatable, Sendable { case image, pdf, video, audio, html, markdown, archive, text, other }
    enum Mode: Equatable, Sendable { case markdown, html, table, source }

    static let textPreviewLimit = 1024 * 1024
    private static let genericMimes: Set<String> = [
        "", "application/octet-stream", "binary/octet-stream", "application/unknown", "text/plain",
        "video/mp2t", "video/vnd.dlna.mpeg-tts",
    ]
    private static let officeExtensions: Set<String> = [
        "docx", "xlsx", "pptx", "odt", "ods", "odp", "epub", "rtf", "doc", "xls", "ppt", "pages", "numbers", "key",
    ]
    private static let imageExtensions: Set<String> = [
        "png", "jpg", "jpeg", "gif", "webp", "heic", "heif", "bmp", "tiff", "tif", "avif", "ico", "svg",
    ]
    private static let audioExtensions: Set<String> = ["mp3", "wav", "ogg", "oga", "flac", "aac", "m4a", "opus", "aiff", "weba"]

    let kind: Kind
    let delimiter: Character?

    init(name: String, mimeType: String) {
        delimiter = filePreviewDelimiter(name: name, mimeType: mimeType)
        kind = Self.kind(name: name, mimeType: mimeType)
    }

    static func kind(name: String, mimeType: String) -> Kind {
        let mime = DraftAttachmentMediaMIME.normalizedBaseMimeType(mimeType)
        let ext = (name as NSString).pathExtension.lowercased()
        if isZip(name: name, mimeType: mimeType) { return .archive }
        switch mime {
        case "application/pdf": return .pdf
        case "text/html": return .html
        case "text/markdown", "text/x-markdown": return .markdown
        case "text/rtf", "application/rtf": return .other
        default: break
        }
        if genericMimes.contains(mime) {
            if ext == "pdf" { return .pdf }
            if ["html", "htm"].contains(ext) { return .html }
            if ["md", "markdown", "mdown", "mkd", "mdx"].contains(ext) { return .markdown }
            if officeExtensions.contains(ext) { return .other }
            if imageExtensions.contains(ext) { return .image }
            if audioExtensions.contains(ext) { return .audio }
            if DraftAttachmentMediaMIME.videoMimeType(forExtension: ext) != nil { return .video }
            return mime == "text/plain" ? .text : .other
        }
        if mime.hasPrefix("image/") { return .image }
        if mime.hasPrefix("video/") { return .video }
        if mime.hasPrefix("audio/") { return .audio }
        return mime.hasPrefix("text/") ? .text : .other
    }

    /// RN isZipFile (ZipArchiveView.tsx:58).
    static func isZip(name: String, mimeType: String) -> Bool {
        let mime = DraftAttachmentMediaMIME.normalizedBaseMimeType(mimeType)
        return mime == "application/zip" || mime == "application/x-zip-compressed" || name.lowercased().hasSuffix(".zip")
    }

    /// The rendered mode beside Source, or nil when the file only has source.
    var renderedMode: Mode? {
        if delimiter != nil { return .table }
        switch kind {
        case .markdown: return .markdown
        case .html: return .html
        default: return nil
        }
    }

    /// Unknown types are read as text first (code, config, logs); Office and media files go straight to their viewer.
    func readsAsText(name: String) -> Bool {
        if delimiter != nil { return true }
        switch kind {
        case .markdown, .html, .text: return true
        case .other: return !Self.officeExtensions.contains((name as NSString).pathExtension.lowercased())
        default: return false
        }
    }

    /// Quick Look accepts any file but draws a blank page for raw data, archives and programs.
    static func hasQuickLookContent(name: String) -> Bool {
        guard let type = UTType(filenameExtension: (name as NSString).pathExtension), !type.isDynamic, type != .data else { return false }
        // A web page there could load what the static preview blocks.
        if type.conforms(to: .html) || type.conforms(to: .webArchive) || type.identifier == "public.xhtml" { return false }
        return type.conforms(to: .compositeContent)
            || ![UTType.archive, .executable, .diskImage].contains { type.conforms(to: $0) }
    }

    /// decodeFilePreviewText: the first megabyte, cut on a character boundary; nil for binary or other encodings.
    static func decodeText(_ data: Data, limit: Int = textPreviewLimit) -> (text: String, truncated: Bool)? {
        let truncated = data.count > limit
        var slice = Data(data.prefix(limit))
        guard !slice.contains(0) else { return nil }
        if truncated {
            // Drop an unfinished UTF-8 sequence at the cut (at most three bytes).
            var tail = 0
            while tail < 3, tail < slice.count, slice[slice.count - 1 - tail] & 0xC0 == 0x80 { tail += 1 }
            if tail < slice.count {
                let lead = slice[slice.count - 1 - tail]
                let needed = lead >= 0xF0 ? 4 : (lead >= 0xE0 ? 3 : (lead >= 0xC0 ? 2 : 1))
                if needed > tail + 1 { slice.removeLast(tail + 1) }
            }
        }
        return String(data: slice, encoding: .utf8).map { ($0, truncated) }
    }
}

/// RN unwrapPastedTextInline (packages/goat2-client/src/composerPaste.ts:361), limits counted in UTF-16 units.
enum AttachmentPasteInline {
    static let maxPasteLength = 25_000
    static let maxInputLength = 120_000

    enum Outcome: Equatable { case text(String), tooLargeForInline, exceedsInputLimit }

    static func merge(current: String, paste: String) -> Outcome {
        guard paste.utf16.count <= maxPasteLength else { return .tooLargeForInline }
        let next = current.isEmpty ? paste : (current.hasSuffix("\n") ? current + paste : current + "\n\n" + paste)
        return next.utf16.count <= maxInputLength ? .text(next) : .exceedsInputLimit
    }
}

/// Screen-specific actions; each is hidden when the screen cannot do it.
struct AttachmentDocumentActions {
    /// Adds the file to the composer. Returns a message when it could not.
    var addToChat: (@MainActor (_ name: String, _ mimeType: String, _ file: SentAttachmentFile) async -> String?)?
    /// Moves the text into the draft and drops the attachment. Returns a message when it could not.
    var pasteInline: (@MainActor (_ text: String) -> String?)?
    var removeFromDraft: (@MainActor () -> Void)?
}

/// Shows one attachment (RN AttachmentFileScreen.tsx and AttachmentDocumentBody.tsx): Markdown, HTML and tables with a
/// Source mode, media players, and Quick Look for Office files, PDFs and everything else.
struct AttachmentDocumentViewer: View {
    let name: String
    let mimeType: String
    let subtitle: String
    let source: AttachmentDocumentSource
    var sizeBytes = 0
    var previewByteLimit: Int?
    var actions = AttachmentDocumentActions()
    var preferences: SettingsPreferences = .app

    @Environment(\.goatPalette) private var palette
    @State private var phase: Phase = .loading
    @State private var showsRendered = true
    @State private var attempt = 0
    @State private var alert: UserVisibleAlert?
    @State private var busy = false
    @State private var sharedFile: SentAttachmentFile?
    @State private var viewerFile: SentAttachmentFile?

    enum Phase {
        case loading
        case text(String, truncated: Bool)
        case file(SentAttachmentFile)
        case tooBig(limit: Int)
        case failed(String)
    }

    private var document: AttachmentDocument { AttachmentDocument(name: name, mimeType: mimeType) }
    private var mode: AttachmentDocument.Mode { showsRendered ? (document.renderedMode ?? .source) : .source }
    private var wordWrap: Bool { preferences.document.resolvedCodeWordBreak }

    var body: some View {
        content
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .background(palette.sheet.color.ignoresSafeArea())
            .navigationTitle(name)
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            #endif
            .toolbar { toolbar }
            .task(id: attempt) { await load() }
            .attachmentAlert($alert)
            .attachmentShareSheet($sharedFile)
            .attachmentFileViewer($viewerFile, name: name)
    }

    // MARK: Loading

    private func load() async {
        phase = .loading
        if let previewByteLimit, sizeBytes > previewByteLimit {
            phase = .tooBig(limit: previewByteLimit)
            return
        }
        do {
            if document.readsAsText(name: name) {
                let head = try await source.read(maxBytes: AttachmentDocument.textPreviewLimit + 1)
                let decoded = await Task.detached { AttachmentDocument.decodeText(head) }.value
                try Task.checkCancellation()
                if let decoded {
                    phase = .text(decoded.text, truncated: decoded.truncated)
                    return
                }
            }
            let file = try await stagedFile()
            try Task.checkCancellation()
            phase = .file(file)
        } catch {
            if !Task.isCancelled { phase = .failed(error.localizedDescription) }
        }
    }

    /// The file under its own name in a private folder, so Quick Look and the share sheet show the right title.
    private func stagedFile() async throws -> SentAttachmentFile {
        if case .file(let file) = phase { return file }
        return try await source.staged(name: name)
    }

    // MARK: Content

    @ViewBuilder private var content: some View {
        switch phase {
        case .loading:
            ProgressView(AttachmentViewerL10n.pick("Loading file…", "파일을 불러오는 중…"))
        case .failed(let message):
            GoatErrorStateView(
                title: AttachmentViewerL10n.pick("File unavailable", "파일을 열 수 없음"), message: message,
                retryTitle: AttachmentViewerL10n.pick("Try again", "다시 시도"), onRetry: { attempt += 1 }
            )
        case .tooBig(let limit):
            let size = AttachmentViewerL10n.size(limit)
            GoatEmptyStateView(
                symbolName: "doc", title: AttachmentViewerL10n.pick("Too big to preview", "미리 보기에는 너무 큼"),
                subtitle: AttachmentViewerL10n.pick(
                    "Previews stop at \(size). Save the file to open it in another app.",
                    "미리 보기는 \(size)까지 지원합니다. 다른 앱에서 열려면 파일을 저장하세요."
                ),
                actionTitle: AttachmentViewerL10n.pick("Save or share", "저장 또는 공유"), onAction: share
            )
        case .text(let text, let truncated):
            VStack(spacing: 0) {
                if document.renderedMode == .markdown || document.renderedMode == .html { modeSwitch }
                if truncated { truncationNotice }
                textBody(text)
            }
        case .file(let file):
            fileBody(file)
        }
    }

    @ViewBuilder private func textBody(_ text: String) -> some View {
        switch mode {
        case .markdown:
            ScrollView {
                ThreadMarkdownRendererView(markdown: FilePresentation.maskMarkdownFrontmatter(text), preserveSoftBreaks: false)
                    .frame(maxWidth: 760, alignment: .leading)
                    .frame(maxWidth: .infinity)
                    .padding(GoatTokens.Layout.screenHorizontalPadding)
            }
        case .html:
            AttachmentHTMLPreview(html: text)
        case .table:
            DelimitedTableView(contents: text, delimiter: document.delimiter ?? ",")
        case .source:
            AttachmentSourceView(name: name, contents: text, wordWrap: wordWrap)
        }
    }

    @ViewBuilder private func fileBody(_ file: SentAttachmentFile) -> some View {
        switch document.kind {
        case .audio:
            FileAudioPreview(url: file.url, onRetry: { attempt += 1 })
        case .video:
            FileVideoPreview(name: name, resolveURL: { file.url }, actions: nil)
        default:
            AttachmentQuickLookBody(file: file) {
                GoatEmptyStateView(
                    symbolName: "doc",
                    title: AttachmentViewerL10n.pick("No preview for this file", "이 파일은 미리 볼 수 없음"),
                    subtitle: AttachmentViewerL10n.pick(
                        "Save or share it to open it in another app.", "저장하거나 공유해 다른 앱에서 여세요."
                    ),
                    actionTitle: AttachmentViewerL10n.pick("Save or share", "저장 또는 공유"), onAction: share
                )
            }
        }
    }

    private var modeSwitch: some View {
        Picker(AttachmentViewerL10n.pick("View", "보기"), selection: $showsRendered) {
            Text(AttachmentViewerL10n.pick("Preview", "미리 보기")).tag(true)
            Text(AttachmentViewerL10n.pick("Source", "원문")).tag(false)
        }
        .pickerStyle(.segmented)
        .labelsHidden()
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
        .padding(.vertical, 8)
    }

    private var truncationNotice: some View {
        Text(AttachmentViewerL10n.pick(
            "Preview limited to the first 1 MB. Save or share the file to read it in full.",
            "처음 1MB만 표시합니다. 전체를 보려면 파일을 저장하거나 공유하세요."
        ))
        .font(GoatTokens.Typography.caption)
        .foregroundStyle(palette.foregroundMuted.color)
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
        .padding(.vertical, 10)
        .background(palette.groupedCard.color)
    }

    // MARK: Actions

    @ToolbarContentBuilder private var toolbar: some ToolbarContent {
        ToolbarItem(placement: .principal) {
            AttachmentTitleView(title: name, subtitle: subtitle)
        }
        ToolbarItem(placement: .primaryAction) {
            Menu { menuItems } label: {
                Image(systemName: "ellipsis.circle").foregroundStyle(palette.foreground.color)
            }
            .disabled(busy)
            .accessibilityLabel(AttachmentViewerL10n.pick("File actions", "파일 작업"))
        }
    }

    @ViewBuilder private var menuItems: some View {
        if case .text(let text, let truncated) = phase {
            if let pasteInline = actions.pasteInline, !truncated, text.utf16.count <= AttachmentPasteInline.maxPasteLength {
                Button(AttachmentViewerL10n.pick("Paste inline", "본문에 붙여넣기"), systemImage: "text.insert") {
                    if let message = pasteInline(text) {
                        alert = UserVisibleAlert(title: AttachmentViewerL10n.pick("Cannot paste inline", "본문에 붙여넣을 수 없음"), message: message)
                    }
                }
            }
            if document.renderedMode == .table {
                Button(
                    showsRendered ? AttachmentViewerL10n.pick("Show source", "원문 보기") : AttachmentViewerL10n.pick("Show table", "표 보기"),
                    systemImage: showsRendered ? "doc.text" : "tablecells"
                ) { showsRendered.toggle() }
            }
            if mode == .source {
                Button(
                    wordWrap ? AttachmentViewerL10n.pick("Disable word wrap", "자동 줄 바꿈 끄기") : AttachmentViewerL10n.pick("Enable word wrap", "자동 줄 바꿈 켜기"),
                    systemImage: "text.alignleft"
                ) {
                    let next = !wordWrap
                    preferences.update { $0.codeWordBreak = next }
                }
            }
            Button(
                truncated ? AttachmentViewerL10n.pick("Copy preview", "미리 보기 복사") : AttachmentViewerL10n.pick("Copy contents", "내용 복사"),
                systemImage: "doc.on.doc"
            ) { AttachmentClipboard.copy(text) }
        }
        if let addToChat = actions.addToChat {
            Button(AttachmentViewerL10n.pick("Add to chat", "채팅에 추가"), systemImage: "plus.bubble") {
                run(failure: AttachmentViewerL10n.pick("Could not add file to chat", "파일을 채팅에 추가할 수 없음")) {
                    let file = try await stagedFile()
                    if let message = await addToChat(name, mimeType, file) { throw AttachmentViewerError(message: message) }
                }
            }
        }
        Button(AttachmentViewerL10n.pick("Save or share", "저장 또는 공유"), systemImage: "square.and.arrow.up", action: share)
        #if canImport(UIKit)
        if AttachmentDocument.hasQuickLookContent(name: name) {
            Button(AttachmentViewerL10n.pick("Open in file viewer", "파일 뷰어에서 열기"), systemImage: "arrow.up.left.and.arrow.down.right") {
                run(failure: AttachmentViewerL10n.pick("Could not open document", "문서를 열 수 없음")) { viewerFile = try await stagedFile() }
            }
        }
        #endif
        if let remove = actions.removeFromDraft {
            Button(AttachmentViewerL10n.pick("Remove from draft", "초안에서 제거"), systemImage: "trash", role: .destructive, action: remove)
        }
    }

    private func share() {
        run(failure: AttachmentViewerL10n.pick("Could not save file", "파일을 저장할 수 없음")) { sharedFile = try await stagedFile() }
    }

    private func run(failure title: String, _ work: @escaping @MainActor () async throws -> Void) {
        guard !busy else { return }
        busy = true
        Task { @MainActor in
            defer { busy = false }
            do { try await work() } catch { alert = UserVisibleAlert(title: title, message: error.localizedDescription) }
        }
    }
}

struct AttachmentViewerError: LocalizedError, Equatable {
    let message: String
    var errorDescription: String? { message }
}

enum AttachmentClipboard {
    static func copy(_ text: String) {
        #if canImport(UIKit)
        UIPasteboard.general.string = text
        #elseif canImport(AppKit)
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(text, forType: .string)
        #endif
    }
}

/// File name over its size, as the draft attachment screen titles files.
struct AttachmentTitleView: View {
    @Environment(\.goatPalette) private var palette
    let title: String
    let subtitle: String

    var body: some View {
        VStack(spacing: 1) {
            Text(title).font(.headline).lineLimit(1).truncationMode(.middle)
            if !subtitle.isEmpty {
                Text(subtitle).font(.caption).foregroundStyle(palette.foregroundMuted.color).lineLimit(1)
            }
        }
    }
}

// MARK: - Source

/// Numbered, highlighted lines (the Files source view), tokenized once off the main actor.
private struct AttachmentSourceView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.colorScheme) private var colorScheme
    let name: String
    let contents: String
    let wordWrap: Bool
    @State private var lines: [[SourceSyntaxToken]]?

    var body: some View {
        Group {
            if let lines {
                let gutter = CGFloat(max(2, String(lines.count).count) * 9 + 18)
                ScrollView(wordWrap ? Axis.Set.vertical : Axis.Set([.vertical, .horizontal])) {
                    LazyVStack(alignment: .leading, spacing: 0) {
                        ForEach(Array(lines.enumerated()), id: \.offset) { index, tokens in
                            HStack(alignment: .firstTextBaseline, spacing: 12) {
                                Text("\(index + 1)")
                                    .monospacedDigit()
                                    .foregroundStyle(palette.foregroundMuted.color)
                                    .frame(width: gutter, alignment: .trailing)
                                    .accessibilityHidden(true)
                                Text(SourceCodeSyntaxHighlighter.attributedLine(tokens, palette: palette, isDark: colorScheme == .dark))
                                    .textSelection(.enabled)
                                    .fixedSize(horizontal: !wordWrap, vertical: true)
                                    .frame(maxWidth: .infinity, alignment: .leading)
                            }
                            .font(GoatTokens.Typography.mono)
                            .padding(.trailing, 16)
                            .padding(.vertical, 2)
                        }
                    }
                    .padding(.vertical, 8)
                }
            } else {
                ProgressView()
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .task(id: contents) {
            let text = contents, language = SourceSyntaxLanguage.detect(path: name)
            let tokens = await Task.detached(priority: .userInitiated) {
                SourceCodeSyntaxHighlighter.tokenizeLines(text, language: language)
            }.value
            if !Task.isCancelled { lines = tokens }
        }
    }
}

// MARK: - HTML

/// Shows attachment HTML once the network block is ready. Without the block nothing is drawn.
private struct AttachmentHTMLPreview: View {
    let html: String
    @State private var rules: Result<WKContentRuleList, any Error>?
    @State private var attempt = 0

    var body: some View {
        Group {
            switch rules {
            case nil: ProgressView()
            case .success(let rules): AttachmentStaticHTMLView(html: html, rules: rules)
            case .failure(let error):
                GoatErrorStateView(
                    title: AttachmentViewerL10n.pick("Preview unavailable", "미리 볼 수 없음"), message: error.localizedDescription,
                    retryTitle: AttachmentViewerL10n.pick("Try again", "다시 시도"), onRetry: { attempt += 1 }
                )
            }
        }
        .task(id: attempt) {
            rules = nil
            do { rules = .success(try await AttachmentStaticHTMLView.networkBlock()) } catch { rules = .failure(error) }
        }
    }
}

/// Draws attachment HTML as a still page: no scripts, no network, no navigation. The file comes from someone else.
@MainActor struct AttachmentStaticHTMLView {
    static let policy = "default-src 'none'; img-src data:; media-src data:; font-src data:; style-src 'unsafe-inline'"

    let html: String
    let rules: WKContentRuleList
    @Environment(\.openURL) private var openURL

    static func document(_ html: String) -> String {
        "<!doctype html><meta http-equiv=\"Content-Security-Policy\" content=\"\(policy)\">"
            + "<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">" + html
    }

    /// The policy above does not cover connection hints such as rel=preconnect; this list stops them too.
    static func networkBlock() async throws -> WKContentRuleList {
        let source = #"[{"trigger":{"url-filter":"^https?:"},"action":{"type":"block"}}]"#
        guard let list = try await WKContentRuleListStore.default()?.compileContentRuleList(
            forIdentifier: "goat-attachment-html", encodedContentRuleList: source
        ) else { throw CocoaError(.featureUnsupported) }
        return list
    }

    static func makeConfiguration(rules: WKContentRuleList) -> WKWebViewConfiguration {
        let configuration = FileWebPreview.makeConfiguration()
        configuration.defaultWebpagePreferences.allowsContentJavaScript = false
        configuration.userContentController.add(rules)
        return configuration
    }

    func makeWebView(_ coordinator: Coordinator) -> WKWebView {
        let view = WKWebView(frame: .zero, configuration: Self.makeConfiguration(rules: rules))
        view.navigationDelegate = coordinator
        coordinator.loaded = html
        view.loadHTMLString(Self.document(html), baseURL: nil)
        return view
    }

    func update(_ view: WKWebView, _ coordinator: Coordinator) {
        coordinator.openURL = openURL
        guard coordinator.loaded != html else { return }
        coordinator.loaded = html
        view.loadHTMLString(Self.document(html), baseURL: nil)
    }

    func makeCoordinator() -> Coordinator { Coordinator(openURL: openURL) }

    final class Coordinator: NSObject, WKNavigationDelegate {
        var openURL: OpenURLAction
        var loaded: String?
        init(openURL: OpenURLAction) { self.openURL = openURL }

        /// Only our own document loads, with links inside it. A tapped https link opens outside; everything else stops here.
        static func allows(_ url: URL?, tapped: Bool) -> (load: Bool, external: Bool) {
            guard let url else { return (false, false) }
            if url.absoluteString == "about:blank" || url.absoluteString.hasPrefix("about:blank#") { return (true, false) }
            return (false, tapped && FileNavigationPolicy.allowsExternal(url.absoluteString))
        }

        func webView(_ webView: WKWebView, decidePolicyFor action: WKNavigationAction,
                     decisionHandler: @escaping @MainActor @Sendable (WKNavigationActionPolicy) -> Void) {
            let verdict = Self.allows(action.request.url, tapped: action.navigationType == .linkActivated)
            if verdict.external, let url = action.request.url { openURL(url) }
            decisionHandler(verdict.load ? .allow : .cancel)
        }
    }
}

#if canImport(UIKit)
extension AttachmentStaticHTMLView: UIViewRepresentable {
    func makeUIView(context: Context) -> WKWebView { makeWebView(context.coordinator) }
    func updateUIView(_ view: WKWebView, context: Context) { update(view, context.coordinator) }
}
#elseif canImport(AppKit)
extension AttachmentStaticHTMLView: NSViewRepresentable {
    func makeNSView(context: Context) -> WKWebView { makeWebView(context.coordinator) }
    func updateNSView(_ view: WKWebView, context: Context) { update(view, context.coordinator) }
}
#endif

// MARK: - Quick Look and sharing

/// Quick Look inline when the system can draw the file, otherwise the fallback.
private struct AttachmentQuickLookBody<Fallback: View>: View {
    let file: SentAttachmentFile
    @ViewBuilder let fallback: () -> Fallback

    var body: some View {
        #if canImport(UIKit)
        if AttachmentDocument.hasQuickLookContent(name: file.url.lastPathComponent), QLPreviewController.canPreview(file.url as NSURL) {
            AttachmentQuickLook(file: file, name: file.url.lastPathComponent, close: nil)
        } else {
            fallback()
        }
        #else
        fallback()
        #endif
    }
}

#if canImport(UIKit)
/// QLPreviewController inline, or in its own navigation bar with Done when close is set.
private struct AttachmentQuickLook: UIViewControllerRepresentable {
    let file: SentAttachmentFile
    let name: String
    let close: (() -> Void)?

    func makeCoordinator() -> Coordinator { Coordinator(file: file, name: name, close: close) }

    func makeUIViewController(context: Context) -> UIViewController {
        let preview = QLPreviewController()
        preview.dataSource = context.coordinator
        guard close != nil else { return preview }
        preview.navigationItem.leftBarButtonItem = UIBarButtonItem(
            barButtonSystemItem: .done, target: context.coordinator, action: #selector(Coordinator.dismissPreview)
        )
        return UINavigationController(rootViewController: preview)
    }

    func updateUIViewController(_ controller: UIViewController, context: Context) { context.coordinator.close = close }

    @MainActor final class Coordinator: NSObject, QLPreviewControllerDataSource {
        /// Keeps the staged file on disk while Quick Look reads it.
        let file: SentAttachmentFile
        let item: Item
        var close: (() -> Void)?

        init(file: SentAttachmentFile, name: String, close: (() -> Void)?) {
            self.file = file
            item = Item(url: file.url, name: name)
            self.close = close
        }

        func numberOfPreviewItems(in controller: QLPreviewController) -> Int { 1 }
        func previewController(_ controller: QLPreviewController, previewItemAt index: Int) -> any QLPreviewItem { item }
        @objc func dismissPreview() { close?() }
    }

    final class Item: NSObject, QLPreviewItem {
        let previewItemURL: URL?
        let previewItemTitle: String?
        init(url: URL, name: String) { previewItemURL = url; previewItemTitle = name }
    }
}

private struct AttachmentActivitySheet: UIViewControllerRepresentable {
    let file: SentAttachmentFile
    func makeUIViewController(context: Context) -> UIActivityViewController {
        UIActivityViewController(activityItems: [file.url], applicationActivities: nil)
    }
    func updateUIViewController(_ controller: UIActivityViewController, context: Context) {}
}
#endif

extension View {
    func attachmentAlert(_ alert: Binding<UserVisibleAlert?>) -> some View {
        self.alert(
            alert.wrappedValue?.title ?? "",
            isPresented: Binding(get: { alert.wrappedValue != nil }, set: { if !$0 { alert.wrappedValue = nil } })
        ) {
            Button(GoatL10n.string(.actionDone), role: .cancel) {}
        } message: {
            Text(alert.wrappedValue?.message ?? "")
        }
    }

    func attachmentShareSheet(_ file: Binding<SentAttachmentFile?>) -> some View {
        sheet(item: file) { file in
            #if canImport(UIKit)
            AttachmentActivitySheet(file: file)
            #else
            ShareLink(item: file.url).padding()
            #endif
        }
    }

    @ViewBuilder func attachmentFileViewer(_ file: Binding<SentAttachmentFile?>, name: String) -> some View {
        #if canImport(UIKit)
        fullScreenCover(item: file) { shown in
            AttachmentQuickLook(file: shown, name: name, close: { file.wrappedValue = nil }).ignoresSafeArea()
        }
        #else
        self
        #endif
    }
}
