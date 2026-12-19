import SwiftUI
#if canImport(PhotosUI) && os(iOS)
import PhotosUI
import UIKit
#endif

/// Recessed Precision prompt capsule matching RN `MobileMediaPromptCapsule` (`MobileMediaPromptCapsule.tsx:89-292`).
public struct MediaStudioPromptCapsule: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Bindable public var viewModel: MediaStudioViewModel
    public let onConnectKey: (() -> Void)?
    public let onPickFromLibrary: () -> Void

    @FocusState private var isPromptFocused: Bool
    #if canImport(PhotosUI) && os(iOS)
    @State private var isPhotoPickerPresented: Bool = false
    @State private var selectedPhotoItem: PhotosPickerItem?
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

    public var body: some View {
        let capsuleContent = VStack(alignment: .leading, spacing: 6) {
            if !viewModel.draft.references.isEmpty {
                referencesRow
            }
            promptInputRow
            if let hint = viewModel.capsuleHint, !hint.isEmpty {
                Text(hint)
                    .font(.system(size: 12, weight: .regular))
                    .foregroundStyle(palette.foregroundMuted.color)
                    .padding(.horizontal, 8)
                    .padding(.vertical, 2)
                    .transition(reduceMotion ? .identity : .opacity)
            }
            bottomControlsRow
        }
        .padding(8)
        .background(palette.card.color)
        .overlay(alignment: .top) {
            Rectangle()
                .fill(palette.groupedCard.color)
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
                selection: $selectedPhotoItem,
                matching: .images
            )
            .onChange(of: selectedPhotoItem) { _, newItem in
                guard let item = newItem else { return }
                selectedPhotoItem = nil
                Task {
                    await handlePickedPhoto(item)
                }
            }
        #else
        capsuleContent
        #endif
    }

    private var referencesRow: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 6) {
                ForEach(Array(viewModel.draft.references.enumerated()), id: \.offset) { index, reference in
                    referenceChip(reference: reference, index: index)
                }
            }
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
                    resolveURL: { path in await viewModel.resolveFileURL(path: path) }
                )
                .frame(width: 32, height: 32)
                .clipShape(RoundedRectangle(cornerRadius: 6, style: .continuous))
            } else {
                Image(systemName: "photo")
                    .font(.system(size: 16, weight: .regular))
                    .foregroundStyle(palette.icon.color)
                    .frame(width: 32, height: 32)
                    .background(palette.recessedTray.color, in: RoundedRectangle(cornerRadius: 6, style: .continuous))
            }

            Button {
                viewModel.removeReference(at: index)
            } label: {
                Image(systemName: "xmark")
                    .font(.system(size: 12, weight: .semibold))
                    .foregroundStyle(palette.icon.color)
                    .padding(4)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Remove image")
        }
        .padding(4)
        .background(palette.groupedCard.color, in: RoundedRectangle(cornerRadius: 8, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 8, style: .continuous)
                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
        )
    }

    private var promptInputRow: some View {
        HStack(alignment: .center, spacing: 6) {
            addImageMenu

            TextField("Describe…", text: promptBinding, axis: .vertical)
                .textFieldStyle(.plain)
                .font(.system(size: 16, weight: .regular))
                .foregroundStyle(palette.foreground.color)
                .tint(palette.focus.color)
                .lineLimit(1...5)
                .focused($isPromptFocused)
                .frame(minWidth: 120, maxWidth: .infinity, alignment: .leading)
                .accessibilityLabel("Prompt")
        }
    }

    private var addImageMenu: some View {
        Menu {
            Button {
                onPickFromLibrary()
            } label: {
                Label("Library", systemImage: "photo.on.rectangle")
            }

            Button {
                handlePhotosMenuSelection()
            } label: {
                Label("Photos", systemImage: "photo")
            }
        } label: {
            Image(systemName: "plus")
                .font(.system(size: 20, weight: .regular))
                .foregroundStyle(palette.icon.color)
                .frame(width: 40, height: 40)
                .contentShape(Circle())
        }
        #if os(macOS)
        .menuStyle(.borderlessButton)
        .menuIndicator(.hidden)
        #endif
        .buttonStyle(.plain)
        .accessibilityLabel("Add image")
    }

    private var bottomControlsRow: some View {
        HStack(spacing: 8) {
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 6) {
                    optionPill(label: viewModel.draft.mode.label, target: .mode)

                    if viewModel.configuredModels.isEmpty {
                        if let onConnectKey {
                            pillButton(label: "Connect key", ratioGlyph: nil, action: onConnectKey)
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
                                optionPill(label: "\(duration)s", target: .duration)
                            }
                        } else {
                            optionPill(label: "×\(viewModel.draft.count)", target: .count)
                        }
                    } else {
                        optionPill(label: "Choose model", target: .model)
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
                .font(.system(size: 20, weight: .medium))
                .foregroundStyle(palette.primaryForeground.color)
                .frame(width: 40, height: 40)
                .background(palette.primary.color, in: Circle())
                .contentShape(Circle())
        }
        .buttonStyle(MediaStudioPressScaleButtonStyle(pressedScale: 0.94))
        .opacity(viewModel.canGenerate ? 1 : 0.5)
        .disabled(!viewModel.canGenerate)
        .accessibilityLabel("Generate")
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
                    .font(.system(size: 12, weight: .medium))
                    .foregroundStyle(palette.foreground.color)
                    .lineLimit(1)
            }
            .padding(.horizontal, 10)
            .padding(.vertical, 8)
            .background(palette.groupedCard.color, in: Capsule())
            .overlay(
                Capsule()
                    .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
            )
            .contentShape(Capsule())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(label)
    }

    private func handlePhotosMenuSelection() {
        #if canImport(PhotosUI) && os(iOS)
        isPhotoPickerPresented = true
        #else
        viewModel.capsuleHint = "Could not add image"
        #endif
    }

    #if canImport(PhotosUI) && os(iOS)
    private func handlePickedPhoto(_ item: PhotosPickerItem) async {
        do {
            guard let rawData = try await item.loadTransferable(type: Data.self),
                  let normalized = Self.normalizeImageData(rawData)
            else {
                viewModel.capsuleHint = "Could not add image"
                return
            }
            _ = await viewModel.uploadReference(data: normalized.data, mimeType: normalized.mimeType)
        } catch {
            viewModel.capsuleHint = "Could not add image"
        }
    }

    private static func normalizeImageData(_ data: Data) -> (data: Data, mimeType: String)? {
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
        if let uiImage = UIImage(data: data), let jpeg = uiImage.jpegData(compressionQuality: 0.9) {
            return (jpeg, "image/jpeg")
        }
        return nil
    }
    #endif
}
