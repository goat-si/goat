import SwiftUI
#if canImport(UIKit)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif

/// RN `ThreadFilesRouteScreen.tsx:120-225,751-860`: file preview, source and actions.
struct FileScreen: View {
    @State var viewModel: FileScreenViewModel
    /// iPad split view with a files inspector: Return to chat and Show/Hide file navigator (O1-6651-01).
    var inspector: FileInspectorControls?
    @Environment(\.goatPalette) private var palette
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.openURL) private var openURL
    @Environment(\.locale) private var environmentLocale
    @Environment(GoatNavigator.self) private var navigator: GoatNavigator?
    @State private var asksToDiscard = false
    @State private var asksForLine = false
    @State private var lineText = ""
    @State private var commentSheetPresented = false

    private var locale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: environmentLocale) }

    var body: some View {
        // A folder replaces this screen's chrome with the Files browser's own (P6G2-04).
        if case .directory = viewModel.state {
            DirectoryFileScreen(viewModel: viewModel.directoryBrowser())
        } else {
            fileBody
        }
    }

    private var fileName: String {
        (viewModel.path as NSString).lastPathComponent
    }

    private var fileBody: some View {
        VStack(spacing: 0) {
            if let editor = viewModel.editor {
                FileEditView(
                    editor: editor, fontSize: CGFloat(max(12, viewModel.codeFontSize)), locale: locale,
                    onOverwrite: { Task { await viewModel.overwriteFile() } },
                    onReload: { Task { await viewModel.reloadDiscardingEdits() } }
                )
            } else {
                if viewModel.presentation.hasModeSwitch {
                    fileModeSwitch
                }
                if let find = viewModel.find, viewModel.mode == .source {
                    FileFindBar(model: find, locale: locale) { viewModel.find = nil }
                }
                content
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                    .modifier(FilePreviewLinks(viewModel: viewModel))
                    .overlay(alignment: .bottom) { lineCommentBar }
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
        .background(palette.sheet.color.ignoresSafeArea())
        .tint(palette.foreground.color)
        .navigationTitle(fileName)
        .modifier(FilesHeaderTitleModifier(title: fileName, subtitle: viewModel.headerSubtitle, mutedColor: palette.foregroundMuted.color))
        #if os(iOS)
        .navigationBarTitleDisplayMode(.inline)
        #endif
        .navigationBarBackButtonHidden(viewModel.editor != nil)
        .toolbar {
            if let editor = viewModel.editor {
                editingToolbar(editor)
            } else {
                ToolbarItem(placement: .primaryAction) { fileActionsMenu }
            }
        }
        .fileInspectorControls(inspector)
        .task { if case .loading = viewModel.state { await viewModel.load() } }
        // Asked again after every read: a phone that was still connecting has no grants yet.
        .task(id: viewModel.loadedFile?.version) {
            await viewModel.resolveLinkContext()
            await viewModel.loadWriteAccess()
        }
        .onChange(of: viewModel.editor?.revision) { old, _ in if old != nil { viewModel.followEditor() } }
        .onChange(of: viewModel.mode) { _, _ in Task { await viewModel.load() } }
        .fileMediaActionsAlert(viewModel.mediaActions)
        .fileDocumentPresenter(viewModel.document)
        .alert(FilesL10n.text("Go to line", ko: "줄로 이동", locale), isPresented: $asksForLine) {
            TextField(FilesL10n.text("Line number", ko: "줄 번호", locale), text: $lineText)
                #if os(iOS)
                .keyboardType(.numberPad)
                #endif
            Button(FilesL10n.text("Go", ko: "이동", locale)) { if let line = Int(lineText) { viewModel.goToLine(line) } }
            Button(GoatL10n.string(.actionCancel, locale: locale), role: .cancel) {}
        } message: {
            Text(verbatim: "1–\(max(1, viewModel.sourceLineCount))")
        }
        .sheet(isPresented: $commentSheetPresented) {
            if let thread = viewModel.commentThread {
                ThreadReviewCommentSheet(thread: thread, client: viewModel.client).environment(\.goatPalette, palette)
            }
        }
        .onDisappear {
            viewModel.mediaActions?.cancelPending()
            viewModel.screenDisappeared()
        }
        #if os(iOS)
        .fullScreenCover(isPresented: $viewModel.imagePresented) { fullScreenImage }
        .fullScreenCover(isPresented: $viewModel.pdfPresented) { fullScreenPDF }
        #else
        .sheet(isPresented: $viewModel.imagePresented) { fullScreenImage }
        .sheet(isPresented: $viewModel.pdfPresented) { fullScreenPDF }
        #endif
    }

    private var fileActionsMenu: some View {
        Menu {
            // RN draws Preview / Source as an inline section with the active mode checked (`ThreadFilesHeaders.tsx:125-136`).
            let modes = FileActionsMenu.modeItems(viewModel.presentation)
            if !modes.isEmpty {
                Picker(GoatL10n.sourceText("File mode"), selection: $viewModel.mode) {
                    ForEach(modes, id: \.mode) { item in Label(item.title, systemImage: item.symbol).tag(item.mode) }
                }.pickerStyle(.inline)
            }
            // Screenshot 7 (`ThreadFile--file-actions-menu.png`): titled "File actions" menu section.
            Section(GoatL10n.sourceText("File actions")) {
                if viewModel.actions.contains(.edit) {
                    Button(FilesL10n.text("Edit", ko: "편집", locale), systemImage: FileActionsMenu.symbol(for: .edit)) { viewModel.beginEditing() }
                }
                if viewModel.actions.contains(.find) {
                    Button(FilesL10n.text("Find in file", ko: "파일에서 찾기", locale), systemImage: FileActionsMenu.symbol(for: .find)) {
                        viewModel.beginFind()
                    }
                }
                if viewModel.actions.contains(.goToLine) {
                    Button(FilesL10n.text("Go to line", ko: "줄로 이동", locale), systemImage: FileActionsMenu.symbol(for: .goToLine)) {
                        lineText = ""
                        asksForLine = true
                    }
                }
                if viewModel.actions.contains(.wordWrap) {
                    Button(viewModel.wordWrap ? GoatL10n.sourceText("Disable word wrap") : GoatL10n.sourceText("Enable word wrap"), systemImage: FileActionsMenu.symbol(for: .wordWrap)) { viewModel.wordWrap.toggle() }
                    if viewModel.actions.contains(.selectText) {
                        Button(viewModel.selectingText ? GoatL10n.sourceText("Done selecting") : GoatL10n.sourceText("Select text"), systemImage: FileActionsMenu.symbol(for: .selectText)) { viewModel.selectingText.toggle() }
                    }
                }
                if let media = viewModel.mediaActions {
                    ForEach(media.actions) { action in
                        Button(FileMediaActionsMenu.title(for: action, model: media, locale: locale), systemImage: action.systemImage) { media.start(action) }
                            .disabled(action.isDisabled)
                    }
                } else {
                    Button(GoatL10n.sourceText("Copy path"), systemImage: FileActionsMenu.symbol(for: .copyPath)) { copy(viewModel.path) }
                }
                if case .content(let file) = viewModel.state {
                    Button(file.truncated ? GoatL10n.sourceText("Copy preview") : GoatL10n.sourceText("Copy contents"), systemImage: FileActionsMenu.symbol(for: .copyContents)) { copy(file.contents) }
                }
                if viewModel.actions.contains(.openPDF) {
                    Button(GoatL10n.sourceText("Open PDF"), systemImage: "arrow.up.left.and.arrow.down.right") { viewModel.pdfPresented = true }
                }
                if viewModel.actions.contains(.openSafari), let url = viewModel.assetURL {
                    Button(GoatL10n.sourceText("Open in Safari"), systemImage: "safari") { openURL(url) }
                }
                if viewModel.actions.contains(.quickLook) {
                    Button(FilesL10n.text("Quick Look", ko: "훑어보기", locale), systemImage: FileActionsMenu.symbol(for: .quickLook)) {
                        viewModel.document.startQuickLook()
                    }
                    .disabled(viewModel.document.isPreparing)
                }
                if viewModel.actions.contains(.share) {
                    Button(FilesL10n.text("Save or share", ko: "저장 또는 공유", locale), systemImage: FileActionsMenu.symbol(for: .share)) {
                        viewModel.document.startShare()
                    }
                    .disabled(viewModel.document.isPreparing)
                }
                if viewModel.actions.contains(.refresh) {
                    Button(GoatL10n.sourceText("Refresh"), systemImage: "arrow.clockwise") { Task { await viewModel.retryPreview() } }
                }
            }
        } label: { Image(systemName: "ellipsis").foregroundStyle(palette.foreground.color) }.accessibilityLabel(GoatL10n.sourceText("File actions"))
    }

    @ToolbarContentBuilder
    private func editingToolbar(_ editor: FileEditModel) -> some ToolbarContent {
        ToolbarItem(placement: .cancellationAction) {
            Button(GoatL10n.string(.actionCancel, locale: locale)) {
                if editor.isDirty { asksToDiscard = true } else { viewModel.discardEdits() }
            }
            .disabled(editor.isSaving)
            .confirmationDialog(
                FilesL10n.text("Discard your changes?", ko: "변경한 내용을 버릴까요?", locale), isPresented: $asksToDiscard, titleVisibility: .visible
            ) {
                Button(FilesL10n.text("Discard changes", ko: "변경 내용 버리기", locale), role: .destructive) { viewModel.discardEdits() }
                Button(FilesL10n.text("Keep editing", ko: "계속 편집", locale), role: .cancel) {}
            }
        }
        ToolbarItem(placement: .confirmationAction) {
            if editor.isSaving {
                ProgressView().accessibilityLabel(FilesL10n.text("Saving", ko: "저장 중", locale))
            } else {
                Button(GoatL10n.string(.actionSave, locale: locale)) { Task { await viewModel.saveEdits() } }
                    .disabled(!editor.isDirty)
            }
        }
    }

    @ViewBuilder private var lineCommentBar: some View {
        if let selection = viewModel.lineSelection, viewModel.mode == .source {
            let label = selection.count == 1 ? "L\(selection.lowerBound)" : "L\(selection.lowerBound)–L\(selection.upperBound)"
            ReviewSelectionActionBar(
                title: FilesL10n.text("Comment on \(label)", ko: "\(label)에 댓글 달기", locale),
                canOpenComment: true, onOpenComment: openCommentSheet, onClear: { viewModel.clearLineSelection() }
            )
        }
    }

    private func openCommentSheet() {
        guard viewModel.prepareLineComment(store: .shared), let thread = viewModel.commentThread else { return }
        if let navigator, navigator.canOpen(.threadReviewComment) {
            navigator.navigate(.threadReviewComment(thread))
        } else {
            commentSheetPresented = true
        }
    }

    @ViewBuilder private var content: some View {
        switch viewModel.state {
        case .loading: ProgressView(viewModel.presentation.isBrowser || viewModel.presentation.isSVG ? GoatL10n.sourceText("Preparing preview…") : GoatL10n.sourceText("Loading file..."))
        case .directory: EmptyView()
        case .failed(let message):
            if let failure = viewModel.assetFailure {
                FilePreviewFailureView(failure: failure, environmentLabel: viewModel.environmentLabel, hasExplicitEnvironmentLabel: viewModel.hasExplicitEnvironmentLabel) {
                    Task { if failure == .disconnected { await viewModel.retryConnection() } else { await viewModel.retryPreview() } }
                }
            } else {
                GoatErrorStateView(title: GoatL10n.sourceText("File unavailable"), message: FilePreviewFailureView.localizedMessage(message, locale: locale), onRetry: { Task { await viewModel.load() } })
            }
        case .image(let data):
            imageContent(data)
        case .asset(let url):
            if viewModel.presentation.isPDF { FilePdfPreview(url: url, fixture: isPreviewFixture) }
            else if viewModel.presentation.isBrowser || viewModel.presentation.isSVG {
                FileWebPreview(url: url, fixtureHTML: isPreviewFixture ? PreviewFileFixtures.html : nil)
            }
            else { mediaPreview(contents: nil) }
        case .document:
            FileDocumentView(path: viewModel.path, document: viewModel.document, locale: locale)
        case .content(let file):
            VStack(alignment: .leading, spacing: 0) {
                if file.truncated {
                    VStack(alignment: .leading, spacing: 2) {
                        Text(GoatL10n.sourceText("Partial file")).font(.caption.weight(.semibold)).foregroundStyle(palette.foreground.color)
                        Text(GoatL10n.sourceText("Preview limited to the first 1 MB of a truncated file."))
                            .font(.caption)
                            .foregroundStyle(palette.foregroundMuted.color)
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.horizontal, 16)
                    .padding(.vertical, 10)
                    .background(palette.groupedCard.color)
                    .overlay(alignment: .bottom) {
                        Rectangle().fill(palette.border.color).frame(height: GoatTokens.Layout.hairlineWidth)
                    }
                }
                if viewModel.mode == .preview && viewModel.presentation.delimiter != nil {
                    mediaPreview(contents: file.contents)
                } else if viewModel.mode == .preview {
                    ScrollView {
                        ThreadMarkdownRendererView(blocks: viewModel.markdownBlocks)
                            .frame(maxWidth: 760, alignment: .leading)
                            .frame(maxWidth: .infinity, alignment: .center)
                            .padding(18)
                    }
                    .refreshable { await viewModel.refresh() }
                } else { source(file.contents) }
            }
        }
    }

    /// RN `FileModeSwitch.tsx` (Screenshot 5): full-width capsule pill segmented control (`Preview` | `Source`).
    private var fileModeSwitch: some View {
        HStack(spacing: 0) {
            modeSegment(title: GoatL10n.sourceText("Preview"), mode: .preview)
            modeSegment(title: GoatL10n.sourceText("Source"), mode: .source)
        }
        .padding(3)
        .background(palette.recessedTray.color, in: Capsule())
        .padding(.horizontal, 16)
        .padding(.vertical, 8)
    }

    private func modeSegment(title: String, mode: FilePresentation.Mode) -> some View {
        let active = viewModel.mode == mode
        return Button {
            withAnimation(.snappy(duration: 0.18)) { viewModel.mode = mode }
        } label: {
            Text(title)
                .font(.system(size: 14, weight: active ? .semibold : .medium))
                .foregroundStyle(active ? palette.foreground.color : palette.foregroundMuted.color)
                .frame(maxWidth: .infinity, minHeight: 34)
                .background(active ? palette.card.color : Color.clear, in: Capsule())
                .shadow(
                    color: active ? Color.black.opacity(colorScheme == .dark ? 0.25 : 0.08) : .clear,
                    radius: 2,
                    x: 0,
                    y: 1
                )
                .contentShape(Capsule())
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(active ? .isSelected : [])
    }

    /// Tables, audio and video (RN `ThreadFilesRouteScreen.tsx:156-200,226-231`).
    @ViewBuilder func mediaPreview(contents: String?) -> some View {
        if let contents, let delimiter = viewModel.presentation.delimiter {
            DelimitedTableView(contents: contents, delimiter: delimiter)
        } else if viewModel.presentation.isAudio {
            FileAudioPreview(url: viewModel.assetURL) { Task { await viewModel.retryPreview() } }
        } else if viewModel.presentation.isVideo {
            FileVideoPreview(
                name: (viewModel.path as NSString).lastPathComponent,
                resolveURL: { [viewModel] in try await viewModel.resolveAssetURL() },
                actions: viewModel.mediaActions
            )
        } else if let contents {
            source(contents)
        } else {
            ProgressView(GoatL10n.sourceText("Loading file..."))
        }
    }

    @ViewBuilder var fullScreenPDF: some View {
        #if canImport(UIKit)
        if let url = viewModel.assetURL {
            FileFullScreenPDF(url: url, name: (viewModel.path as NSString).lastPathComponent,
                              fixture: isPreviewFixture, close: { viewModel.pdfPresented = false })
        } else {
            NavigationStack {
                ContentUnavailableView(GoatL10n.sourceText("Could not load PDF"), systemImage: "exclamationmark.triangle")
                    .toolbar { ToolbarItem(placement: .cancellationAction) { Button(GoatL10n.sourceText("Done")) { viewModel.pdfPresented = false } } }
            }
        }
        #else
        NavigationStack {
            Group {
                if let url = viewModel.assetURL { FilePdfPreview(url: url, fixture: isPreviewFixture) }
            }
            .toolbar { ToolbarItem(placement: .primaryAction) { Button(GoatL10n.sourceText("Done")) { viewModel.pdfPresented = false } } }
        }
        #endif
    }

    private var isPreviewFixture: Bool {
        viewModel.client is PreviewGoatCoreClient && ["fixtures/example.html", "fixtures/example.pdf"].contains(viewModel.path)
    }

    @ViewBuilder
    private func imageContent(_ data: Data) -> some View {
        FileCachedImageView(
            data: data,
            fileName: (viewModel.path as NSString).lastPathComponent,
            mediaActions: viewModel.mediaActions,
            onOpen: { viewModel.openImage() },
            failureView: { imageFailure }
        )
    }

    /// RN `FilePreviewModal.tsx:130-205` presents the native image viewer and closes on request.
    private var fullScreenImage: some View {
        FullScreenFileImage(state: viewModel.state, close: { viewModel.closeImage() }, retry: { Task { await viewModel.load() } })
    }

    private var imageFailure: some View {
        VStack {
            ContentUnavailableView(GoatL10n.sourceText("Image unavailable"), systemImage: "exclamationmark.triangle", description: Text(GoatL10n.sourceText("Try refreshing the file.")))
            Button(GoatL10n.sourceText("Retry")) { Task { await viewModel.load() } }
        }
    }

    private func source(_ contents: String) -> some View {
        FileSourceView(viewModel: viewModel, contents: contents, locale: locale)
    }

    private func copy(_ text: String) {
        #if canImport(UIKit)
        UIPasteboard.general.string = text
        #elseif canImport(AppKit)
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(text, forType: .string)
        #endif
    }
}

private struct FileCachedImageView<Failure: View>: View {
    @Environment(\.locale) private var locale
    let data: Data
    let fileName: String
    let mediaActions: FileMediaActionsModel?
    let onOpen: () -> Void
    @ViewBuilder let failureView: () -> Failure

    @State private var decoded: GoatCachedImage?
    @State private var decodedKey: String?
    @State private var failedKey: String?

    private let maxPixelDimension = 2048

    var body: some View {
        let key = GoatImageCache.dataCacheKey(for: data, maxPixelDimension: maxPixelDimension)
        let resolved = (decodedKey == key ? decoded : nil)
            ?? GoatImageCache.shared.cachedImage(forKey: key)
        Group {
            if let resolved {
                Button(action: onOpen) {
                    GoatAnimatedImageView(image: resolved)
                        .scaledToFit()
                }
                .buttonStyle(.plain)
                .accessibilityLabel(GoatL10n.sourceText("Open full-screen preview of \(fileName)"))
                .accessibilityHint(FileMediaActionsMenu.accessibilityHint(for: mediaActions, locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)) ?? "")
                .fileMediaActionsMenu(mediaActions)
            } else if failedKey == key || !GoatImageCache.hasValidImageHeader(in: data) {
                failureView()
            } else {
                ProgressView()
                    .frame(maxWidth: .infinity, minHeight: 160)
            }
        }
        .task(id: key) {
            if let hit = GoatImageCache.shared.cachedImage(forKey: key) {
                decodedKey = key
                decoded = hit
                failedKey = nil
                return
            }
            guard GoatImageCache.hasValidImageHeader(in: data) else {
                failedKey = key
                return
            }
            let result = await GoatImageCache.shared.decode(
                data: data,
                key: key,
                maxPixelDimension: maxPixelDimension
            )
            guard !Task.isCancelled else { return }
            if let result {
                decodedKey = key
                decoded = result
                failedKey = nil
            } else {
                failedKey = key
            }
        }
    }
}
