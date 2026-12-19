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
    @Environment(\.openURL) private var openURL

    var body: some View {
        // A folder replaces this screen's chrome with the Files browser's own (P6G2-04).
        if case .directory = viewModel.state {
            DirectoryFileScreen(viewModel: viewModel.directoryBrowser())
        } else {
            fileBody
        }
    }

    private var fileBody: some View {
        VStack(spacing: 0) {
            if viewModel.presentation.hasModeSwitch {
                Picker("File mode", selection: $viewModel.mode) {
                    Text("Preview").tag(FilePresentation.Mode.preview)
                    Text("Source").tag(FilePresentation.Mode.source)
                }.pickerStyle(.segmented).padding()
            }
            content.frame(maxWidth: .infinity, maxHeight: .infinity)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
        .background(palette.screen.color)
        .tint(palette.foreground.color)
        .navigationTitle((viewModel.path as NSString).lastPathComponent)
        #if os(iOS)
        .navigationBarTitleDisplayMode(.inline)
        #endif
        .toolbar {
            ToolbarItem(placement: .principal) {
                VStack(spacing: 1) {
                    Text((viewModel.path as NSString).lastPathComponent).font(.headline)
                    Text(viewModel.path).font(.caption).foregroundStyle(palette.foregroundMuted.color).lineLimit(1)
                }
            }
            ToolbarItem(placement: .primaryAction) {
                Menu {
                    // RN draws Preview / Source as an inline section with the active mode checked (`ThreadFilesHeaders.tsx:125-136`).
                    let modes = FileActionsMenu.modeItems(viewModel.presentation)
                    if !modes.isEmpty {
                        Picker("File mode", selection: $viewModel.mode) {
                            ForEach(modes, id: \.mode) { item in Label(item.title, systemImage: item.symbol).tag(item.mode) }
                        }.pickerStyle(.inline)
                    }
                    if viewModel.actions.contains(.wordWrap) {
                        Button(viewModel.wordWrap ? "Disable word wrap" : "Enable word wrap", systemImage: FileActionsMenu.symbol(for: .wordWrap)) { viewModel.wordWrap.toggle() }
                        if viewModel.actions.contains(.selectText) {
                            Button(viewModel.selectingText ? "Done selecting" : "Select text", systemImage: FileActionsMenu.symbol(for: .selectText)) { viewModel.selectingText.toggle() }
                        }
                    }
                    if let media = viewModel.mediaActions {
                        ForEach(media.actions) { action in
                            Button(action.title, systemImage: action.systemImage) { media.start(action) }
                                .disabled(action.isDisabled)
                        }
                    } else {
                        Button("Copy path", systemImage: FileActionsMenu.symbol(for: .copyPath)) { copy(viewModel.path) }
                    }
                    if case .content(let file) = viewModel.state {
                        Button(file.truncated ? "Copy preview" : "Copy contents", systemImage: FileActionsMenu.symbol(for: .copyContents)) { copy(file.contents) }
                    }
                    if viewModel.actions.contains(.openPDF) {
                        Button("Open PDF", systemImage: "arrow.up.left.and.arrow.down.right") { viewModel.pdfPresented = true }
                    }
                    if viewModel.actions.contains(.openSafari), let url = viewModel.assetURL {
                        Button("Open in Safari", systemImage: "safari") {
                            if FileNavigationPolicy.allowsExternal(url.absoluteString) { openURL(url) }
                        }
                    }
                    if viewModel.actions.contains(.refresh) {
                        Button("Refresh", systemImage: "arrow.clockwise") { Task { await viewModel.retryPreview() } }
                    }
                } label: { Image(systemName: "ellipsis.circle").foregroundStyle(palette.foreground.color) }.accessibilityLabel("File actions")
            }
        }
        .fileInspectorControls(inspector)
        .task { if case .loading = viewModel.state { await viewModel.load() } }
        .onChange(of: viewModel.mode) { _, _ in Task { await viewModel.load() } }
        .fileMediaActionsAlert(viewModel.mediaActions)
        .onDisappear { viewModel.mediaActions?.cancelPending() }
        #if os(iOS)
        .fullScreenCover(isPresented: $viewModel.imagePresented) { fullScreenImage }
        .fullScreenCover(isPresented: $viewModel.pdfPresented) { fullScreenPDF }
        #else
        .sheet(isPresented: $viewModel.imagePresented) { fullScreenImage }
        .sheet(isPresented: $viewModel.pdfPresented) { fullScreenPDF }
        #endif
    }

    @ViewBuilder private var content: some View {
        switch viewModel.state {
        case .loading: ProgressView(viewModel.presentation.isBrowser || viewModel.presentation.isSVG ? "Preparing preview…" : "Loading file...")
        case .directory: EmptyView()
        case .failed(let message):
            if let failure = viewModel.assetFailure {
                FilePreviewFailureView(failure: failure, environmentLabel: viewModel.environmentLabel) {
                    Task { if failure == .disconnected { await viewModel.retryConnection() } else { await viewModel.retryPreview() } }
                }
            } else {
                GoatErrorStateView(title: "File unavailable", message: message, onRetry: { Task { await viewModel.load() } })
            }
        case .image(let data):
            imageContent(data)
        case .asset(let url):
            if viewModel.presentation.isPDF { FilePdfPreview(url: url, fixture: isPreviewFixture) }
            else if viewModel.presentation.isBrowser || viewModel.presentation.isSVG {
                FileWebPreview(url: url, fixtureHTML: isPreviewFixture ? PreviewFileFixtures.html : nil)
            }
            else { mediaPreview(contents: nil) }
        case .content(let file):
            VStack(alignment: .leading) {
                if file.truncated {
                    VStack(alignment: .leading) { Text("Partial file").bold(); Text("Preview limited to the first 1 MB of a truncated file.") }
                        .font(.caption).padding()
                }
                if viewModel.mode == .preview && viewModel.presentation.delimiter != nil {
                    mediaPreview(contents: file.contents)
                } else if viewModel.mode == .preview {
                    ScrollView { ThreadMarkdownRendererView(blocks: viewModel.markdownBlocks).padding() }
                } else { source(file.contents) }
            }
        }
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
            ProgressView("Loading file...")
        }
    }

    @ViewBuilder var fullScreenPDF: some View {
        #if canImport(UIKit)
        if let url = viewModel.assetURL {
            FileFullScreenPDF(url: url, name: (viewModel.path as NSString).lastPathComponent,
                              fixture: isPreviewFixture, close: { viewModel.pdfPresented = false })
        } else {
            NavigationStack {
                ContentUnavailableView("Could not load PDF", systemImage: "exclamationmark.triangle")
                    .toolbar { ToolbarItem(placement: .cancellationAction) { Button("Done") { viewModel.pdfPresented = false } } }
            }
        }
        #else
        NavigationStack {
            Group {
                if let url = viewModel.assetURL { FilePdfPreview(url: url, fixture: isPreviewFixture) }
            }
            .toolbar { ToolbarItem(placement: .primaryAction) { Button("Done") { viewModel.pdfPresented = false } } }
        }
        #endif
    }

    private var isPreviewFixture: Bool {
        viewModel.client is PreviewGoatCoreClient && ["fixtures/example.html", "fixtures/example.pdf"].contains(viewModel.path)
    }

    @ViewBuilder
    private func imageContent(_ data: Data) -> some View {
        #if canImport(UIKit)
        if let image = UIImage(data: data) {
            Button { viewModel.openImage() } label: { Image(uiImage: image).resizable().scaledToFit() }
                .buttonStyle(.plain).accessibilityLabel("Open full-screen preview of \((viewModel.path as NSString).lastPathComponent)")
                .accessibilityHint(FileMediaActionsMenu.accessibilityHint(for: viewModel.mediaActions) ?? "")
                .fileMediaActionsMenu(viewModel.mediaActions)
        } else { imageFailure }
        #elseif canImport(AppKit)
        if let image = NSImage(data: data) {
            Button { viewModel.openImage() } label: { Image(nsImage: image).resizable().scaledToFit() }
                .buttonStyle(.plain).accessibilityLabel("Open full-screen preview of \((viewModel.path as NSString).lastPathComponent)")
                .accessibilityHint(FileMediaActionsMenu.accessibilityHint(for: viewModel.mediaActions) ?? "")
                .fileMediaActionsMenu(viewModel.mediaActions)
        } else { imageFailure }
        #endif
    }

    /// RN `FilePreviewModal.tsx:130-205` presents the native image viewer and closes on request.
    private var fullScreenImage: some View {
        FullScreenFileImage(state: viewModel.state, close: { viewModel.closeImage() }, retry: { Task { await viewModel.load() } })
    }

    private var imageFailure: some View {
        VStack {
            ContentUnavailableView("Image unavailable", systemImage: "exclamationmark.triangle", description: Text("Try refreshing the file."))
            Button("Retry") { Task { await viewModel.load() } }
        }
    }

    private func source(_ contents: String) -> some View {
        ScrollViewReader { proxy in
            ScrollView(viewModel.wordWrap ? Axis.Set.vertical : Axis.Set([.vertical, .horizontal])) {
                LazyVStack(alignment: .leading, spacing: 0) {
                    ForEach(Array(contents.components(separatedBy: "\n").enumerated()), id: \.offset) { index, line in
                        HStack(alignment: .top, spacing: 12) {
                            Text("\(index + 1)").foregroundStyle(palette.foregroundMuted.color).frame(width: 40, alignment: .trailing)
                            sourceText(line)
                        }.font(GoatTokens.Typography.mono).id(index + 1)
                    }
                }.padding()
            }
            .onAppear { if let line = viewModel.presentation.line { proxy.scrollTo(line, anchor: .top) } }
            .onChange(of: viewModel.presentation.line) { _, line in
                if let line { proxy.scrollTo(line, anchor: .top) }
            }
        }
    }

    @ViewBuilder
    private func sourceText(_ line: String) -> some View {
        if viewModel.selectingText {
            Text(line.isEmpty ? " " : line).textSelection(.enabled)
                .fixedSize(horizontal: !viewModel.wordWrap, vertical: true)
        } else {
            Text(line.isEmpty ? " " : line).textSelection(.disabled)
                .fixedSize(horizontal: !viewModel.wordWrap, vertical: true)
        }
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
