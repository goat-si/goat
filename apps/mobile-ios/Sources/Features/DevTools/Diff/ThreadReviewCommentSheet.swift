import SwiftUI
import UniformTypeIdentifiers
#if canImport(PhotosUI)
import PhotosUI
#endif
#if canImport(UIKit)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif

/// Presentation detent constants for `ThreadReviewCommentSheet` (`P0-11`).
/// Expands to `.large` when focused so `autoFocus: true` never traps the Submit bar under the keyboard.
public enum ThreadReviewCommentSheetLayout {
    public static let defaultFraction: CGFloat = 0.75
    public static let supportsLargeDetent: Bool = true
}

/// Native iOS port of RN `ReviewCommentComposerSheet` (`apps/mobile/src/features/review/ReviewCommentComposerSheet.tsx`).
public struct ThreadReviewCommentSheet: View {
    private static let previewMaxLines = 5
    private static let previewRowHeight: CGFloat = 24

    @Environment(\.goatPalette) private var palette
    @Environment(\.dismiss) private var dismiss
    @Environment(\.locale) private var locale
    @Environment(GoatNavigator.self) private var navigator: GoatNavigator?

    public let thread: GoatThreadRef
    public let client: any GoatCoreClientProtocol
    private let commentStore: ThreadReviewCommentSelectionStore
    private let preferences: SettingsPreferences

    @State private var viewModel: ThreadReviewCommentViewModel
    @State private var selectedDetent: PresentationDetent = .fraction(ThreadReviewCommentSheetLayout.defaultFraction)
    @FocusState private var isCommentFocused: Bool
    @State private var asksToDiscard = false
    #if canImport(PhotosUI)
    @State private var selectedPhotoItems: [PhotosPickerItem] = []
    #endif

    public init(thread: GoatThreadRef, client: any GoatCoreClientProtocol) {
        self.thread = thread
        self.client = client
        self.commentStore = .shared
        self.preferences = .app
        _viewModel = State(initialValue: ThreadReviewCommentViewModel(thread: thread, client: client))
    }

    init(
        thread: GoatThreadRef,
        client: any GoatCoreClientProtocol,
        commentStore: ThreadReviewCommentSelectionStore = .shared,
        preferences: SettingsPreferences = .app
    ) {
        self.thread = thread
        self.client = client
        self.commentStore = commentStore
        self.preferences = preferences
        _viewModel = State(initialValue: ThreadReviewCommentViewModel(thread: thread, client: client))
    }

    private func localizedSelectionLabel(for target: ReviewCommentTarget) -> String {
        let locale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        let lines = target.selectedLines
        let first = lines.first?.unifiedLineNumber
        let last = lines.last?.unifiedLineNumber
        if lines.count == 1 {
            if let first { return GoatL10n.sourceText("Line \(first)", locale: locale) }
            return GoatL10n.sourceText("File comment", locale: locale)
        }
        if let first, let last, first < last {
            return GoatL10n.sourceText("Lines \(first)-\(last)", locale: locale)
        }
        return GoatL10n.sourceText("\(lines.count) lines selected", locale: locale)
    }

    private func localizedErrorMessage(_ message: String) -> String {
        let locale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        let max = ThreadReviewCommentViewModel.maxAttachments
        switch message {
        case "Could not paste image": return GoatL10n.sourceText("Could not paste image", locale: locale)
        case "Unsupported image format.": return GoatL10n.sourceText("Unsupported image format.", locale: locale)
        case "Could not load selected image.": return GoatL10n.sourceText("Could not load selected image.", locale: locale)
        case "You can attach up to \(max) files per message or question response.":
            return GoatL10n.sourceText("You can attach up to \(max) files per message or question response.", locale: locale)
        default: return message
        }
    }

    private var target: ReviewCommentTarget? {
        commentStore.activeTarget
    }

    public var body: some View {
        VStack(spacing: 0) {
            headerBar
                .padding(.horizontal, 20)
                .padding(.top, 12)
                .padding(.bottom, 8)

            if let target {
                ScrollView(.vertical, showsIndicators: true) {
                    composerBody(for: target)
                }
                .scrollDismissesKeyboard(.interactively)
            } else {
                emptySelectionCard
                    .padding(.horizontal, 20)
                    .padding(.top, 8)
                Spacer()
            }
        }
        .safeAreaInset(edge: .bottom, spacing: 0) {
            if let target {
                VStack(spacing: 0) {
                    Divider().overlay(palette.hairlineColor)
                    bottomBar(for: target)
                }
                .background(palette.sheet.color)
            }
        }
        .background(palette.sheet.color.ignoresSafeArea())
        .presentationDetents(
            [.fraction(ThreadReviewCommentSheetLayout.defaultFraction), .large],
            selection: $selectedDetent
        )
        .presentationDragIndicator(.visible)
        .goatKeepsUnsavedText(hasUnsavedText, asksToDiscard: $asksToDiscard, onDiscard: dismissSheet)
        .onAppear {
            if target != nil {
                selectedDetent = .large
                isCommentFocused = true
            }
        }
        .onChange(of: isCommentFocused) { _, focused in
            if focused {
                selectedDetent = .large
            }
        }
        #if canImport(PhotosUI)
        .onChange(of: selectedPhotoItems) { _, items in
            guard !items.isEmpty else { return }
            let picked = items
            selectedPhotoItems = []
            Task { await loadPickedPhotos(picked) }
        }
        #endif
        .reviewCommentImagePreview(
            attachments: viewModel.attachments,
            selectedID: $viewModel.previewedAttachmentID
        )
    }

    // MARK: - Header

    private var hasUnsavedText: Bool { !viewModel.commentText.isBlank || !viewModel.attachments.isEmpty }

    private var headerBar: some View {
        HStack {
            Button { if hasUnsavedText { asksToDiscard = true } else { dismissSheet() } } label: {
                Image(systemName: "xmark")
                    .font(.system(size: 17, weight: .regular))
                    .foregroundStyle(palette.icon.color)
                    .frame(width: 44, height: 44)
                    .background(Circle().fill(palette.card.color.opacity(0.75)))
                    .contentShape(Circle())
            }
            .buttonStyle(GoatPlainChromeButtonStyle())
            .accessibilityLabel(GoatL10n.sourceText("Close", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))

            Spacer()

            Text(GoatL10n.sourceText("Add Comment", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
                .font(.system(size: 18, weight: .bold))
                .foregroundStyle(palette.foreground.color)

            Spacer()

            Color.clear
                .frame(width: 44, height: 44)
        }
    }

    // MARK: - Empty State

    private var emptySelectionCard: some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(GoatL10n.sourceText("No selection", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
                .font(.system(size: 16, weight: .bold))
                .foregroundStyle(palette.foreground.color)
            Text(GoatL10n.sourceText("Select a diff line or range first.", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
                .font(.system(size: 14, weight: .regular))
                .foregroundStyle(palette.foregroundMuted.color)
                .fixedSize(horizontal: false, vertical: true)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.horizontal, 16)
        .padding(.vertical, 20)
        .background(palette.card.color)
        .clipShape(RoundedRectangle(cornerRadius: GoatTokens.Radius.expandedCard, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: GoatTokens.Radius.expandedCard, style: .continuous)
                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
        )
    }

    // MARK: - Composer Body

    private func composerBody(for target: ReviewCommentTarget) -> some View {
        @Bindable var bindableModel = viewModel
        let selectedLines = target.selectedLines
        let previewVisibleCount = max(1, min(selectedLines.count, Self.previewMaxLines))
        let previewHeight = CGFloat(previewVisibleCount) * Self.previewRowHeight + 8

        return VStack(alignment: .leading, spacing: 16) {
            VStack(alignment: .leading, spacing: 4) {
                Text(localizedSelectionLabel(for: target).uppercased())
                    .font(.system(size: 12, weight: .semibold))
                    .foregroundStyle(palette.foregroundMuted.color)

                Text(target.filePath)
                    .font(.system(size: 12, weight: .regular, design: .monospaced))
                    .foregroundStyle(palette.foregroundMuted.color)
                    .lineLimit(2)
                    .truncationMode(.middle)
            }
            .padding(.horizontal, 4)

            codePreviewCard(lines: selectedLines, height: previewHeight)

            VStack(alignment: .leading, spacing: 8) {
                Text(GoatL10n.sourceText("Comment", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
                    .font(.system(size: 14, weight: .semibold))
                    .foregroundStyle(palette.foreground.color)

                VStack(alignment: .leading, spacing: 0) {
                    ZStack(alignment: .topLeading) {
                        if viewModel.commentText.isEmpty {
                            Text(GoatL10n.sourceText("Leave a comment...", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
                                .font(GoatTokens.Typography.body)
                                .foregroundStyle(palette.iconMuted.color)
                                .padding(.horizontal, 16)
                                .padding(.vertical, 14)
                                .allowsHitTesting(false)
                        }

                        #if canImport(UIKit)
                        ReviewCommentPasteTextView(
                            text: $bindableModel.commentText,
                            foregroundColor: UIColor(palette.foreground.color),
                            tintColor: UIColor(palette.focus.color),
                            autoFocus: true,
                            onPasteImages: { datas in
                                viewModel.pasteImages(datas)
                            }
                        )
                        .padding(.horizontal, 12)
                        .padding(.vertical, 8)
                        .frame(minHeight: 132, maxHeight: .infinity)
                        .accessibilityLabel(GoatL10n.sourceText("Comment text", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
                        #else
                        TextEditor(text: $bindableModel.commentText)
                            .font(GoatTokens.Typography.body)
                            .foregroundStyle(palette.foreground.color)
                            .scrollContentBackground(.hidden)
                            .padding(.horizontal, 12)
                            .padding(.vertical, 8)
                            .frame(minHeight: 132, maxHeight: .infinity)
                            .tint(palette.focus.color)
                            .focused($isCommentFocused)
                            .accessibilityLabel(GoatL10n.sourceText("Comment text", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
                        #endif
                    }

                    if !viewModel.attachments.isEmpty {
                        attachmentStrip
                            .padding(.horizontal, 14)
                            .padding(.bottom, 12)
                            .padding(.top, 6)
                    }
                }
                .background(palette.card.color)
                .clipShape(RoundedRectangle(cornerRadius: 20, style: .continuous))
                .overlay(
                    RoundedRectangle(cornerRadius: 20, style: .continuous)
                        .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                )
                #if os(macOS)
                .onPasteCommand(of: [UTType.image]) { providers in
                    handleMacPaste(providers)
                }
                #endif

                if let errorMessage = viewModel.errorMessage, !errorMessage.isEmpty {
                    Text(localizedErrorMessage(errorMessage))
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.danger.color)
                        .padding(.horizontal, 4)
                }
            }
            .frame(maxHeight: .infinity)
        }
        .padding(.horizontal, 20)
        .padding(.top, 8)
        .padding(.bottom, 12)
    }

    private var attachmentStrip: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 10) {
                ForEach(viewModel.attachments) { attachment in
                    ZStack(alignment: .topTrailing) {
                        Button {
                            viewModel.openAttachmentPreview(id: attachment.id)
                        } label: {
                            attachmentThumbnail(attachment)
                                .frame(width: 60, height: 60)
                                .clipShape(RoundedRectangle(cornerRadius: 16, style: .continuous))
                                .overlay(
                                    RoundedRectangle(cornerRadius: 16, style: .continuous)
                                        .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.hairlineWidth)
                                )
                        }
                        .buttonStyle(GoatPlainChromeButtonStyle())
                        .accessibilityLabel(GoatL10n.sourceText("Preview \(attachment.filename)", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))

                        Button {
                            viewModel.removeAttachment(id: attachment.id)
                        } label: {
                            Image(systemName: "xmark")
                                .font(.system(size: 12, weight: .bold))
                                .foregroundStyle(palette.primaryForeground.color)
                                .frame(width: 22, height: 22)
                                .background(Circle().fill(palette.primary.color))
                                .frame(width: 34, height: 34)
                                .contentShape(Circle())
                        }
                        .buttonStyle(GoatPlainChromeButtonStyle())
                        .offset(x: 11, y: -11)
                        .accessibilityLabel(GoatL10n.sourceText("Remove \(attachment.filename)", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
                    }
                    .padding(.top, 6)
                    .padding(.trailing, 6)
                }
            }
        }
    }

    @ViewBuilder
    private func attachmentThumbnail(_ attachment: ThreadReviewCommentImageAttachment) -> some View {
        #if canImport(UIKit)
        if let uiImage = UIImage(data: attachment.data) {
            Image(uiImage: uiImage)
                .resizable()
                .scaledToFill()
        } else {
            attachmentPlaceholder
        }
        #elseif canImport(AppKit)
        if let nsImage = NSImage(data: attachment.data) {
            Image(nsImage: nsImage)
                .resizable()
                .scaledToFill()
        } else {
            attachmentPlaceholder
        }
        #else
        attachmentPlaceholder
        #endif
    }

    private var attachmentPlaceholder: some View {
        ZStack {
            palette.groupedCard.color
            Image(systemName: "photo")
                .font(.system(size: 20, weight: .medium))
                .foregroundStyle(palette.iconMuted.color)
        }
    }

    private func codePreviewCard(lines: [ReviewRenderableLineRow], height: CGFloat) -> some View {
        let fontSize = max(GoatTypography.minimumPointSize, CGFloat(preferences.document.resolvedCodeFontSize))

        return ScrollView(.vertical, showsIndicators: lines.count > Self.previewMaxLines) {
            ScrollView(.horizontal, showsIndicators: false) {
                VStack(alignment: .leading, spacing: 0) {
                    ForEach(lines) { line in
                        HStack(spacing: 0) {
                            Rectangle()
                                .fill(changeBarColor(for: line.change))
                                .frame(width: 3, height: Self.previewRowHeight)

                            Text(line.unifiedLineNumber.map(String.init) ?? "")
                                .font(.system(size: 12, weight: .regular, design: .monospaced))
                                .foregroundStyle(palette.foregroundMuted.color)
                                .goatTabularDigits()
                                .frame(width: 38, alignment: .trailing)
                                .padding(.trailing, 8)

                            Text(line.content.isEmpty ? " " : line.content)
                                .font(.system(size: fontSize, weight: .regular, design: .monospaced))
                                .foregroundStyle(palette.foreground.color)
                                .lineLimit(1)
                                .fixedSize(horizontal: true, vertical: false)
                                .padding(.trailing, 12)
                        }
                        .frame(minWidth: 340, maxWidth: .infinity, minHeight: Self.previewRowHeight, alignment: .leading)
                        .background(rowSurfaceColor(for: line.change))
                    }
                }
                .padding(.vertical, 4)
            }
        }
        .frame(height: height)
        .background(palette.card.color)
        .clipShape(RoundedRectangle(cornerRadius: GoatTokens.Radius.expandedCard, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: GoatTokens.Radius.expandedCard, style: .continuous)
                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
        )
    }

    // MARK: - Bottom Bar (RN ReviewCommentComposerSheet.tsx:351-368)

    private func bottomBar(for target: ReviewCommentTarget) -> some View {
        let iconColor = palette.icon.color
        let pillFill = palette.groupedCard.color
        let pillBorder = palette.border.color
        return HStack(spacing: 12) {
            #if canImport(PhotosUI)
            PhotosPicker(
                selection: $selectedPhotoItems,
                maxSelectionCount: max(1, viewModel.remainingAttachmentSlots),
                matching: .images
            ) {
                Image(systemName: "plus")
                    .font(.system(size: 16, weight: .semibold))
                    .foregroundStyle(iconColor)
                    .frame(width: 44, height: 44)
                    .background(Circle().fill(pillFill))
                    .overlay(
                        Circle().strokeBorder(pillBorder, lineWidth: GoatTokens.Layout.hairlineWidth)
                    )
                    .contentShape(Circle())
            }
            .disabled(viewModel.remainingAttachmentSlots == 0)
            .accessibilityLabel(GoatL10n.sourceText("Add image", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
            #endif

            if viewModel.isPreparingImages {
                ProgressView()
                    .accessibilityLabel(FilesL10n.text("Preparing images", ko: "이미지 준비 중", GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
            }

            Spacer()

            GoatPrimaryButton(
                GoatL10n.sourceText("Comment", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)),
                systemImage: "arrow.up",
                isDisabled: !viewModel.canSubmit(target: target)
            ) {
                Task {
                    if await viewModel.submit(target: target) {
                        dismissSheet()
                    }
                }
            }
        }
        .padding(.horizontal, 20)
        .padding(.vertical, 8)
        .background(palette.sheet.color)
    }

    // MARK: - Actions

    #if canImport(PhotosUI)
    private func loadPickedPhotos(_ items: [PhotosPickerItem]) async {
        var loaded: [ThreadReviewCommentImageAttachment] = []
        var loadFailed = false
        for (index, item) in items.enumerated() {
            do {
                guard let data = try await item.loadTransferable(type: Data.self),
                      let normalized = ThreadReviewCommentViewModel.normalizeImageData(data)
                else {
                    loadFailed = true
                    continue
                }
                loaded.append(
                    ThreadReviewCommentImageAttachment(
                        filename: "photo-\(viewModel.attachments.count + index + 1).\(normalized.fileExtension)",
                        mimeType: normalized.mimeType,
                        data: normalized.data
                    )
                )
            } catch {
                loadFailed = true
            }
        }
        if !loaded.isEmpty {
            viewModel.addImages(loaded)
        }
        if loadFailed && viewModel.errorMessage == nil {
            viewModel.errorMessage = "Could not load selected image."
        }
    }
    #endif

    #if os(macOS)
    private func handleMacPaste(_ providers: [NSItemProvider]) {
        for provider in providers where provider.hasItemConformingToTypeIdentifier(UTType.image.identifier) {
            provider.loadDataRepresentation(forTypeIdentifier: UTType.image.identifier) { data, _ in
                guard let data, !data.isEmpty else { return }
                Task { @MainActor in
                    viewModel.pasteImages([data])
                }
            }
        }
    }
    #endif

    private func dismissSheet() {
        commentStore.clear()
        if let navigator, !navigator.presentations.isEmpty {
            navigator.goBack()
        } else {
            dismiss()
        }
    }

    private func changeBarColor(for change: ReviewChangeKind) -> Color {
        switch change {
        case .add: return palette.diffAddForeground.color
        case .delete: return palette.diffRemoveForeground.color
        case .context: return Color.clear
        }
    }

    private func rowSurfaceColor(for change: ReviewChangeKind) -> Color {
        switch change {
        case .add: return palette.diffAddSurface.color
        case .delete: return palette.diffRemoveSurface.color
        case .context: return palette.card.color
        }
    }
}

#if canImport(UIKit)
/// Native `UITextView` wrapper that intercepts image paste (Paste menu & ⌘V) without an extra button,
/// preserving JPEG/PNG/GIF/WebP bytes or JPEG-encoding UIImages (RN `TextInputWrapper` parity).
private struct ReviewCommentPasteTextView: UIViewRepresentable {
    @Binding var text: String
    let foregroundColor: UIColor
    let tintColor: UIColor
    let autoFocus: Bool
    let onPasteImages: ([Data]) -> Void

    func makeCoordinator() -> Coordinator {
        Coordinator(text: $text, onPasteImages: onPasteImages)
    }

    func makeUIView(context: Context) -> ImagePasteTextView {
        let view = ImagePasteTextView()
        view.backgroundColor = .clear
        view.font = UIFont.preferredFont(forTextStyle: .body)
        view.adjustsFontForContentSizeCategory = true
        view.textColor = foregroundColor
        view.tintColor = tintColor
        view.delegate = context.coordinator
        view.onPasteImages = context.coordinator.handlePasteImages
        view.shouldAutoFocus = autoFocus
        view.text = text
        return view
    }

    func updateUIView(_ uiView: ImagePasteTextView, context: Context) {
        if uiView.markedTextRange == nil && uiView.text != text {
            uiView.text = text
        }
        uiView.textColor = foregroundColor
        uiView.tintColor = tintColor
        uiView.onPasteImages = context.coordinator.handlePasteImages
    }

    final class Coordinator: NSObject, UITextViewDelegate {
        @Binding var text: String
        let onPasteImages: ([Data]) -> Void

        init(text: Binding<String>, onPasteImages: @escaping ([Data]) -> Void) {
            _text = text
            self.onPasteImages = onPasteImages
        }

        func textViewDidChange(_ textView: UITextView) {
            text = textView.text
        }

        func handlePasteImages(_ datas: [Data]) {
            onPasteImages(datas)
        }
    }
}

private final class ImagePasteTextView: UITextView {
    var onPasteImages: (([Data]) -> Void)?
    var shouldAutoFocus = false
    private var didAutoFocus = false

    override func didMoveToWindow() {
        super.didMoveToWindow()
        guard window != nil, shouldAutoFocus, !didAutoFocus else { return }
        didAutoFocus = true
        DispatchQueue.main.async { [weak self] in
            guard let self, self.window != nil, !self.isFirstResponder else { return }
            self.becomeFirstResponder()
        }
    }

    override func canPerformAction(_ action: Selector, withSender sender: Any?) -> Bool {
        if action == #selector(ImagePasteTextView.paste(_:)),
           UIPasteboard.general.hasImages {
            return true
        }
        return super.canPerformAction(action, withSender: sender)
    }

    override func paste(_ sender: Any?) {
        let board = UIPasteboard.general
        if board.hasImages {
            let preferredTypes: [UTType] = [.gif, .png, .webP, .jpeg]
            var datas: [Data] = []
            for item in board.items {
                var matched: Data?
                for utType in preferredTypes {
                    if let raw = item[utType.identifier] as? Data, !raw.isEmpty {
                        matched = raw
                        break
                    }
                }
                if let matched {
                    datas.append(matched)
                }
            }
            if datas.isEmpty {
                let imgs = board.images ?? (board.image.map { [$0] } ?? [])
                datas = imgs.compactMap { $0.jpegData(compressionQuality: 0.85) ?? $0.pngData() }
            }
            onPasteImages?(datas)
            return
        }
        super.paste(sender)
    }
}
#endif
