import CoreGraphics
import Foundation
import Observation
import SwiftUI

/// What a tap on a staged composer attachment opens in the app's full-screen media viewer (`ThreadMediaViewer`).
///
/// Photos and videos open as one gallery in strip order, so a swipe moves between them; a PDF or audio file opens on its own.
/// Other files have no viewer here and return nil.
enum ComposerAttachmentPreview {
    struct Gallery: Equatable {
        let items: [ThreadMediaItem]
        /// The `ThreadMediaItem.id` the viewer opens on (its page selection).
        let index: Int
    }

    /// The viewer kind of a staged attachment, or nil when it has no local file or no viewer.
    static func kind(of item: ComposerAttachmentItem) -> ThreadMediaKind? {
        guard localFileURL(of: item) != nil else { return nil }
        let name = item.fileName.isEmpty ? item.localURI : item.fileName
        if DraftAttachmentMediaMIME.isVideo(mimeType: item.mimeType, fileName: item.fileName, localURI: item.localURI) {
            // AVFoundation cannot play every container (`.avi`, `.mkv`, `.ogv`).
            if ThreadMediaKind(path: name) == .video, !ThreadMediaKind.hasNativePreview(path: name) { return nil }
            return .video
        }
        if ComposerAttachmentPresentation.isImageAttachment(item) { return .image }
        let mime = ComposerAttachmentPresentation.normalizedBaseMimeType(item.mimeType)
        let pathKind = ThreadMediaKind(path: name)
        if mime == "application/pdf" || pathKind == .pdf { return .pdf }
        if mime.hasPrefix("audio/") || pathKind == .audio { return .audio }
        return nil
    }

    static func isPreviewable(_ item: ComposerAttachmentItem) -> Bool { kind(of: item) != nil }

    /// The gallery a tap on `id` opens, or nil when that attachment cannot be previewed.
    static func gallery(opening id: String, in attachments: [ComposerAttachmentItem]) -> Gallery? {
        guard let tapped = attachments.first(where: { $0.id == id }), let tappedKind = kind(of: tapped) else { return nil }
        let isMedia: (ThreadMediaKind) -> Bool = { $0 == .image || $0 == .video }
        let members: [(ComposerAttachmentItem, ThreadMediaKind)] = isMedia(tappedKind)
            ? attachments.compactMap { item in kind(of: item).flatMap { isMedia($0) ? (item, $0) : nil } }
            : [(tapped, tappedKind)]
        var items: [ThreadMediaItem] = []
        var index = 0
        for (position, member) in members.enumerated() {
            guard let url = localFileURL(of: member.0) else { continue }
            items.append(ThreadMediaItem(id: position, title: member.0.fileName, source: .localExport(url), kind: member.1))
            if member.0.id == id { index = position }
        }
        return items.isEmpty ? nil : Gallery(items: items, index: index)
    }

    private static func localFileURL(of item: ComposerAttachmentItem) -> URL? {
        guard !item.localURI.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return nil }
        let url = ComposerAttachmentPresentation.resolveLocalFileURL(from: item.localURI)
        return url.isFileURL ? url : nil
    }
}

/// The open preview of one composer. Each composer's view model owns one, so opening, closing and the draft are testable
/// without a view; opening never changes the draft text or its attachments.
@MainActor
@Observable
final class ComposerAttachmentPreviewModel {
    /// Kept after closing so the viewer does not redraw empty while its cover slides away.
    private(set) var gallery: ComposerAttachmentPreview.Gallery?
    var isPresented = false
    @ObservationIgnored let loader = ThreadMediaLoader(loadWorkspace: nil)

    /// Opens the viewer on `id`. Returns false, and changes nothing, when the attachment has no preview.
    @discardableResult
    func open(_ id: String, in attachments: [ComposerAttachmentItem]) -> Bool {
        guard let next = ComposerAttachmentPreview.gallery(opening: id, in: attachments) else { return false }
        gallery = next
        isPresented = true
        return true
    }

    func dismiss() { isPresented = false }
}

extension ThreadDetailViewModel {
    /// A tap on a staged attachment of the thread composer: opens the viewer and leaves the draft as it is.
    func previewComposerAttachment(id: String) {
        attachmentPreview.open(id, in: stagedAttachments)
    }
}

extension GoatBotFullViewModel {
    /// A tap on a staged attachment of the bot composer: opens the viewer and leaves the draft as it is.
    func previewAttachment(id: String) {
        attachmentPreview.open(id, in: attachments)
    }
}

extension NewTaskDraftViewModel {
    /// Opens the viewer for a staged photo or video of the draft. Returns false for other files, which keep their
    /// attachment screen.
    @discardableResult
    func previewDraftMedia(id: String) -> Bool {
        guard let item = attachments.first(where: { $0.id == id }),
              let kind = ComposerAttachmentPreview.kind(of: item),
              kind == .image || kind == .video else { return false }
        return attachmentPreview.open(id, in: attachments)
    }
}

extension View {
    /// Presents a composer's attachment preview full screen (a sheet on macOS), over the composer, which stays as it was.
    func composerAttachmentPreview(_ model: ComposerAttachmentPreviewModel) -> some View {
        threadMediaViewer(
            isPresented: Binding(get: { model.isPresented }, set: { model.isPresented = $0 }),
            items: model.gallery?.items ?? [],
            index: model.gallery?.index ?? 0,
            loader: model.loader
        )
    }
}

/// Where a tap on a staged `72pt` thumbnail lands. The remove badge owns only a small square in the top-trailing corner, so
/// the body and the center of the tile always open the preview (a real-device tap on the photo once removed it, because a
/// `44pt` remove target covered the tile's center).
enum ComposerThumbnailHitRegion {
    enum Target: Equatable { case preview, remove }

    /// The side of the remove badge's square hit area in the tile's top-trailing corner.
    static let removeHitSide: CGFloat = 28
    /// The visible badge's distance from the tile's top and trailing edges.
    static let removeBadgeInset: CGFloat = 3

    static func removeHitRect(tileSide: CGFloat) -> CGRect {
        CGRect(x: tileSide - removeHitSide, y: 0, width: removeHitSide, height: removeHitSide)
    }

    static func target(at point: CGPoint, tileSide: CGFloat) -> Target {
        removeHitRect(tileSide: tileSide).contains(point) ? .remove : .preview
    }
}

/// The `×` badge of a staged thumbnail: a `22pt` dark circle whose hit area is the `28pt` corner square of
/// `ComposerThumbnailHitRegion`. Place it in a `ZStack(alignment: .topTrailing)` over the tile.
struct ComposerThumbnailRemoveBadge: View {
    let accessibilityLabel: String
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            Image(systemName: "xmark")
                .font(.system(size: 9, weight: .bold))
                .foregroundStyle(Color.white)
                .frame(width: ComposerAttachmentStripView.removeBadgeSize, height: ComposerAttachmentStripView.removeBadgeSize)
                .background(Color.black.opacity(0.62), in: Circle())
                .padding(ComposerThumbnailHitRegion.removeBadgeInset)
                .frame(
                    width: ComposerThumbnailHitRegion.removeHitSide,
                    height: ComposerThumbnailHitRegion.removeHitSide,
                    alignment: .topTrailing
                )
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(accessibilityLabel)
    }
}
