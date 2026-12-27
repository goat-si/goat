import ImageIO
import SwiftUI
import UniformTypeIdentifiers
#if canImport(PhotosUI) && os(iOS)
import PhotosUI
#endif

/// Recessed Precision prompt capsule matching RN `MobileMediaPromptCapsule` (`MobileMediaPromptCapsule.tsx:89-292`).
public struct MediaStudioPromptCapsule: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.locale) private var locale
    @Bindable public var viewModel: MediaStudioViewModel

    private var effectiveLocale: Locale {
        GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
    }
    public let onConnectKey: (() -> Void)?
    public let onPickFromLibrary: () -> Void

    @FocusState private var isPromptFocused: Bool
    #if canImport(PhotosUI) && os(iOS)
    @State private var isPhotoPickerPresented: Bool = false
    @State private var selectedPhotoItems: [PhotosPickerItem] = []
    #endif

    public init(
        viewModel: MediaStudioViewModel,
        onConnectKey: (() -> Void)? = nil,
        onPickFromLibrary: @escaping () -> Void
    ) {
        self.viewModel = viewModel
        self.onConnectKey = onConnectKey
        self.onPickFromLibrary = onPickFromLibrary
    }

    /// RN `bg-card` (`#EFF1F5` Light recessed composer well / `#24262C` Dark).
    private var capsuleWellColor: Color {
        RNWorkspaceSurfaces.isDark(palette) ? palette.card.color : palette.groupedCard.color
    }

    /// RN `bg-card-alt` (`#FDFDFE` crisp white inner pills in Light / `#2B2E35` Dark).
    private var innerPillColor: Color {
        RNWorkspaceSurfaces.cardAlt(for: palette)
    }

    public var body: some View {
        let capsuleContent = VStack(alignment: .leading, spacing: 6) {
            promptWrapRow
            if let hint = viewModel.capsuleHint, !hint.isEmpty {
                Text(hint)
                    .font(.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .padding(.horizontal, 8)
                    .padding(.vertical, 2)
                    .transition(reduceMotion ? .identity : .opacity)
            }
            bottomControlsRow
        }
        .padding(8)
        .background(capsuleWellColor)
        .overlay(alignment: .top) {
            Rectangle()
                .fill(innerPillColor)
                .frame(height: 1)
                .padding(.horizontal, 8)
                .allowsHitTesting(false)
        }
        .clipShape(RoundedRectangle(cornerRadius: 14, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 14, style: .continuous)
                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
        )
        .padding(.horizontal, 12)
        .padding(.top, 8)
        .padding(.bottom, 8)

        #if canImport(PhotosUI) && os(iOS)
        capsuleContent
            .photosPicker(
                isPresented: $isPhotoPickerPresented,
                selection: $selectedPhotoItems,
                maxSelectionCount: max(1, viewModel.remainingPhotoPickerSlots),
                matching: .images
            )
            .onChange(of: selectedPhotoItems) { _, newItems in
                guard !newItems.isEmpty else { return }
                let picked = newItems
                selectedPhotoItems = []
                handlePickedPhotos(picked)
            }
        #else
        capsuleContent
        #endif
    }

    private var promptWrapRow: some View {
        MediaStudioPromptInlineWrapLayout(spacing: 4, trailingMinWidth: 120) {
            ForEach(Array(viewModel.draft.references.enumerated()), id: \.offset) { index, reference in
                referenceChip(reference: reference, index: index)
            }
            addImageMenu
            TextField(MediaL10n.describePlaceholder(locale: effectiveLocale), text: promptBinding, axis: .vertical)
                .textFieldStyle(.plain)
                .font(.body)
                .foregroundStyle(palette.foreground.color)
                .tint(palette.focus.color)
                .lineLimit(1...5)
                .focused($isPromptFocused)
                .accessibilityLabel(MediaL10n.promptLabel(locale: effectiveLocale))
        }
    }

    private func referenceChip(reference: MediaStudioReference, index: Int) -> some View {
        HStack(spacing: 4) {
            if MediaStudioPlatformImage.hasRenderableSource(
                imageData: reference.previewImageData,
                urlString: reference.previewUrl
            ) {
                MediaStudioPlatformImage(
                    imageData: reference.previewImageData,
                    urlString: reference.previewUrl,
                    contentMode: .fill,
                    urlGeneration: viewModel.mediaURLGeneration,
                    maxPixelDimension: 128,
                    resolveURL: { path in await viewModel.resolveFileURL(path: path) }
                )
                .frame(width: 32, height: 32)
                .clipShape(RoundedRectangle(cornerRadius: 6, style: .continuous))
            } else {
                Image(systemName: "photo")
                    .font(.body)
                    .foregroundStyle(palette.icon.color)
                    .frame(width: 32, height: 32)
                    .background(palette.recessedTray.color, in: RoundedRectangle(cornerRadius: 6, style: .continuous))
            }

            Button {
                viewModel.removeReference(at: index)
            } label: {
                Image(systemName: "xmark")
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(palette.icon.color)
                    .padding(4)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel(MediaL10n.removeImage(locale: effectiveLocale))
        }
        .padding(4)
        .background(innerPillColor, in: RoundedRectangle(cornerRadius: 8, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 8, style: .continuous)
                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
        )
    }

    private var addImageMenu: some View {
        Menu {
            Button {
                onPickFromLibrary()
            } label: {
                Label(MediaL10n.library(locale: effectiveLocale), systemImage: "photo.on.rectangle")
            }

            Button {
                handlePhotosMenuSelection()
            } label: {
                Label(MediaL10n.photos(locale: effectiveLocale), systemImage: "photo")
            }
        } label: {
            Image(systemName: "plus")
                .font(.title3)
                .foregroundStyle(palette.icon.color)
                .frame(width: 40, height: 40)
                .contentShape(Circle())
        }
        #if os(macOS)
        .menuStyle(.borderlessButton)
        .menuIndicator(.hidden)
        #endif
        .buttonStyle(.plain)
        .accessibilityLabel(MediaL10n.addImage(locale: effectiveLocale))
    }

    private var bottomControlsRow: some View {
        HStack(spacing: 8) {
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 6) {
                    optionPill(label: MediaL10n.modeLabel(viewModel.draft.mode, locale: effectiveLocale), target: .mode)

                    if viewModel.configuredModels.isEmpty {
                        if let onConnectKey {
                            pillButton(label: MediaL10n.connectKey(locale: effectiveLocale), ratioGlyph: nil, action: onConnectKey)
                        }
                    } else if let model = viewModel.resolvedModel, model.configured {
                        optionPill(label: model.displayName, target: .model)

                        if let ratio = viewModel.activeRatio {
                            optionPill(label: ratio, target: .ratio, ratioGlyph: ratio)
                        }

                        if let resolution = viewModel.activeResolution {
                            optionPill(label: resolution, target: .resolution)
                        }

                        if viewModel.draft.mode == .video {
                            if let duration = viewModel.activeDurationSeconds {
                                optionPill(label: MediaL10n.seconds(duration, locale: effectiveLocale), target: .duration)
                            }
                        } else {
                            optionPill(label: "×\(viewModel.draft.count)", target: .count)
                        }

                        if viewModel.canEditMask {
                            maskPillButton
                        }
                    } else {
                        optionPill(label: MediaL10n.chooseModel(locale: effectiveLocale), target: .model)
                    }
                }
            }

            generateButton
        }
    }

    private var generateButton: some View {
        Button {
            let result = viewModel.submitGeneration()
            if case .failure(.emptyPrompt) = result {
                isPromptFocused = true
            }
        } label: {
            Image(systemName: "arrow.up")
                .font(.title3.weight(.medium))
                .foregroundStyle(palette.primaryForeground.color)
                .frame(width: 40, height: 40)
                .background(palette.primary.color, in: Circle())
                .contentShape(Circle())
        }
        .buttonStyle(MediaStudioPressScaleButtonStyle(pressedScale: 0.94))
        .opacity(viewModel.canGenerate ? 1 : 0.5)
        .disabled(!viewModel.canGenerate)
        .accessibilityLabel(MediaL10n.generate(locale: effectiveLocale))
    }

    private var promptBinding: Binding<String> {
        Binding(
            get: { viewModel.draft.prompt },
            set: { next in
                if viewModel.capsuleHint != nil {
                    viewModel.capsuleHint = nil
                }
                viewModel.draft.prompt = next
            }
        )
    }

    private func optionPill(
        label: String,
        target: MediaStudioOptionKind,
        ratioGlyph: String? = nil
    ) -> some View {
        pillButton(label: label, ratioGlyph: ratioGlyph) {
            viewModel.activeOptionSheet = target
        }
    }

    private func pillButton(
        label: String,
        ratioGlyph: String?,
        action: @escaping () -> Void
    ) -> some View {
        Button(action: action) {
            HStack(spacing: 4) {
                if let ratioGlyph {
                    MediaRatioGlyphView(ratio: ratioGlyph, size: 16)
                }
                Text(label)
                    .font(.caption.weight(GoatL10n.fontWeight(for: .medium, locale: effectiveLocale)))
                    .foregroundStyle(palette.foreground.color)
                    .lineLimit(1)
            }
            .padding(.horizontal, 10)
            .padding(.vertical, 8)
            .background(innerPillColor, in: Capsule())
            .overlay(
                Capsule()
                    .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
            )
            .contentShape(Capsule())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(label)
    }

    private var maskPillButton: some View {
        let hasMask = viewModel.draft.maskPath != nil
        let title = hasMask
            ? GoatL10n.sourceText("Mask active", locale: effectiveLocale)
            : GoatL10n.sourceText("Mask", locale: effectiveLocale)
        return HStack(spacing: 4) {
            Button {
                viewModel.openMaskCanvas()
            } label: {
                HStack(spacing: 4) {
                    Image(systemName: "paintbrush.pointed")
                        .font(.caption)
                        .foregroundStyle(hasMask ? palette.primaryForeground.color : palette.icon.color)
                    Text(title)
                        .font(.caption.weight(GoatL10n.fontWeight(for: .medium, locale: effectiveLocale)))
                        .foregroundStyle(hasMask ? palette.primaryForeground.color : palette.foreground.color)
                        .lineLimit(1)
                }
                .padding(.horizontal, 10)
                .padding(.vertical, 8)
                .background(hasMask ? palette.primary.color : innerPillColor, in: Capsule())
                .overlay(
                    Capsule()
                        .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                )
            }
            .buttonStyle(.plain)
            .accessibilityLabel(GoatL10n.sourceText("Edit inpaint mask", locale: effectiveLocale))

            if hasMask {
                Button {
                    viewModel.clearMask()
                } label: {
                    Image(systemName: "xmark")
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(palette.icon.color)
                        .padding(6)
                        .background(innerPillColor, in: Circle())
                        .overlay(Circle().strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth))
                }
                .buttonStyle(.plain)
                .accessibilityLabel(GoatL10n.sourceText("Clear mask", locale: effectiveLocale))
            }
        }
    }

    private func handlePhotosMenuSelection() {
        #if canImport(PhotosUI) && os(iOS)
        guard viewModel.remainingPhotoPickerSlots > 0 else {
            viewModel.capsuleHint = MediaL10n.couldNotAddImage(locale: effectiveLocale)
            return
        }
        isPhotoPickerPresented = true
        #else
        viewModel.capsuleHint = MediaL10n.couldNotAddImage(locale: effectiveLocale)
        #endif
    }

    #if canImport(PhotosUI) && os(iOS)
    private func handlePickedPhotos(_ items: [PhotosPickerItem]) {
        _ = viewModel.enqueueReferenceUploads(items) { item in
            guard let rawData = try await item.loadTransferable(type: Data.self) else {
                return nil
            }
            let normalized = await Task.detached(priority: .userInitiated) {
                Self.normalizeImageData(rawData)
            }.value
            guard let normalized else { return nil }
            return MediaStudioPickedImage(data: normalized.data, mimeType: normalized.mimeType)
        }
    }
    #endif

    /// Cross-platform off-main ImageIO normalization (replaces full-res synchronous UIKit transcoding).
    nonisolated static func normalizeImageData(
        _ data: Data,
        maxPixelDimension: Int = 2048
    ) -> (data: Data, mimeType: String)? {
        let bytes = [UInt8](data.prefix(12))
        if bytes.count >= 4, bytes[0] == 0x89, bytes[1] == 0x50, bytes[2] == 0x4E, bytes[3] == 0x47 {
            return (data, "image/png")
        }
        if bytes.count >= 3, bytes[0] == 0xFF, bytes[1] == 0xD8, bytes[2] == 0xFF {
            return (data, "image/jpeg")
        }
        if bytes.count >= 4, bytes[0] == 0x47, bytes[1] == 0x49, bytes[2] == 0x46, bytes[3] == 0x38 {
            return (data, "image/gif")
        }
        if bytes.count >= 12,
           bytes[0] == 0x52, bytes[1] == 0x49, bytes[2] == 0x46, bytes[3] == 0x46,
           bytes[8] == 0x57, bytes[9] == 0x45, bytes[10] == 0x42, bytes[11] == 0x50
        {
            return (data, "image/webp")
        }
        guard let source = CGImageSourceCreateWithData(
            data as CFData,
            [kCGImageSourceShouldCache: false] as CFDictionary
        ) else {
            return nil
        }
        let thumbOptions: [CFString: Any] = [
            kCGImageSourceCreateThumbnailFromImageAlways: true,
            kCGImageSourceCreateThumbnailWithTransform: true,
            kCGImageSourceShouldCacheImmediately: true,
            kCGImageSourceThumbnailMaxPixelSize: max(1, maxPixelDimension),
        ]
        guard let cgImage = CGImageSourceCreateThumbnailAtIndex(source, 0, thumbOptions as CFDictionary)
            ?? CGImageSourceCreateImageAtIndex(source, 0, [kCGImageSourceShouldCacheImmediately: true] as CFDictionary)
        else {
            return nil
        }
        let out = NSMutableData()
        guard let dest = CGImageDestinationCreateWithData(out, UTType.jpeg.identifier as CFString, 1, nil) else {
            return nil
        }
        CGImageDestinationAddImage(dest, cgImage, [kCGImageDestinationLossyCompressionQuality: 0.9] as CFDictionary)
        guard CGImageDestinationFinalize(dest), out.length > 0 else { return nil }
        return (out as Data, "image/jpeg")
    }
}

/// Pure inline-wrap geometry matching RN `flex-row flex-wrap items-center gap-1` with a trailing `min-w-[120px] flex-1`
/// prompt input (`MobileMediaPromptCapsule.tsx:160-200`).
public enum MediaStudioPromptInlineWrap {
    public struct Result: Sendable, Equatable {
        public let frames: [CGRect]
        public let totalSize: CGSize
    }

    public static func layout(
        fixedItemSizes: [CGSize],
        trailingSizeForWidth: (CGFloat?) -> CGSize,
        containerWidth: CGFloat,
        spacing: CGFloat = 4,
        trailingMinWidth: CGFloat = 120
    ) -> Result {
        let isBounded = containerWidth.isFinite
        let maxWidth: CGFloat = isBounded ? max(0, containerWidth) : .infinity
        struct RowItem {
            let index: Int
            let x: CGFloat
            let size: CGSize
        }
        struct Row {
            var items: [RowItem] = []
            var width: CGFloat = 0
            var height: CGFloat = 0
        }

        var rows: [Row] = []
        var current = Row()

        for (index, size) in fixedItemSizes.enumerated() {
            let clampedWidth = isBounded ? min(max(0, size.width), maxWidth) : max(0, size.width)
            let itemSize = CGSize(width: clampedWidth, height: max(0, size.height))
            let nextX = current.items.isEmpty ? 0 : current.width + spacing
            if isBounded && !current.items.isEmpty && nextX + itemSize.width > maxWidth {
                rows.append(current)
                current = Row()
            }
            let x = current.items.isEmpty ? 0 : current.width + spacing
            current.items.append(RowItem(index: index, x: x, size: itemSize))
            current.width = x + itemSize.width
            current.height = max(current.height, itemSize.height)
        }

        let trailingIndex = fixedItemSizes.count
        let effectiveMin = isBounded ? min(trailingMinWidth, maxWidth) : trailingMinWidth
        if isBounded && !current.items.isEmpty {
            let remaining = maxWidth - current.width - spacing
            if remaining < effectiveMin {
                rows.append(current)
                current = Row()
            }
        }

        let trailingX = current.items.isEmpty ? 0 : current.width + spacing
        let proposedTrailingWidth: CGFloat? = isBounded ? max(effectiveMin, maxWidth - trailingX) : nil
        let measuredTrailing = trailingSizeForWidth(proposedTrailingWidth)
        let trailingWidth = proposedTrailingWidth ?? max(trailingMinWidth, max(0, measuredTrailing.width))
        let trailingSize = CGSize(width: trailingWidth, height: max(0, measuredTrailing.height))
        current.items.append(RowItem(index: trailingIndex, x: trailingX, size: trailingSize))
        current.width = trailingX + trailingSize.width
        current.height = max(current.height, trailingSize.height)
        rows.append(current)

        var frames = Array(repeating: CGRect.zero, count: fixedItemSizes.count + 1)
        var y: CGFloat = 0
        var widestRow: CGFloat = 0
        for row in rows {
            for item in row.items {
                let itemY = y + (row.height - item.size.height) / 2
                frames[item.index] = CGRect(origin: CGPoint(x: item.x, y: itemY), size: item.size)
            }
            widestRow = max(widestRow, row.width)
            y += row.height + spacing
        }
        let totalHeight = rows.isEmpty ? 0 : y - spacing
        let totalWidth = isBounded ? maxWidth : widestRow
        return Result(frames: frames, totalSize: CGSize(width: totalWidth, height: totalHeight))
    }
}

/// SwiftUI `Layout` wrapping reference chips, `+` button, and trailing `min-w-[120px] flex-1` prompt field inline.
struct MediaStudioPromptInlineWrapLayout: Layout {
    var spacing: CGFloat = 4
    var trailingMinWidth: CGFloat = 120

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        guard !subviews.isEmpty else { return .zero }
        let width = proposal.width ?? .infinity
        let computed = compute(width: width, subviews: subviews)
        let resolvedWidth: CGFloat
        if let proposed = proposal.width, proposed.isFinite {
            resolvedWidth = max(0, proposed)
        } else {
            resolvedWidth = computed.totalSize.width
        }
        return CGSize(width: resolvedWidth, height: computed.totalSize.height)
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        guard !subviews.isEmpty else { return }
        let computed = compute(width: max(0, bounds.width), subviews: subviews)
        for (index, subview) in subviews.enumerated() where computed.frames.indices.contains(index) {
            let frame = computed.frames[index]
            subview.place(
                at: CGPoint(x: bounds.minX + frame.minX, y: bounds.minY + frame.minY),
                proposal: ProposedViewSize(frame.size)
            )
        }
    }

    private func compute(width: CGFloat, subviews: Subviews) -> MediaStudioPromptInlineWrap.Result {
        let fixedCount = max(0, subviews.count - 1)
        let fixedSizes = (0..<fixedCount).map { subviews[$0].sizeThatFits(.unspecified) }
        let trailing = subviews[subviews.count - 1]
        return MediaStudioPromptInlineWrap.layout(
            fixedItemSizes: fixedSizes,
            trailingSizeForWidth: { proposedWidth in
                trailing.sizeThatFits(ProposedViewSize(width: proposedWidth, height: nil))
            },
            containerWidth: width,
            spacing: spacing,
            trailingMinWidth: trailingMinWidth
        )
    }
}
