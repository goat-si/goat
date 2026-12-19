import PhotosUI
import SwiftUI
#if canImport(UIKit)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif

/// RN GoatBotComposer: "+" menu, message box, Stop or Send, in one floating 27pt capsule (MOBILE_COMPOSER.regular).
struct GoatBotComposerBar: View {
    @Environment(\.goatPalette) private var palette
    @Bindable var viewModel: GoatBotFullViewModel
    /// Headless renders draw the placeholder text instead of a live text field.
    let staticLayout: Bool

    @State private var showsPhotos = false
    @State private var photoSelection: [PhotosPickerItem] = []
    @State private var showsFiles = false
    @State private var showsCamera = false
    @State private var cameraGeneration = 0

    private var title: String { viewModel.bot?.name ?? "" }

    var body: some View {
        VStack(spacing: 6) {
            suggestionMenu
            composerCapsule
        }
    }

    /// RN GoatBotSuggestTray: the / and @ rows right above the box, shown only while something matches.
    @ViewBuilder
    private var suggestionMenu: some View {
        let items = viewModel.composerSuggestions
        if !items.isEmpty {
            ComposerTriggerMenuView(
                kind: viewModel.composerTrigger?.kind,
                rows: items.map { item in
                    ComposerTriggerRow(
                        id: item.id,
                        section: nil,
                        title: item.label,
                        subtitle: item.description,
                        symbol: Self.symbol(item.kind),
                        action: .insert(item.insert ?? "")
                    )
                },
                emptyMessage: "",
                onSelect: { row in
                    if let item = items.first(where: { $0.id == row.id }) { viewModel.pickSuggestion(item) }
                },
                onDismiss: { viewModel.dismissSuggestions() }
            )
            .padding(.horizontal, 12)
        }
    }

    private static func symbol(_ kind: GoatBotSuggestion.Kind) -> String {
        switch kind {
        case .machine: "desktopcomputer"
        case .thread: "text.bubble"
        case .command: "arrow.counterclockwise"
        }
    }

    private var composerCapsule: some View {
        GoatBotGlassGroup(spacing: 8) {
            VStack(alignment: .leading, spacing: 8) {
                if !viewModel.attachments.isEmpty {
                    GoatBotAttachmentStrip(attachments: viewModel.attachments, staticLayout: staticLayout) {
                        viewModel.removeAttachment(id: $0)
                    }
                    .padding(.top, 8)
                    .padding(.horizontal, 8)
                }
                HStack(alignment: .bottom, spacing: 2) {
                    if viewModel.showsComposerMenuButton {
                        if staticLayout { plusGlyph } else { plusMenu }
                    }
                    field
                        .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget, alignment: .leading)
                    trailingAction
                }
                .padding(.horizontal, 4)
                .padding(.vertical, 2)
            }
            .goatBotFloatingChrome(RoundedRectangle(cornerRadius: GoatTokens.Radius.composerCompact, style: .continuous))
        }
        .padding(.horizontal, 12)
        .padding(.bottom, 8)
        .photosPicker(isPresented: $showsPhotos, selection: $photoSelection, matching: .images)
        .onChange(of: photoSelection) { _, items in stagePhotos(items) }
        .fileImporter(isPresented: $showsFiles, allowedContentTypes: [.item], allowsMultipleSelection: true) { result in
            switch result {
            case .success(let urls): viewModel.stageFiles(urls)
            case .failure: break
            }
        }
        #if os(iOS)
        .fullScreenCover(isPresented: $showsCamera) {
            GoatBotCameraPicker { data in
                if let data {
                    viewModel.stageData(
                        data,
                        fileName: "photo.jpg",
                        mimeType: "image/jpeg",
                        failureTitle: GoatBotChatCopy.takePhotoFailed,
                        expectedGeneration: cameraGeneration
                    )
                }
            }
            .ignoresSafeArea()
        }
        #endif
    }

    @ViewBuilder
    private var field: some View {
        if staticLayout {
            Text(viewModel.composerText.isEmpty ? GoatBotChatCopy.placeholder(title) : viewModel.composerText)
                .font(.body)
                .foregroundStyle(viewModel.composerText.isEmpty ? palette.foregroundMuted.color : palette.foreground.color)
                .padding(.vertical, 11)
        } else {
            TextField(GoatBotChatCopy.placeholder(title), text: $viewModel.composerText, axis: .vertical)
                .font(.body)
                .lineLimit(1...6)
                .foregroundStyle(palette.foreground.color)
                .disabled(!viewModel.chatCanSend)
                .padding(.vertical, 11)
        }
    }

    /// The "+" as drawn at rest; ImageRenderer cannot draw a Menu, so headless renders use this.
    private var plusGlyph: some View {
        Image(systemName: "plus")
            .font(.system(size: 20, weight: .regular))
            .foregroundStyle(palette.icon.color)
            .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
            .opacity(viewModel.chatCanSend ? 1 : 0.5)
    }

    private var plusMenu: some View {
        Menu {
            ForEach(availableItems, id: \.self) { item in
                Button(role: item.isDestructive ? .destructive : nil) {
                    perform(item)
                } label: {
                    Label(item.title, systemImage: item.symbolName)
                }
            }
        } label: {
            Image(systemName: "plus")
                .font(.system(size: 20, weight: .regular))
                .foregroundStyle(palette.icon.color)
                .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
                .contentShape(Circle())
        }
        .menuStyle(.button)
        .buttonStyle(.plain)
        .disabled(!viewModel.chatCanSend)
        .opacity(viewModel.chatCanSend ? 1 : 0.5)
        .accessibilityLabel(GoatBotChatCopy.addToMessage)
        .accessibilityHint(viewModel.chatCanSend ? "" : GoatBotChatCopy.addDisabledHint)
    }

    private var availableItems: [GoatBotComposerMenuItem] {
        #if os(iOS)
        return viewModel.composerMenuItems
        #else
        return viewModel.composerMenuItems.filter { $0 != .takePhoto }
        #endif
    }

    private func perform(_ item: GoatBotComposerMenuItem) {
        switch item {
        case .photoLibrary: showsPhotos = true
        case .takePhoto: openCamera()
        case .chooseFiles: showsFiles = true
        case .newRoutine: viewModel.newRoutine()
        case .resetSession: Task { await viewModel.resetSession() }
        case .resetBotMemory: viewModel.requestResetBotMemory()
        }
    }

    private func openCamera() {
        #if os(iOS)
        if UIImagePickerController.isSourceTypeAvailable(.camera) {
            cameraGeneration = viewModel.generation
            showsCamera = true
        } else {
            viewModel.reportAttachmentFailure(
                title: GoatBotChatCopy.cameraUnavailableTitle,
                message: GoatBotChatCopy.cameraUnavailableMessage
            )
        }
        #endif
    }

    private func stagePhotos(_ items: [PhotosPickerItem]) {
        guard !items.isEmpty else { return }
        photoSelection = []
        let generation = viewModel.generation
        Task {
            for (index, item) in items.enumerated() {
                let type = item.supportedContentTypes.first
                let name = "photo-\(index + 1).\(type?.preferredFilenameExtension ?? "jpg")"
                do {
                    guard let data = try await item.loadTransferable(type: Data.self) else { continue }
                    viewModel.stageData(
                        data,
                        fileName: name,
                        mimeType: type?.preferredMIMEType ?? "image/jpeg",
                        failureTitle: GoatBotChatCopy.attachFailed,
                        expectedGeneration: generation
                    )
                } catch {
                    viewModel.reportAttachmentFailure(
                        title: GoatBotChatCopy.attachFailed,
                        message: "Failed to read '\(name)'.",
                        expectedGeneration: generation
                    )
                }
            }
        }
    }

    @ViewBuilder
    private var trailingAction: some View {
        if viewModel.showsStop {
            Button {
                Task { await viewModel.stop() }
            } label: {
                Image(systemName: "stop.fill")
                    .font(.system(size: 13, weight: .bold))
                    .foregroundStyle(GoatHexColor(hex: 0xFFFFFF).color)
                    .frame(width: 34, height: 34)
                    .background(palette.danger.color, in: Circle())
                    .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
            }
            .buttonStyle(.plain)
            .disabled(viewModel.stopPending)
            .opacity(viewModel.stopPending ? 0.5 : 1)
            .accessibilityLabel(viewModel.stopPending ? GoatBotChatCopy.stopping(title) : GoatBotChatCopy.stop(title))
        } else {
            Button {
                viewModel.send()
            } label: {
                Image(systemName: "arrow.up")
                    .font(.system(size: 15, weight: .semibold))
                    .foregroundStyle(palette.primaryForeground.color)
                    .frame(width: 34, height: 34)
                    .background(palette.primary.color, in: Circle())
                    .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
            }
            .buttonStyle(.plain)
            .disabled(!viewModel.canSubmit)
            .opacity(viewModel.canSubmit ? 1 : 0.35)
            .accessibilityLabel("Send message")
        }
    }
}

/// RN ComposerAttachmentStrip: 72pt tiles with a remove button on each.
struct GoatBotAttachmentStrip: View {
    @Environment(\.goatPalette) private var palette
    let attachments: [ComposerAttachmentItem]
    let staticLayout: Bool
    let onRemove: (String) -> Void

    var body: some View {
        if staticLayout {
            tiles
        } else {
            ScrollView(.horizontal, showsIndicators: false) { tiles }
        }
    }

    private var tiles: some View {
        HStack(spacing: 10) {
            ForEach(attachments) { item in
                ZStack(alignment: .topTrailing) {
                    tile(item)
                    Button {
                        onRemove(item.id)
                    } label: {
                        Image(systemName: "xmark")
                            .font(.system(size: 9, weight: .bold))
                            .foregroundStyle(GoatHexColor(hex: 0xFFFFFF).color)
                            .frame(width: GoatBotFullMetrics.attachmentRemove, height: GoatBotFullMetrics.attachmentRemove)
                            .background(Color.black.opacity(0.55), in: Circle())
                    }
                    .buttonStyle(.plain)
                    .padding(4)
                    .accessibilityLabel(GoatBotChatCopy.removeAttachment(item.fileName))
                }
            }
        }
    }

    @ViewBuilder
    private func tile(_ item: ComposerAttachmentItem) -> some View {
        let shape = RoundedRectangle(cornerRadius: GoatBotFullMetrics.attachmentRadius, style: .continuous)
        if item.mimeType.hasPrefix("image/"), let image = GoatBotLocalImage.load(item.localURI) {
            image
                .resizable()
                .scaledToFill()
                .frame(width: GoatBotFullMetrics.attachmentTile, height: GoatBotFullMetrics.attachmentTile)
                .clipShape(shape)
                .accessibilityLabel("Open \(item.fileName)")
        } else {
            VStack(spacing: 4) {
                Image(systemName: "doc")
                    .font(.system(size: 22))
                    .foregroundStyle(palette.iconMuted.color)
                Text(item.fileName)
                    .font(.caption2)
                    .foregroundStyle(palette.foreground.color)
                    .lineLimit(1)
                    .padding(.horizontal, 4)
            }
            .frame(width: GoatBotFullMetrics.attachmentTile, height: GoatBotFullMetrics.attachmentTile)
            .background(palette.groupedCard.color, in: shape)
            .accessibilityLabel("Open \(item.fileName)")
        }
    }
}

enum GoatBotLocalImage {
    static func load(_ uri: String) -> Image? {
        guard let url = URL(string: uri), let data = try? Data(contentsOf: url) else { return nil }
        #if canImport(UIKit)
        return UIImage(data: data).map { Image(uiImage: $0) }
        #elseif canImport(AppKit)
        return NSImage(data: data).map { Image(nsImage: $0) }
        #else
        return nil
        #endif
    }
}

#if os(iOS)
/// The system camera for Take Photo; returns a JPEG or nil when cancelled.
struct GoatBotCameraPicker: UIViewControllerRepresentable {
    let onFinish: (Data?) -> Void

    func makeUIViewController(context: Context) -> UIImagePickerController {
        let picker = UIImagePickerController()
        picker.sourceType = .camera
        picker.delegate = context.coordinator
        return picker
    }

    func updateUIViewController(_ controller: UIImagePickerController, context: Context) {}

    func makeCoordinator() -> Coordinator { Coordinator(onFinish: onFinish) }

    final class Coordinator: NSObject, UIImagePickerControllerDelegate, UINavigationControllerDelegate {
        let onFinish: (Data?) -> Void

        init(onFinish: @escaping (Data?) -> Void) { self.onFinish = onFinish }

        func imagePickerController(_ picker: UIImagePickerController, didFinishPickingMediaWithInfo info: [UIImagePickerController.InfoKey: Any]) {
            let image = info[.originalImage] as? UIImage
            onFinish(image?.jpegData(compressionQuality: 0.9))
            picker.dismiss(animated: true)
        }

        func imagePickerControllerDidCancel(_ picker: UIImagePickerController) {
            onFinish(nil)
            picker.dismiss(animated: true)
        }
    }
}
#endif

