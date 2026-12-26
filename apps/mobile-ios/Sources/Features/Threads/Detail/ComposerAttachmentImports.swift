import Foundation
import Observation
import PhotosUI
import SwiftUI
import UniformTypeIdentifiers

/// A photo or video the person picked. `copy` brings it onto this device, which takes a while for one that is only in iCloud.
struct ComposerPickedFile {
    let isVideo: Bool
    /// The copy, or nil when the library had nothing to give.
    let copy: @MainActor () async throws -> URL?
}

/// Picked photos and videos that are not in the draft yet. They count from the moment the picker hands them over, so Send can
/// wait for them, and each one stays until it is in the draft, has failed or was removed.
@MainActor
@Observable
final class ComposerAttachmentImports {
    struct Item: Identifiable, Equatable, Sendable {
        let id: UUID
        let isVideo: Bool
        /// The chat it was picked for, on a screen that shows several.
        let home: String
    }

    private(set) var items: [Item] = []
    @ObservationIgnored private var copies: [UUID: Task<URL?, any Error>] = [:]
    /// The last pick of each chat. A download that hangs in one chat does not hold up another.
    @ObservationIgnored private var running: [String: (pick: UUID, task: Task<Void, Never>)] = [:]

    /// Copies the files one after another, in the order they were picked, and hands each one over. The copy is deleted afterwards.
    /// `deliver` may take a while. It asks its second argument right before it adds the file, since the person can remove it until then.
    @discardableResult
    func start(
        _ files: [ComposerPickedFile],
        home: String = "",
        deliver: @escaping @MainActor (Result<URL, any Error>, _ isWanted: @MainActor () -> Bool) async -> Void
    ) -> Task<Void, Never> {
        let queue = files.map { (item: Item(id: UUID(), isVideo: $0.isVideo, home: home), file: $0) }
        items += queue.map(\.item)
        let earlier = running[home]?.task, pick = UUID()
        let task = Task {
            await earlier?.value
            for (item, file) in queue where isWaiting(item.id) {
                let copy = Task { try await file.copy() }
                copies[item.id] = copy
                let result = await copy.result
                copies[item.id] = nil
                let url = try? result.get()
                if isWaiting(item.id) {
                    await deliver(result.flatMap { $0.map(Result.success) ?? .failure(ComposerPickedFileError.nothingToCopy) }) {
                        isWaiting(item.id)
                    }
                    items.removeAll { $0.id == item.id }
                }
                if let url { try? FileManager.default.removeItem(at: url) }
            }
            if running[home]?.pick == pick { running[home] = nil }
        }
        running[home] = (pick, task)
        return task
    }

    /// The person no longer wants this one. Send does not wait for it any more, even when its download does not stop.
    func cancel(_ id: UUID) {
        items.removeAll { $0.id == id }
        copies[id]?.cancel()
    }

    private func isWaiting(_ id: UUID) -> Bool { items.contains { $0.id == id } }
}

enum ComposerPickedFileError: LocalizedError {
    case nothingToCopy

    var errorDescription: String? { GoatL10n.sourceText("Could not attach file") }
}

// MARK: - Copies of what the pickers hand over

extension ComposerAttachmentPickers {
    static func pickedFile(_ provider: NSItemProvider) -> ComposerPickedFile {
        let isVideo = !provider.hasItemConformingToTypeIdentifier(UTType.image.identifier)
            && provider.hasItemConformingToTypeIdentifier(UTType.audiovisualContent.identifier)
        return ComposerPickedFile(isVideo: isVideo) { try await copyPickerItemToTemp(provider) }
    }

    static func pickedFile(_ item: PhotosPickerItem) -> ComposerPickedFile {
        let isVideo = DraftAttachmentMediaMIME.isPickedVideoContentTypes(item.supportedContentTypes)
        return ComposerPickedFile(isVideo: isVideo) {
            guard let data = try await item.loadTransferable(type: Data.self) else { return nil }
            let type = item.supportedContentTypes.first
            let fileExtension = DraftAttachmentMediaMIME.preferredFileExtension(
                forMimeType: type?.preferredMIMEType, isVideoHint: isVideo, existingExtension: type?.preferredFilenameExtension ?? ""
            )
            return try writeToTemp(data, fileExtension: fileExtension)
        }
    }

    static func writeToTemp(_ data: Data, fileExtension: String) throws -> URL {
        let url = try tempPicksFolder().appendingPathComponent("\(UUID().uuidString).\(fileExtension)")
        try data.write(to: url, options: .atomic)
        return url
    }

    private static func tempPicksFolder() throws -> URL {
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent("goat-composer-picks", isDirectory: true)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        return folder
    }

    /// Copies a picked photo or video to a temporary file. Cancelling the task stops the download and returns at once.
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
        let folder = try tempPicksFolder()
        sweepStaleTempPicks(in: folder)
        let answer = PickedFileAnswer()
        return try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { continuation in
                answer.wait(continuation)
                let progress = provider.loadFileRepresentation(forTypeIdentifier: resolved.type.identifier) { url, error in
                    if let error { return answer.give(.failure(error)) }
                    guard let url else { return answer.give(.success(nil)) }
                    let ext = DraftAttachmentMediaMIME.preferredFileExtension(
                        forMimeType: resolved.mimeHint ?? resolved.type.preferredMIMEType,
                        isVideoHint: resolved.isVideo,
                        existingExtension: url.pathExtension
                    )
                    let copy = folder.appendingPathComponent("\(UUID().uuidString).\(ext)")
                    answer.give(Result {
                        try FileManager.default.copyItem(at: url, to: copy)
                        // A copy keeps the date of the photo, and the sweep deletes what looks old.
                        try? FileManager.default.setAttributes([.modificationDate: Date()], ofItemAtPath: copy.path)
                        return copy
                    })
                }
                answer.stopOnCancel(progress)
            }
        } onCancel: {
            answer.cancel()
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
}

/// Answers once, with the copy or with the cancellation, whichever comes first. A copy that comes too late is deleted.
private final class PickedFileAnswer: @unchecked Sendable {
    private let lock = NSLock()
    private var continuation: CheckedContinuation<URL?, any Error>?
    private var progress: Progress?
    private var isCancelled = false

    func wait(_ continuation: CheckedContinuation<URL?, any Error>) {
        let isTooLate = lock.withLock {
            if !isCancelled { self.continuation = continuation }
            return isCancelled
        }
        if isTooLate { continuation.resume(throwing: CancellationError()) }
    }

    func stopOnCancel(_ progress: Progress) {
        let isTooLate = lock.withLock {
            self.progress = progress
            return isCancelled
        }
        if isTooLate { progress.cancel() }
    }

    func give(_ result: Result<URL?, any Error>) {
        if let waiting = takeContinuation() { return waiting.resume(with: result) }
        if case .success(let copy?) = result { try? FileManager.default.removeItem(at: copy) }
    }

    func cancel() {
        let progress = lock.withLock {
            isCancelled = true
            return self.progress
        }
        takeContinuation()?.resume(throwing: CancellationError())
        progress?.cancel()
    }

    private func takeContinuation() -> CheckedContinuation<URL?, any Error>? {
        lock.withLock {
            defer { continuation = nil }
            return continuation
        }
    }
}

// MARK: - Placeholder

/// Stands in the attachment strip for a photo or video that is still being copied.
struct ComposerImportingTile: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let isVideo: Bool
    let onCancel: () -> Void

    private var copyLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: ComposerAttachmentStripView.thumbnailCornerRadius, style: .continuous)
        ZStack(alignment: .topTrailing) {
            ProgressView()
                .tint(palette.iconMuted.color)
                .frame(width: ComposerAttachmentStripView.thumbnailSize, height: ComposerAttachmentStripView.thumbnailSize)
                .background(palette.recessedTray.color, in: shape)
                .overlay(shape.strokeBorder(palette.border.color.opacity(0.6), lineWidth: GoatTokens.Layout.hairlineWidth))
                .accessibilityElement(children: .ignore)
                .accessibilityLabel(
                    isVideo
                        ? GoatL10n.string(forKey: "files_loading_video", defaultValue: "Loading video", locale: copyLocale)
                        : GoatL10n.sourceText("Preparing images", locale: copyLocale)
                )
            Button(action: onCancel) {
                Image(systemName: "xmark")
                    .font(.system(size: 9, weight: .bold))
                    .foregroundStyle(Color.white)
                    .frame(width: ComposerAttachmentStripView.removeBadgeSize, height: ComposerAttachmentStripView.removeBadgeSize)
                    .background(Color.black.opacity(0.62), in: Circle())
                    .padding(4)
                    .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget, alignment: .topTrailing)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel(GoatL10n.string(.actionCancel, locale: copyLocale))
        }
    }
}
