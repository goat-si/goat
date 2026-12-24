import PhotosUI
import SwiftUI
import UniformTypeIdentifiers
#if canImport(UIKit)
import AVFoundation
import UIKit
#endif

/// The composer `+`: a native menu with the RN actions (`ComposerAttachmentButton.tsx:34-77`).
struct ComposerAttachmentMenu: View {
    @Environment(\.goatPalette) private var palette
    let items: [ComposerAttachmentMenuModel.Item]
    let isLocked: Bool
    let onSelect: (ComposerAttachmentAction) -> Void

    var body: some View {
        Menu {
            ForEach(items) { item in
                if item.action == .persistence {
                    Toggle(isOn: Binding(get: { item.isChecked }, set: { _ in onSelect(.persistence) })) {
                        Label(item.title, systemImage: item.symbol)
                        if let subtitle = item.subtitle {
                            Text(subtitle)
                        }
                    }
                } else {
                    Button {
                        onSelect(item.action)
                    } label: {
                        Label(item.title, systemImage: item.symbol)
                    }
                }
            }
        } label: {
            Image(systemName: "plus")
                .font(.system(size: 20, weight: .regular))
                .foregroundStyle(palette.icon.color)
                .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
                .contentShape(Rectangle())
        }
        .menuOrder(.fixed)
        .buttonStyle(.plain)
        .disabled(isLocked)
        .accessibilityLabel(GoatL10n.sourceText("Add attachment"))
    }
}

/// Presents the photo library, camera and file importer for the `+` menu and stages what comes back.
struct ComposerAttachmentPickers: ViewModifier {
    @Bindable var viewModel: ThreadDetailViewModel
    @Binding var isPhotoPickerPresented: Bool
    @Binding var isCameraPresented: Bool
    @Binding var isFileImporterPresented: Bool
    @Binding var cameraRefusal: ComposerCameraRefusal?
    @Binding var attachmentLimitAlert: ComposerAlert?
    @State private var photoSelection: [PhotosPickerItem] = []

    static func photosPickerSelectionLimit(staged: Int) -> Int {
        switch ComposerAttachmentMenuModel.photoLibraryPresentation(staged: staged) {
        case .present(let count):
            return max(1, count)
        case .atLimit:
            return 1
        }
    }

    /// Resolves whether the photo library picker should include videos alongside photos.
    /// Matches RN `use-composer-attachment-actions.ts:72-75` while also allowing videos on live
    /// threads whose default `ComposerAttachmentCapabilities` advertises `attachmentUploads && fileAttachments`.
    public static func allowsVideoSelection(for capabilities: ComposerAttachmentCapabilities) -> Bool {
        guard capabilities.attachmentUploads else { return false }
        if let maxBytes = capabilities.maxUploadBytes {
            return maxBytes > 0
        }
        return capabilities.fileAttachments
    }

    func body(content: Content) -> some View {
        let base = content
            .fileImporter(
                isPresented: $isFileImporterPresented,
                allowedContentTypes: [.item],
                allowsMultipleSelection: true
            ) { result in
                switch result {
                case .success(let urls):
                    viewModel.stageImportedFileURLs(urls)
                case .failure(let error):
                    viewModel.sendErrorMessage = error.localizedDescription
                }
            }
            .alert(
                cameraRefusal?.title ?? "",
                isPresented: Binding(get: { cameraRefusal != nil }, set: { if !$0 { cameraRefusal = nil } }),
                presenting: cameraRefusal
            ) { refusal in
                if refusal.offersSettings {
                    Button(GoatL10n.sourceText("Cancel"), role: .cancel) {}
                    Button(GoatL10n.sourceText("Open Settings")) { Self.openSettings() }
                } else {
                    Button(GoatL10n.sourceText("OK"), role: .cancel) {}
                }
            } message: { refusal in
                Text(refusal.message)
            }
            .alert(
                attachmentLimitAlert?.title ?? "",
                isPresented: Binding(get: { attachmentLimitAlert != nil }, set: { if !$0 { attachmentLimitAlert = nil } }),
                presenting: attachmentLimitAlert
            ) { _ in
                Button(GoatL10n.sourceText("OK"), role: .cancel) {}
            } message: { alert in
                Text(alert.message)
            }

        #if os(iOS)
        // Present a fresh PHPickerViewController on every open so changing remaining selectionLimit
        // (100 -> 99 -> ...) after attaching 1+ photos never stalls SwiftUI's .photosPicker modifier.
        base
            .sheet(isPresented: $isPhotoPickerPresented) {
                ComposerPhotoLibraryPicker(
                    selectionLimit: Self.photosPickerSelectionLimit(staged: viewModel.stagedAttachments.count),
                    includesVideos: Self.allowsVideoSelection(for: viewModel.attachmentCapabilities)
                ) { results in
                    isPhotoPickerPresented = false
                    guard !results.isEmpty else { return }
                    Task { await stagePickerResults(results) }
                }
                .ignoresSafeArea()
            }
            .fullScreenCover(isPresented: $isCameraPresented) {
                ComposerCameraPicker { data in
                    isCameraPresented = false
                    guard let data else { return }
                    stage(data: data, fileExtension: "jpg")
                }
                .ignoresSafeArea()
            }
        #else
        base
            .photosPicker(
                isPresented: $isPhotoPickerPresented,
                selection: $photoSelection,
                maxSelectionCount: Self.photosPickerSelectionLimit(staged: viewModel.stagedAttachments.count),
                matching: Self.allowsVideoSelection(for: viewModel.attachmentCapabilities)
                    ? .any(of: [.images, .videos])
                    : .images
            )
            .onChange(of: photoSelection) { _, picked in
                guard !picked.isEmpty else { return }
                photoSelection = []
                Task { await stagePhotos(picked) }
            }
        #endif
    }

    #if os(iOS)
    private func stagePickerResults(_ results: [PHPickerResult]) async {
        let allowed = ComposerAttachmentMenuModel.remainingSlots(staged: viewModel.stagedAttachments.count)
        guard allowed > 0 else {
            attachmentLimitAlert = ComposerAlert(
                title: ComposerAttachmentMenuModel.photoLibraryLimitAlertTitle,
                message: ComposerAttachmentMenuModel.attachmentLimitMessage()
            )
            return
        }
        let capped = Array(results.prefix(allowed))
        if results.count > allowed {
            attachmentLimitAlert = ComposerAlert(
                title: ComposerAttachmentMenuModel.photoLibraryLimitAlertTitle,
                message: ComposerAttachmentMenuModel.attachmentLimitMessage()
            )
        }
        var pickedURLs: [URL] = []
        for result in capped {
            do {
                if let url = try await Self.copyPickerItemToTemp(result.itemProvider) {
                    pickedURLs.append(url)
                }
            } catch {
                viewModel.sendErrorMessage = error.localizedDescription
            }
        }
        if !pickedURLs.isEmpty {
            viewModel.stageImportedFileURLs(pickedURLs)
            await viewModel.waitForPendingAttachmentStaging()
            let toRemove = pickedURLs
            Task.detached(priority: .utility) {
                let fm = FileManager.default
                for url in toRemove {
                    try? fm.removeItem(at: url)
                }
            }
        }
    }

    static func copyPickerItemToTemp(_ provider: NSItemProvider) async throws -> URL? {
        let resolved: (type: UTType, isVideo: Bool, mimeHint: String?) = {
            if provider.hasItemConformingToTypeIdentifier(UTType.image.identifier) {
                return (.image, false, nil)
            }
            if provider.hasItemConformingToTypeIdentifier(UTType.mpeg4Movie.identifier) {
                return (.mpeg4Movie, true, "video/mp4")
            }
            if provider.hasItemConformingToTypeIdentifier(UTType.quickTimeMovie.identifier) {
                return (.quickTimeMovie, true, "video/quicktime")
            }
            if provider.hasItemConformingToTypeIdentifier(UTType.movie.identifier) {
                return (.movie, true, "video/mp4")
            }
            if provider.hasItemConformingToTypeIdentifier(UTType.video.identifier) {
                return (.video, true, "video/mp4")
            }
            if let webmID = provider.registeredTypeIdentifiers.first(where: { $0.lowercased().contains("webm") }),
               let webmType = UTType(webmID)
            {
                return (webmType, true, "video/webm")
            }
            if provider.hasItemConformingToTypeIdentifier(UTType.audiovisualContent.identifier) {
                return (.audiovisualContent, true, "video/mp4")
            }
            return (.item, false, nil)
        }()
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("goat-composer-picks", isDirectory: true)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        Self.sweepStaleTempPicks(in: dir)
        return try await withCheckedThrowingContinuation { continuation in
            provider.loadFileRepresentation(forTypeIdentifier: resolved.type.identifier) { url, error in
                if let error {
                    continuation.resume(throwing: error)
                    return
                }
                guard let url else {
                    continuation.resume(returning: nil)
                    return
                }
                let ext = DraftAttachmentMediaMIME.preferredFileExtension(
                    forMimeType: resolved.mimeHint ?? resolved.type.preferredMIMEType,
                    isVideoHint: resolved.isVideo,
                    existingExtension: url.pathExtension
                )
                let dest = dir.appendingPathComponent("\(UUID().uuidString).\(ext)")
                do {
                    try FileManager.default.copyItem(at: url, to: dest)
                    continuation.resume(returning: dest)
                } catch {
                    continuation.resume(throwing: error)
                }
            }
        }
    }

    private static func sweepStaleTempPicks(in dir: URL, olderThan seconds: TimeInterval = 300) {
        let cutoff = Date().addingTimeInterval(-seconds)
        Task.detached(priority: .utility) {
            let fm = FileManager.default
            guard let files = try? fm.contentsOfDirectory(
                at: dir,
                includingPropertiesForKeys: [.contentModificationDateKey],
                options: [.skipsHiddenFiles]
            ) else { return }
            for file in files {
                if let modDate = (try? file.resourceValues(forKeys: [.contentModificationDateKey]))?.contentModificationDate,
                   modDate < cutoff
                {
                    try? fm.removeItem(at: file)
                }
            }
        }
    }
    #endif

    private func stagePhotos(_ items: [PhotosPickerItem]) async {
        let allowed = ComposerAttachmentMenuModel.remainingSlots(staged: viewModel.stagedAttachments.count)
        guard allowed > 0 else {
            attachmentLimitAlert = ComposerAlert(
                title: ComposerAttachmentMenuModel.photoLibraryLimitAlertTitle,
                message: ComposerAttachmentMenuModel.attachmentLimitMessage()
            )
            return
        }
        let capped = Array(items.prefix(allowed))
        if items.count > allowed {
            attachmentLimitAlert = ComposerAlert(
                title: ComposerAttachmentMenuModel.photoLibraryLimitAlertTitle,
                message: ComposerAttachmentMenuModel.attachmentLimitMessage()
            )
        }
        for item in capped {
            do {
                guard let data = try await item.loadTransferable(type: Data.self) else { continue }
                let contentType = item.supportedContentTypes.first
                let isVideo = DraftAttachmentMediaMIME.isPickedVideoContentTypes(item.supportedContentTypes)
                let ext = DraftAttachmentMediaMIME.preferredFileExtension(
                    forMimeType: contentType?.preferredMIMEType,
                    isVideoHint: isVideo,
                    existingExtension: contentType?.preferredFilenameExtension ?? ""
                )
                stage(data: data, fileExtension: ext)
            } catch {
                viewModel.sendErrorMessage = error.localizedDescription
            }
        }
    }

    private func stage(data: Data, fileExtension: String) {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("goat-composer-picks", isDirectory: true)
        do {
            try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
            let url = dir.appendingPathComponent("\(UUID().uuidString).\(fileExtension)")
            try data.write(to: url, options: .atomic)
            viewModel.stageImportedFileURLs([url])
        } catch {
            viewModel.sendErrorMessage = error.localizedDescription
        }
    }

    static func openSettings() {
        #if os(iOS)
        if let url = URL(string: UIApplication.openSettingsURLString) {
            UIApplication.shared.open(url)
        }
        #endif
    }

    /// Camera availability and access before presenting it (RN `composerImages.ts:860-910`).
    @MainActor
    static func cameraRefusalBeforePresenting() async -> ComposerCameraRefusal? {
        #if os(iOS)
        guard UIImagePickerController.isSourceTypeAvailable(.camera) else { return .unavailable }
        switch AVCaptureDevice.authorizationStatus(for: .video) {
        case .authorized:
            return nil
        case .notDetermined:
            return await AVCaptureDevice.requestAccess(for: .video) ? nil : .permissionDenied
        default:
            return .permissionDenied
        }
        #else
        return .unavailable
        #endif
    }
}

#if os(iOS)
/// Fresh `PHPickerViewController` wrapper presented via `.sheet` so repeated multi-photo picks
/// (0 -> 1 -> 2 -> ... staged attachments) always construct a clean picker configuration with
/// the latest remaining `selectionLimit` and never jam SwiftUI's `.photosPicker` modifier.
struct ComposerPhotoLibraryPicker: UIViewControllerRepresentable {
    let selectionLimit: Int
    let includesVideos: Bool
    let onFinish: ([PHPickerResult]) -> Void

    func makeCoordinator() -> Coordinator { Coordinator(onFinish: onFinish) }

    func makeUIViewController(context: Context) -> PHPickerViewController {
        var config = PHPickerConfiguration(photoLibrary: .shared())
        config.selectionLimit = max(1, selectionLimit)
        config.filter = includesVideos ? .any(of: [.images, .videos]) : .images
        let picker = PHPickerViewController(configuration: config)
        picker.delegate = context.coordinator
        return picker
    }

    func updateUIViewController(_ controller: PHPickerViewController, context: Context) {
        context.coordinator.onFinish = onFinish
    }

    final class Coordinator: NSObject, PHPickerViewControllerDelegate {
        var onFinish: ([PHPickerResult]) -> Void
        init(onFinish: @escaping ([PHPickerResult]) -> Void) { self.onFinish = onFinish }

        func picker(_ picker: PHPickerViewController, didFinishPicking results: [PHPickerResult]) {
            onFinish(results)
        }
    }
}

/// One-shot still camera (`launchCameraAsync` images only, no editing).
struct ComposerCameraPicker: UIViewControllerRepresentable {
    let onFinish: (Data?) -> Void

    func makeCoordinator() -> Coordinator { Coordinator(onFinish: onFinish) }

    func makeUIViewController(context: Context) -> UIImagePickerController {
        let picker = UIImagePickerController()
        picker.sourceType = .camera
        picker.mediaTypes = [UTType.image.identifier]
        picker.allowsEditing = false
        picker.delegate = context.coordinator
        return picker
    }

    func updateUIViewController(_ controller: UIImagePickerController, context: Context) {}

    final class Coordinator: NSObject, UIImagePickerControllerDelegate, UINavigationControllerDelegate {
        let onFinish: (Data?) -> Void
        init(onFinish: @escaping (Data?) -> Void) { self.onFinish = onFinish }

        func imagePickerController(
            _ picker: UIImagePickerController,
            didFinishPickingMediaWithInfo info: [UIImagePickerController.InfoKey: Any]
        ) {
            let image = info[.originalImage] as? UIImage
            onFinish(image?.jpegData(compressionQuality: 1))
        }

        func imagePickerControllerDidCancel(_ picker: UIImagePickerController) {
            onFinish(nil)
        }
    }
}
#endif
