import Foundation
import SwiftUI
import UniformTypeIdentifiers
#if canImport(PhotosUI)
import PhotosUI
#endif
#if canImport(UIKit) && !os(macOS)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif

/// Horizontal bounded draft strip displaying photo thumbnails, tabular sizes, and unclipped `>= 44pt` remove buttons.
public struct PhotoAttachmentDraftStripView: View {
    @Environment(\.locale) private var locale
    @Environment(\.goatPalette) private var palette
    public let state: PhotoAttachmentStripState
    public let onRemove: (String) -> Void
    public let onPreview: ((PhotoAttachmentDraft) -> Void)?

    public init(
        state: PhotoAttachmentStripState,
        onRemove: @escaping (String) -> Void,
        onPreview: ((PhotoAttachmentDraft) -> Void)? = nil
    ) {
        self.state = state
        self.onRemove = onRemove
        self.onPreview = onPreview
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            if let errorMessage = state.lastError?.localizedDescription(locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)) {
                HStack(alignment: .top, spacing: 6) {
                    Image(systemName: "exclamationmark.circle")
                        .font(.system(size: 13, weight: .medium))
                        .foregroundStyle(palette.danger.color)
                    Text(errorMessage)
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.danger.color)
                }
                .accessibilityElement(children: .combine)
            }

            if !state.items.isEmpty {
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 8) {
                        ForEach(state.items) { draft in
                            draftTile(draft)
                        }
                    }
                    .padding(.vertical, 2)
                }
            }
        }
    }

    private func draftTile(_ draft: PhotoAttachmentDraft) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            // Keep the full 44x44pt remove hit target inside the tile bounds so ScrollView never clips it.
            ZStack(alignment: .topTrailing) {
                if let onPreview {
                    Button {
                        onPreview(draft)
                    } label: {
                        thumbnailFrame(draft)
                    }
                    .buttonStyle(.plain)
                    .padding(.top, 10)
                    .padding(.trailing, 10)
                    .accessibilityLabel(GoatL10n.sourceText("Preview \(draft.fileName)", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
                } else {
                    thumbnailFrame(draft)
                        .padding(.top, 10)
                        .padding(.trailing, 10)
                        .accessibilityElement(children: .ignore)
                        .accessibilityLabel(draft.fileName)
                }

                Button {
                    onRemove(draft.id)
                } label: {
                    Image(systemName: "xmark.circle.fill")
                        .font(.system(size: 18, weight: .semibold))
                        .foregroundStyle(palette.primary.color)
                        .background(Circle().fill(palette.card.color).padding(2))
                        .goatMinTouchTarget()
                }
                .buttonStyle(.plain)
                .accessibilityLabel(GoatL10n.sourceText("Remove \(draft.fileName)", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
            }

            Text(draft.sizeLabel)
                .font(GoatTokens.Typography.badge)
                .foregroundStyle(palette.foregroundMuted.color)
                .goatTabularDigits()
                .lineLimit(1)
        }
        .frame(width: 82, alignment: .leading)
    }

    private func thumbnailFrame(_ draft: PhotoAttachmentDraft) -> some View {
        thumbnailContent(draft)
            .frame(width: 72, height: 72)
            .background(palette.groupedCard.color)
            .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
            .overlay(
                RoundedRectangle(cornerRadius: 12, style: .continuous)
                    .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
            )
    }

    @ViewBuilder
    private func thumbnailContent(_ draft: PhotoAttachmentDraft) -> some View {
        let data = draft.thumbnailData ?? draft.compressedData
        PhotoDraftCachedThumbnailView(data: data, iconMutedColor: palette.iconMuted.color)
    }
}

private struct PhotoDraftCachedThumbnailView: View {
    let data: Data
    let iconMutedColor: Color

    @State private var decoded: GoatCachedImage?
    @State private var decodedKey: String?

    private static let maxPixelDimension = 240

    var body: some View {
        let key = GoatImageCache.dataCacheKey(for: data, maxPixelDimension: Self.maxPixelDimension)
        let resolved = (decodedKey == key ? decoded : nil)
            ?? GoatImageCache.shared.cachedImage(forKey: key)
        Group {
            if let resolved {
                resolved.swiftUIImage
                    .resizable()
                    .scaledToFill()
            } else {
                Image(systemName: "photo")
                    .font(.system(size: 20, weight: .regular))
                    .foregroundStyle(iconMutedColor)
            }
        }
        .task(id: key) {
            if let hit = GoatImageCache.shared.cachedImage(forKey: key) {
                decodedKey = key
                decoded = hit
                return
            }
            guard !data.isEmpty, GoatImageCache.hasValidImageHeader(in: data) else { return }
            if let result = await GoatImageCache.shared.decode(
                data: data,
                key: key,
                maxPixelDimension: Self.maxPixelDimension
            ), !Task.isCancelled {
                decodedKey = key
                decoded = result
            }
        }
    }
}

/// Native `PhotosUI` `PhotosPicker` + camera trigger sheet + bounded draft strip (`PHIL-01..07`).
public struct PhotoAttachmentPickerView: View {
    @Environment(\.locale) private var locale
    @Environment(\.goatPalette) private var palette
    @Environment(\.dismiss) private var dismiss

    public let limits: PhotoAttachmentLimits
    public let stagingDirectory: URL
    public let attachmentCapabilities: ComposerAttachmentCapabilities?
    public let onCommit: ([PhotoAttachmentDraft]) -> Void
    public let onCommitVideos: (([ComposerAttachmentItem]) -> Void)?
    public let onPreview: ((PhotoAttachmentDraft) -> Void)?

    @State private var stripState: PhotoAttachmentStripState
    @State private var stagedVideos: [ComposerAttachmentItem] = []
    @State private var isProcessing: Bool = false
    @State private var isCameraPresented: Bool = false
    @State private var ownedStagedURIs: Set<String> = []
    @State private var didCommit: Bool = false
    @State private var isViewDismissed: Bool = false
    #if canImport(PhotosUI)
    @State private var selectedPhotoItems: [PhotosPickerItem] = []
    #endif

    private let processor = PhotoAttachmentProcessor()

    public init(
        limits: PhotoAttachmentLimits = .default,
        initialDrafts: [PhotoAttachmentDraft] = [],
        stagingDirectory: URL? = nil,
        attachmentCapabilities: ComposerAttachmentCapabilities? = nil,
        onCommit: @escaping ([PhotoAttachmentDraft]) -> Void,
        onCommitVideos: (([ComposerAttachmentItem]) -> Void)? = nil,
        onPreview: ((PhotoAttachmentDraft) -> Void)? = nil
    ) {
        self.limits = limits
        self.stagingDirectory = stagingDirectory ?? PhotoAttachmentProcessor.defaultStagingDirectory()
        self.attachmentCapabilities = attachmentCapabilities
        self.onCommit = onCommit
        self.onCommitVideos = onCommitVideos
        self.onPreview = onPreview
        self._stripState = State(initialValue: PhotoAttachmentStripState(limits: limits, items: initialDrafts))
    }

    /// Returns true when the host/provider attachment capabilities permit selecting videos in the picker.
    public static func allowsVideoSelection(for capabilities: ComposerAttachmentCapabilities?) -> Bool {
        guard let capabilities else { return false }
        return ComposerAttachmentPickers.allowsVideoSelection(for: capabilities)
    }

    private var allowsVideos: Bool {
        onCommitVideos != nil && Self.allowsVideoSelection(for: attachmentCapabilities)
    }

    private var totalStagedCount: Int {
        stripState.items.count + stagedVideos.count
    }

    private var remainingTotalCapacity: Int {
        max(0, limits.maxAttachments - totalStagedCount)
    }

    /// Checks whether camera capture is safe to invoke (hardware present AND `NSCameraUsageDescription` configured).
    public static func isCameraCaptureSupported(
        infoDictionary: [String: Any]? = Bundle.main.infoDictionary
    ) -> Bool {
        #if canImport(UIKit) && !os(macOS)
        guard LiveQRScannerView.hasCameraUsageDescription(in: infoDictionary) else {
            return false
        }
        return UIImagePickerController.isSourceTypeAvailable(.camera)
        #else
        return false
        #endif
    }

    private var isCameraHardwareAvailable: Bool {
        Self.isCameraCaptureSupported()
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            headerBar

            if !stripState.isEmpty || stripState.lastError != nil {
                PhotoAttachmentDraftStripView(
                    state: stripState,
                    onRemove: { id in removeDraft(id: id) },
                    onPreview: onPreview
                )
            }

            if !stagedVideos.isEmpty {
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 8) {
                        ForEach(stagedVideos) { video in
                            ComposerVideoThumbnailTile(item: video) {
                                removeVideo(id: video.id)
                            }
                        }
                    }
                    .padding(.vertical, 2)
                }
            }

            if isProcessing {
                HStack(spacing: 8) {
                    ProgressView().tint(palette.primary.color)
                    Text(allowsVideos ? GoatL10n.sourceText("Preparing media...", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)) : GoatL10n.sourceText("Optimizing photo...", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                }
            }

            sourceActionsCard

            GoatPrimaryButton(
                commitButtonTitle,
                systemImage: "arrow.up.circle",
                isFullWidth: true,
                isDisabled: totalStagedCount == 0 || isProcessing
            ) {
                didCommit = true
                if !stripState.isEmpty {
                    onCommit(stripState.items)
                }
                if !stagedVideos.isEmpty {
                    onCommitVideos?(stagedVideos)
                }
                dismiss()
            }
        }
        .padding(GoatTokens.Layout.screenHorizontalPadding)
        .padding(.vertical, 12)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(palette.sheet.color.ignoresSafeArea())
        .onDisappear {
            isViewDismissed = true
            guard !didCommit, !ownedStagedURIs.isEmpty else { return }
            let toCleanup = ownedStagedURIs
            ownedStagedURIs.removeAll()
            let currentProcessor = processor
            Task {
                for uri in toCleanup {
                    await currentProcessor.removeStagedFile(atURI: uri)
                }
            }
        }
        #if canImport(UIKit) && !os(macOS)
        .sheet(isPresented: $isCameraPresented) {
            CameraImagePickerRepresentable { captured in
                isCameraPresented = false
                guard let captured else { return }
                Task {
                    await ingestCapturedCGImage(captured.cgImage, orientation: captured.orientation)
                }
            }
            .ignoresSafeArea()
        }
        #endif
    }

    private var headerBar: some View {
        HStack(spacing: 10) {
            Text(allowsVideos ? GoatL10n.sourceText("Attach media", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)) : GoatL10n.sourceText("Attach photos", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
                .font(GoatTokens.Typography.headerTitle)
                .foregroundStyle(palette.foreground.color)

            if totalStagedCount > 0 {
                Text("\(totalStagedCount) / \(limits.maxAttachments)")
                    .font(GoatTokens.Typography.badge)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .goatTabularDigits()
            }

            Spacer()

            Button {
                dismiss()
            } label: {
                Image(systemName: "xmark")
                    .font(.system(size: 15, weight: .semibold))
                    .foregroundStyle(palette.icon.color)
                    .goatMinTouchTarget()
            }
            .buttonStyle(.plain)
            .accessibilityLabel(GoatL10n.sourceText("Close photo picker", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
        }
    }

    private var sourceActionsCard: some View {
        let remaining = remainingTotalCapacity
        let isAtCap = remaining == 0
        let busy = isProcessing
        let librarySubtitle = isAtCap
            ? GoatL10n.sourceText("Maximum \(limits.maxAttachments) attachments reached", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))
            : GoatL10n.sourceText("Select up to \(remaining) more", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))
        let libraryEnabled = !isAtCap && !busy
        let cameraEnabled = isCameraHardwareAvailable && !isAtCap && !busy
        #if canImport(PhotosUI)
        let pickerFilter: PHPickerFilter = allowsVideos ? .any(of: [.images, .videos]) : .images
        #endif

        return VStack(spacing: 0) {
            #if canImport(PhotosUI)
            PhotosPicker(
                selection: $selectedPhotoItems,
                maxSelectionCount: max(1, remaining),
                matching: pickerFilter,
                photoLibrary: .shared()
            ) {
                PhotoAttachmentSourceRowView(
                    symbol: "photo.on.rectangle",
                    title: GoatL10n.sourceText("Photo Library", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)),
                    subtitle: librarySubtitle,
                    isEnabled: libraryEnabled
                )
            }
            .buttonStyle(.plain)
            .disabled(!libraryEnabled)
            .onChange(of: selectedPhotoItems) { _, pickedItems in
                guard !pickedItems.isEmpty else { return }
                let batch = pickedItems
                selectedPhotoItems = []
                Task {
                    await ingestPickedPhotoItems(batch)
                }
            }
            #else
            PhotoAttachmentSourceRowView(
                symbol: "photo.on.rectangle",
                title: GoatL10n.sourceText("Photo Library", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)),
                subtitle: GoatL10n.sourceText("Unavailable on this platform", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)),
                isEnabled: false
            )
            #endif

            Divider().overlay(palette.hairlineColor)

            Button {
                guard isCameraHardwareAvailable else { return }
                isCameraPresented = true
            } label: {
                PhotoAttachmentSourceRowView(
                    symbol: "camera",
                    title: GoatL10n.sourceText("Take Photo", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)),
                    subtitle: isCameraHardwareAvailable
                        ? GoatL10n.sourceText("Capture a new image with the camera", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))
                        : GoatL10n.sourceText("Camera unavailable on this device", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)),
                    isEnabled: cameraEnabled
                )
            }
            .buttonStyle(.plain)
            .disabled(!cameraEnabled)
        }
        .goatCardStyle(palette, radius: GoatTokens.Radius.card)
    }

    private var commitButtonTitle: String {
        let count = totalStagedCount
        if count == 0 {
            return allowsVideos ? GoatL10n.sourceText("Attach media", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)) : GoatL10n.sourceText("Attach photos", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))
        }
        if !stagedVideos.isEmpty {
            return count == 1 ? GoatL10n.sourceText("Attach 1 item", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)) : GoatL10n.sourceText("Attach \(count) items", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))
        }
        return count == 1 ? GoatL10n.sourceText("Attach 1 photo", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)) : GoatL10n.sourceText("Attach \(count) photos", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))
    }

    private func removeVideo(id: String) {
        guard let idx = stagedVideos.firstIndex(where: { $0.id == id }) else { return }
        let removed = stagedVideos.remove(at: idx)
        if ownedStagedURIs.remove(removed.localURI) != nil {
            let uri = removed.localURI
            let currentProcessor = processor
            Task {
                await currentProcessor.removeStagedFile(atURI: uri)
            }
        }
    }

    private func removeDraft(id: String) {
        guard let removed = stripState.remove(id: id) else { return }
        if ownedStagedURIs.remove(removed.localURI) != nil {
            let uri = removed.localURI
            let currentProcessor = processor
            Task {
                await currentProcessor.removeStagedFile(atURI: uri)
            }
        }
    }

    private func admitAndPersist(_ processedDraft: PhotoAttachmentDraft) async {
        // Validate admission BEFORE writing anything to disk so rejected/duplicate drafts leave zero orphan files.
        guard !isViewDismissed, case .success = stripState.append(processedDraft) else {
            return
        }
        do {
            let persisted = try await processor.persistToStaging(processedDraft, directory: stagingDirectory)
            // If the sheet was cancelled/dismissed or the draft was removed while writing, delete the late file.
            guard !isViewDismissed,
                  stripState.items.contains(where: { $0.id == processedDraft.id }) else {
                await processor.removeStagedFile(atURI: persisted.localURI)
                return
            }
            ownedStagedURIs.insert(persisted.localURI)
            stripState.replaceURI(id: persisted.id, localURI: persisted.localURI)
        } catch {
            _ = stripState.remove(id: processedDraft.id)
            stripState.recordExternalError(.unsupportedImageData(fileName: processedDraft.fileName))
        }
    }

    #if canImport(PhotosUI)
    private func ingestPickedPhotoItems(_ items: [PhotosPickerItem]) async {
        isProcessing = true
        defer { isProcessing = false }

        for (offset, item) in items.enumerated() {
            if remainingTotalCapacity == 0 {
                stripState.recordExternalError(.attachmentCapReached(maxCount: limits.maxAttachments))
                break
            }
            let isVideo = DraftAttachmentMediaMIME.isPickedVideoContentTypes(item.supportedContentTypes)
            if isVideo, allowsVideos {
                do {
                    guard let transferred = try await item.loadTransferable(type: PickedVideoFileTransferable.self) else {
                        continue
                    }
                    let sourceURL = transferred.url
                    let contentType = item.supportedContentTypes.first
                    let ext = DraftAttachmentMediaMIME.preferredFileExtension(
                        forMimeType: contentType?.preferredMIMEType,
                        isVideoHint: true,
                        existingExtension: sourceURL.pathExtension.isEmpty
                            ? (contentType?.preferredFilenameExtension ?? "")
                            : sourceURL.pathExtension
                    )
                    let fileName = item.itemIdentifier.map { "video-\($0.prefix(8)).\(ext)" } ?? "video-\(offset + 1).\(ext)"
                    let mimeType = DraftAttachmentMediaMIME.resolvedMimeType(
                        rawMimeType: contentType?.preferredMIMEType ?? "",
                        fileName: fileName,
                        localURI: sourceURL.absoluteString
                    )
                    let stagingDir = stagingDirectory
                    let fileID = "vid-\(UUID().uuidString.prefix(8))"
                    let staged = try await Task.detached(priority: .userInitiated) { () throws -> (url: URL, sizeBytes: Int64) in
                        defer { try? FileManager.default.removeItem(at: sourceURL) }
                        try FileManager.default.createDirectory(at: stagingDir, withIntermediateDirectories: true)
                        let dest = stagingDir.appendingPathComponent("\(fileID)-\(fileName)")
                        if FileManager.default.fileExists(atPath: dest.path) {
                            try FileManager.default.removeItem(at: dest)
                        }
                        try FileManager.default.copyItem(at: sourceURL, to: dest)
                        let attrs = try? FileManager.default.attributesOfItem(atPath: dest.path)
                        let sizeBytes = (attrs?[.size] as? NSNumber)?.int64Value ?? 0
                        return (dest, sizeBytes)
                    }.value
                    guard !isViewDismissed else {
                        await processor.removeStagedFile(atURI: staged.url.absoluteString)
                        return
                    }
                    ownedStagedURIs.insert(staged.url.absoluteString)
                    stagedVideos.append(
                        ComposerAttachmentItem(
                            id: fileID,
                            fileName: fileName,
                            mimeType: mimeType,
                            sizeLabel: StorageCacheBreakdown.formatBytes(staged.sizeBytes),
                            localURI: staged.url.absoluteString
                        )
                    )
                } catch {
                    stripState.recordExternalError(.unsupportedImageData(fileName: "video-\(offset + 1).mp4"))
                }
                continue
            }
            do {
                guard let rawData = try await item.loadTransferable(type: Data.self) else {
                    continue
                }
                let fileName = item.itemIdentifier.map { "photo-\($0.prefix(8)).jpg" } ?? "photo-\(offset + 1).jpg"
                let draft = try await processor.processImageData(
                    rawData,
                    fileName: fileName,
                    limits: limits,
                    stagingDirectory: nil
                )
                await admitAndPersist(draft)
            } catch let error as PhotoAttachmentValidationError {
                stripState.recordExternalError(error)
            } catch {
                stripState.recordExternalError(.unsupportedImageData(fileName: "photo-\(offset + 1).jpg"))
            }
        }
    }
    #endif

    private func ingestCapturedCGImage(_ cgImage: CGImage, orientation: CGImagePropertyOrientation) async {
        isProcessing = true
        defer { isProcessing = false }
        if stripState.isAtCapacity {
            stripState.recordExternalError(.attachmentCapReached(maxCount: limits.maxAttachments))
            return
        }
        do {
            let draft = try await processor.processCGImage(
                cgImage,
                orientation: orientation,
                fileName: "camera-capture.jpg",
                limits: limits,
                stagingDirectory: nil
            )
            await admitAndPersist(draft)
        } catch let error as PhotoAttachmentValidationError {
            stripState.recordExternalError(error)
        } catch {
            stripState.recordExternalError(.unsupportedImageData(fileName: "camera-capture.jpg"))
        }
    }
}

public typealias PhotoAttachmentPicker = PhotoAttachmentPickerView

/// Zero-copy disk `Transferable` for picked videos so large iPhone clips never buffer in RAM via `Data.self`.
private struct PickedVideoFileTransferable: Transferable, Sendable {
    let url: URL

    static var transferRepresentation: some TransferRepresentation {
        FileRepresentation(importedContentType: .movie) { received in
            try Self.copyReceivedFile(received.file, fallbackExtension: "mp4")
        }
        FileRepresentation(importedContentType: .video) { received in
            try Self.copyReceivedFile(received.file, fallbackExtension: "mp4")
        }
        FileRepresentation(importedContentType: .audiovisualContent) { received in
            try Self.copyReceivedFile(received.file, fallbackExtension: "mp4")
        }
    }

    private static func copyReceivedFile(_ file: URL, fallbackExtension: String) throws -> Self {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("goat-picked-videos", isDirectory: true)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        let ext = file.pathExtension.isEmpty ? fallbackExtension : file.pathExtension
        let dest = dir.appendingPathComponent("\(UUID().uuidString).\(ext)")
        try FileManager.default.copyItem(at: file, to: dest)
        return Self(url: dest)
    }
}

private struct PhotoAttachmentSourceRowView: View {
    @Environment(\.goatPalette) private var palette
    let symbol: String
    let title: String
    let subtitle: String
    let isEnabled: Bool

    nonisolated init(symbol: String, title: String, subtitle: String, isEnabled: Bool) {
        self.symbol = symbol
        self.title = title
        self.subtitle = subtitle
        self.isEnabled = isEnabled
    }

    var body: some View {
        HStack(spacing: 12) {
            Image(systemName: symbol)
                .font(.system(size: 17, weight: .medium))
                .foregroundStyle(palette.icon.color)
                .frame(width: 24)
            VStack(alignment: .leading, spacing: 2) {
                Text(title)
                    .font(GoatTokens.Typography.rowTitle)
                    .foregroundStyle(palette.foreground.color)
                Text(subtitle)
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .lineLimit(1)
            }
            Spacer(minLength: 8)
            Image(systemName: "chevron.right")
                .font(.system(size: 12, weight: .semibold))
                .foregroundStyle(palette.iconMuted.color)
        }
        .padding(.horizontal, GoatTokens.Layout.cardPadding)
        .padding(.vertical, 12)
        .frame(minHeight: GoatTokens.Layout.minTouchTarget)
        .contentShape(Rectangle())
        .opacity(isEnabled ? 1.0 : 0.45)
    }
}

private extension PhotoAttachmentStripState {
    mutating func recordExternalError(_ error: PhotoAttachmentValidationError) {
        self = PhotoAttachmentStripState(validatedLimits: limits, items: items, lastError: error)
    }

    mutating func replaceURI(id: String, localURI: String) {
        guard let index = items.firstIndex(where: { $0.id == id }) else { return }
        let existing = items[index]
        var updated = items
        updated[index] = PhotoAttachmentDraft(
            id: existing.id,
            fileName: existing.fileName,
            mimeType: existing.mimeType,
            byteCount: existing.byteCount,
            pixelWidth: existing.pixelWidth,
            pixelHeight: existing.pixelHeight,
            contentDigest: existing.contentDigest,
            thumbnailData: existing.thumbnailData,
            compressedData: existing.compressedData,
            localURI: localURI
        )
        self = PhotoAttachmentStripState(validatedLimits: limits, items: updated, lastError: lastError)
    }

    init(validatedLimits: PhotoAttachmentLimits, items: [PhotoAttachmentDraft], lastError: PhotoAttachmentValidationError?) {
        self.limits = validatedLimits
        self.items = items
        self.lastError = lastError
    }
}

#if canImport(UIKit) && !os(macOS)
private struct CapturedCameraImage: Sendable {
    let cgImage: CGImage
    let orientation: CGImagePropertyOrientation
}

private struct CameraImagePickerRepresentable: UIViewControllerRepresentable {
    let onFinish: @MainActor (CapturedCameraImage?) -> Void

    func makeCoordinator() -> Coordinator {
        Coordinator(onFinish: onFinish)
    }

    func makeUIViewController(context: Context) -> UIImagePickerController {
        let controller = UIImagePickerController()
        controller.sourceType = .camera
        controller.delegate = context.coordinator
        return controller
    }

    func updateUIViewController(_ uiViewController: UIImagePickerController, context: Context) {}

    final class Coordinator: NSObject, UINavigationControllerDelegate, UIImagePickerControllerDelegate {
        let onFinish: @MainActor (CapturedCameraImage?) -> Void

        init(onFinish: @escaping @MainActor (CapturedCameraImage?) -> Void) {
            self.onFinish = onFinish
        }

        func imagePickerControllerDidCancel(_ picker: UIImagePickerController) {
            let callback = onFinish
            Task { @MainActor in
                callback(nil)
            }
        }

        func imagePickerController(
            _ picker: UIImagePickerController,
            didFinishPickingMediaWithInfo info: [UIImagePickerController.InfoKey: Any]
        ) {
            let captured: CapturedCameraImage?
            if let image = info[.originalImage] as? UIImage, let cgImage = image.cgImage {
                captured = CapturedCameraImage(
                    cgImage: cgImage,
                    orientation: Self.cgOrientation(from: image.imageOrientation)
                )
            } else {
                captured = nil
            }
            let callback = onFinish
            Task { @MainActor in
                callback(captured)
            }
        }

        private static func cgOrientation(from uiOrientation: UIImage.Orientation) -> CGImagePropertyOrientation {
            switch uiOrientation {
            case .up: return .up
            case .down: return .down
            case .left: return .left
            case .right: return .right
            case .upMirrored: return .upMirrored
            case .downMirrored: return .downMirrored
            case .leftMirrored: return .leftMirrored
            case .rightMirrored: return .rightMirrored
            @unknown default: return .up
            }
        }
    }
}
#endif
