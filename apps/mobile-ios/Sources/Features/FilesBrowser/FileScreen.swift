import SwiftUI
#if canImport(UIKit)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif

/// RN `ThreadFilesRouteScreen.tsx:120-225,751-860`: file preview, source and actions.
struct FileScreen: View {
    @State var viewModel: FileScreenViewModel
    @Environment(\.goatPalette) private var palette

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
            content
        }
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
                    if viewModel.actions.contains(.preview) {
                        Button("Preview", systemImage: "eye") { viewModel.mode = .preview }
                        Button("Source", systemImage: "doc.text") { viewModel.mode = .source }
                    }
                    if viewModel.actions.contains(.wordWrap) {
                        Button(viewModel.wordWrap ? "Disable word wrap" : "Enable word wrap") { viewModel.wordWrap.toggle() }
                        if viewModel.actions.contains(.selectText) {
                            Button(viewModel.selectingText ? "Done selecting" : "Select text") { viewModel.selectingText.toggle() }
                        }
                    }
                    Button("Copy path") { copy(viewModel.path) }
                    if case .content(let file) = viewModel.state {
                        Button(file.truncated ? "Copy preview" : "Copy contents") { copy(file.contents) }
                    }
                    if viewModel.actions.contains(.refresh) {
                        Button("Refresh", systemImage: "arrow.clockwise") { Task { await viewModel.load() } }
                    }
                } label: { Image(systemName: "ellipsis.circle").foregroundStyle(palette.foreground.color) }.accessibilityLabel("File actions")
            }
        }
        .task { if case .loading = viewModel.state { await viewModel.load() } }
        #if os(iOS)
        .fullScreenCover(isPresented: $viewModel.imagePresented) { fullScreenImage }
        #else
        .sheet(isPresented: $viewModel.imagePresented) { fullScreenImage }
        #endif
    }

    @ViewBuilder private var content: some View {
        switch viewModel.state {
        case .loading: ProgressView("Loading file...")
        case .directory: EmptyView()
        case .failed(let message):
            GoatErrorStateView(title: "File unavailable", message: message, onRetry: { Task { await viewModel.load() } })
        case .image(let data):
            imageContent(data)
        case .content(let file):
            VStack(alignment: .leading) {
                if file.truncated {
                    VStack(alignment: .leading) { Text("Partial file").bold(); Text("Preview limited to the first 1 MB of a truncated file.") }
                        .font(.caption).padding()
                }
                if viewModel.mode == .preview {
                    ScrollView { ThreadMarkdownRendererView(blocks: viewModel.markdownBlocks).padding() }
                } else { source(file.contents) }
            }
        }
    }

    @ViewBuilder
    private func imageContent(_ data: Data) -> some View {
        #if canImport(UIKit)
        if let image = UIImage(data: data) {
            Button { viewModel.openImage() } label: { Image(uiImage: image).resizable().scaledToFit() }
                .buttonStyle(.plain).accessibilityLabel("Open full-screen preview of \((viewModel.path as NSString).lastPathComponent)")
        } else { imageFailure }
        #elseif canImport(AppKit)
        if let image = NSImage(data: data) {
            Button { viewModel.openImage() } label: { Image(nsImage: image).resizable().scaledToFit() }
                .buttonStyle(.plain).accessibilityLabel("Open full-screen preview of \((viewModel.path as NSString).lastPathComponent)")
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
            }.onAppear { if let line = viewModel.presentation.line { proxy.scrollTo(line, anchor: .top) } }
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
