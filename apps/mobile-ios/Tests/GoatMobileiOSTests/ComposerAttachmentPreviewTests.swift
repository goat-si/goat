import SwiftUI
import XCTest
#if canImport(UIKit)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif
@testable import GoatMobileiOSCore

/// Real-device bug (2026-12-26): a tap on a staged photo in the composer removed it. The `×` button's invisible `44pt`
/// target covered the `72pt` tile's center, and the tile had no preview. A tap on the body must open the full-screen viewer
/// in every composer (thread, bot, new task); only the badge's corner removes the file.
@MainActor
final class ComposerAttachmentPreviewTests: XCTestCase {
    private let tile = ComposerAttachmentStripView.thumbnailSize

    // MARK: - (a) and (b): where a tap lands

    func testCenterAndBodyOfTheThumbnailOpenThePreview() {
        let center = CGPoint(x: tile / 2, y: tile / 2)
        XCTAssertEqual(ComposerThumbnailHitRegion.target(at: center, tileSide: tile), .preview, "the center must preview, never remove")
        for point in [CGPoint(x: 8, y: 8), CGPoint(x: 8, y: 64), CGPoint(x: 64, y: 64), CGPoint(x: 40, y: 30), CGPoint(x: 43, y: 10)] {
            XCTAssertEqual(ComposerThumbnailHitRegion.target(at: point, tileSide: tile), .preview, "\(point) is the photo's body")
        }
        let remove = ComposerThumbnailHitRegion.removeHitRect(tileSide: tile)
        XCTAssertFalse(remove.contains(center))
        XCTAssertLessThanOrEqual(remove.width, 28)
        XCTAssertLessThanOrEqual(remove.height, 28)
        XCTAssertLessThan(remove.width * remove.height, tile * tile * 0.16, "the remove square stays a small corner of the tile")
    }

    func testOnlyTheTopTrailingCornerRemoves() {
        let badgeCenter = CGPoint(
            x: tile - ComposerThumbnailHitRegion.removeBadgeInset - ComposerAttachmentStripView.removeBadgeSize / 2,
            y: ComposerThumbnailHitRegion.removeBadgeInset + ComposerAttachmentStripView.removeBadgeSize / 2
        )
        XCTAssertEqual(ComposerThumbnailHitRegion.target(at: badgeCenter, tileSide: tile), .remove)
        XCTAssertEqual(ComposerThumbnailHitRegion.target(at: CGPoint(x: tile - 1, y: 1), tileSide: tile), .remove)
        // The visible badge lies inside its own hit square.
        let badge = CGRect(
            x: badgeCenter.x - ComposerAttachmentStripView.removeBadgeSize / 2,
            y: badgeCenter.y - ComposerAttachmentStripView.removeBadgeSize / 2,
            width: ComposerAttachmentStripView.removeBadgeSize,
            height: ComposerAttachmentStripView.removeBadgeSize
        )
        XCTAssertTrue(ComposerThumbnailHitRegion.removeHitRect(tileSide: tile).contains(badge))
    }

    /// The laid-out remove button is the hit square, measured from SwiftUI, so the view cannot grow back to `44pt`.
    func testTheRemoveBadgeLaysOutAsTheCornerSquare() {
        let size = Self.fittingSize(ComposerThumbnailRemoveBadge(accessibilityLabel: "Remove", action: {}))
        XCTAssertEqual(size.width, ComposerThumbnailHitRegion.removeHitSide, accuracy: 0.5)
        XCTAssertEqual(size.height, ComposerThumbnailHitRegion.removeHitSide, accuracy: 0.5)
        XCTAssertLessThanOrEqual(size.width, 28.5, "the laid-out remove target is a corner square of at most 28pt")
        XCTAssertLessThanOrEqual(size.height, 28.5)
        let laidOut = CGRect(x: tile - size.width, y: 0, width: size.width, height: size.height)
        XCTAssertFalse(laidOut.contains(CGPoint(x: tile / 2, y: tile / 2)), "the laid-out remove target must not cover the center")

        // A whole tile with its badge stays 72 x 72: the badge sits inside the corner and adds nothing around it.
        let video = ComposerAttachmentItem(id: "v", fileName: "clip.mov", mimeType: "video/quicktime", sizeLabel: "", localURI: "/tmp/clip.mov")
        let tileSize = Self.fittingSize(ComposerVideoThumbnailTile(item: video, onPreview: {}, onRemove: {}))
        XCTAssertEqual(tileSize.width, tile, accuracy: 0.5)
        XCTAssertEqual(tileSize.height, tile, accuracy: 0.5)
    }

    // MARK: - What the viewer shows

    func testAPhotoOpensAGalleryOfThePhotosAndVideosInStripOrder() throws {
        let items = Self.mixedAttachments
        let gallery = try XCTUnwrap(ComposerAttachmentPreview.gallery(opening: "photo-2", in: items))
        XCTAssertEqual(gallery.items.map(\.title), ["one.png", "clip.mp4", "two.jpg"])
        XCTAssertEqual(gallery.items.map(\.kind), [.image, .video, .image])
        XCTAssertEqual(gallery.items.map(\.id), [0, 1, 2])
        XCTAssertEqual(gallery.index, 2, "the viewer opens on the tapped photo")
        XCTAssertEqual(gallery.items[0].source, .localExport(URL(fileURLWithPath: "/tmp/one.png")))
        XCTAssertEqual(gallery.items[2].source, .localExport(URL(string: "file:///tmp/two.jpg")!), "a file URI (bot chat) works too")
    }

    func testAPDFOpensAloneAndOtherFilesHaveNoPreview() throws {
        let items = Self.mixedAttachments
        let pdf = try XCTUnwrap(ComposerAttachmentPreview.gallery(opening: "pdf", in: items))
        XCTAssertEqual(pdf.items.map(\.kind), [.pdf])
        XCTAssertEqual(pdf.index, 0)
        XCTAssertNil(ComposerAttachmentPreview.gallery(opening: "notes", in: items), "a text file has no viewer here")
        XCTAssertNil(ComposerAttachmentPreview.gallery(opening: "missing", in: items))
        let unsaved = ComposerAttachmentItem(id: "u", fileName: "x.png", mimeType: "image/png", sizeLabel: "", localURI: "")
        XCTAssertNil(ComposerAttachmentPreview.gallery(opening: "u", in: [unsaved]), "nothing to show without a local file")
        let mkv = ComposerAttachmentItem(id: "m", fileName: "x.mkv", mimeType: "video/x-matroska", sizeLabel: "", localURI: "/tmp/x.mkv")
        XCTAssertNil(ComposerAttachmentPreview.gallery(opening: "m", in: [mkv]), "AVFoundation cannot play it")
    }

    // MARK: - (c) every composer opens the viewer and keeps its draft

    func testThreadComposerOpensTheViewerAndKeepsTheDraft() throws {
        let suite = "composer-preview-\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let settings = SettingsPreferences(storage: UserDefaultsPreferenceStorage(defaults: defaults))
        let vm = ThreadDetailViewModel(threadID: "t-preview", client: PreviewGoatCoreClient(), settingsPreferences: settings)
        vm.composerText = "draft text"
        vm.stagedAttachments = Self.mixedAttachments

        vm.previewComposerAttachment(id: "photo-1")

        XCTAssertTrue(vm.attachmentPreview.isPresented)
        XCTAssertEqual(vm.attachmentPreview.gallery?.index, 0)
        XCTAssertEqual(vm.attachmentPreview.gallery?.items.count, 3)
        XCTAssertEqual(vm.stagedAttachments, Self.mixedAttachments, "a preview never removes a staged file")
        XCTAssertEqual(vm.composerText, "draft text")

        vm.attachmentPreview.dismiss()
        XCTAssertFalse(vm.attachmentPreview.isPresented)
        XCTAssertNotNil(vm.attachmentPreview.gallery, "the closing cover keeps drawing its pages")
        XCTAssertEqual(vm.stagedAttachments, Self.mixedAttachments)

        vm.previewComposerAttachment(id: "notes")
        XCTAssertFalse(vm.attachmentPreview.isPresented, "a file without a viewer opens nothing")
    }

    func testBotComposerOpensTheViewerAndKeepsTheDraft() async throws {
        let bot = await GoatBotFullTestHarness.loaded(ScriptedGoatBotService())
        bot.attachments = Self.mixedAttachments

        bot.previewAttachment(id: "video")

        XCTAssertTrue(bot.attachmentPreview.isPresented)
        XCTAssertEqual(bot.attachmentPreview.gallery?.index, 1)
        XCTAssertEqual(bot.attachmentPreview.gallery?.items.map(\.kind), [.image, .video, .image])
        XCTAssertEqual(bot.attachments, Self.mixedAttachments, "a preview never removes a staged file")
    }

    func testNewTaskComposerOpensPhotosInTheViewerAndOtherFilesOnTheirScreen() async throws {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("composer-preview-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: dir) }
        let store = NewTaskDraftStore(fileURL: dir.appendingPathComponent("drafts.json"), scheduler: { _, work in work() })
        let flow = NewTaskFlowStore(client: PreviewGoatCoreClient(), store: store)
        await flow.loadContext()
        let draftId = flow.activate(GoatThreadDraft(requestId: "preview", environmentId: "mac-studio", projectId: "proj-goat"))
        let vm = NewTaskDraftViewModel(draftId: draftId, flow: flow, onOpenThread: { _ in })
        for item in Self.mixedAttachments { vm.addAttachment(item) }
        var navigated: [GoatRoute] = []
        let composer = NewTaskDraftComposer(viewModel: vm) { navigated.append($0) }

        composer.openAttachment(id: "photo-2")
        XCTAssertTrue(vm.attachmentPreview.isPresented, "a staged photo opens the full-screen viewer")
        XCTAssertEqual(vm.attachmentPreview.gallery?.index, 2)
        XCTAssertEqual(navigated, [])
        XCTAssertEqual(vm.attachments.map(\.id), Self.mixedAttachments.map(\.id))

        vm.attachmentPreview.dismiss()
        composer.openAttachment(id: "notes")
        XCTAssertFalse(vm.attachmentPreview.isPresented)
        XCTAssertEqual(navigated, [.newTaskAttachment(attachmentId: "notes")], "other files keep their attachment screen")
    }

    // MARK: - Fixtures

    private static let mixedAttachments: [ComposerAttachmentItem] = [
        ComposerAttachmentItem(id: "photo-1", fileName: "one.png", mimeType: "image/png", sizeLabel: "1 KB", localURI: "/tmp/one.png"),
        ComposerAttachmentItem(id: "notes", fileName: "notes.txt", mimeType: "text/plain", sizeLabel: "1 KB", localURI: "/tmp/notes.txt"),
        ComposerAttachmentItem(id: "video", fileName: "clip.mp4", mimeType: "video/mp4", sizeLabel: "1 MB", localURI: "/tmp/clip.mp4"),
        ComposerAttachmentItem(id: "photo-2", fileName: "two.jpg", mimeType: "image/jpeg", sizeLabel: "1 KB", localURI: "file:///tmp/two.jpg"),
        ComposerAttachmentItem(id: "pdf", fileName: "spec.pdf", mimeType: "application/pdf", sizeLabel: "1 KB", localURI: "/tmp/spec.pdf"),
    ]

    private static func fittingSize(_ view: some View) -> CGSize {
        let proposal = CGSize(width: 400, height: 400)
        #if canImport(UIKit)
        return UIHostingController(rootView: view).sizeThatFits(in: proposal)
        #else
        return NSHostingController(rootView: view).sizeThatFits(in: proposal)
        #endif
    }
}
