import XCTest
@testable import GoatMobileiOSCore

/// U3-12: the composer `+` menu items, gates, copy and persistence toggle (RN `ComposerAttachmentButton.tsx:34-56`).
final class S8AttachmentMenuTests: XCTestCase {
    private func context(
        files: Bool = false,
        draft: Bool = false,
        media: Bool = false,
        persistence: Bool = false,
        enabled: Bool = false
    ) -> ComposerAttachmentMenuModel.Context {
        ComposerAttachmentMenuModel.Context(
            fileAttachments: files,
            isDraft: draft,
            hasMediaStudio: media,
            offersPersistence: persistence,
            persistenceEnabled: enabled
        )
    }

    func testMenuOrderGatesAndSymbols() {
        XCTAssertEqual(ComposerAttachmentMenuModel.items(context()).map(\.title), ["Photo Library", "Take Photo"])
        let full = ComposerAttachmentMenuModel.items(context(files: true, media: true, persistence: true, enabled: true))
        XCTAssertEqual(full.map(\.title), ["Photo Library", "Take Photo", "Choose Files", "Media Studio", "Persistence mode"])
        XCTAssertEqual(full.map(\.symbol), ["photo", "camera", "folder", "photo.on.rectangle", "repeat"])
        XCTAssertEqual(full.last?.subtitle, "Keeps working on longer tasks in this thread. May use more time and tokens.")
        XCTAssertEqual(full.last?.isChecked, true)
        XCTAssertFalse(ComposerAttachmentMenuModel.items(context(files: true, draft: true, media: true)).contains { $0.action == .mediaStudio })
        XCTAssertFalse(ComposerAttachmentMenuModel.items(context(files: true, media: false)).contains { $0.action == .mediaStudio })
        XCTAssertFalse(ComposerAttachmentMenuModel.items(context(persistence: true, enabled: false)).last?.isChecked ?? true)
    }

    func testPhotoLibraryVideosOnlyWithUploadsAndByteLimitAndSlotsCapAtHundred() {
        XCTAssertFalse(ComposerAttachmentMenuModel.includesVideos(ComposerAttachmentCapabilities(attachmentUploads: true, maxUploadBytes: nil)))
        XCTAssertFalse(ComposerAttachmentMenuModel.includesVideos(ComposerAttachmentCapabilities(attachmentUploads: false, maxUploadBytes: 10)))
        XCTAssertTrue(ComposerAttachmentMenuModel.includesVideos(ComposerAttachmentCapabilities(attachmentUploads: true, maxUploadBytes: 10)))
        XCTAssertEqual(ComposerAttachmentMenuModel.remainingSlots(staged: 3), 97)
        XCTAssertEqual(ComposerAttachmentMenuModel.remainingSlots(staged: 140), 0)
    }

    func testPersistenceToggleFlipsSelectionOnlyWhenTheModelOffersIt() {
        let persistence = ProviderOptionDescriptor(id: "persistenceMode", label: "Persistent", kind: .boolean(currentValue: nil))
        let base = ComposerConfiguration(modelID: "m", modelLabel: "M", effort: .high)
        let on = ComposerAttachmentMenuModel.togglingPersistence(base, descriptors: [persistence])
        XCTAssertEqual(on.optionSelections, [ProviderOptionSelection(id: "persistenceMode", value: .bool(true))])
        let off = ComposerAttachmentMenuModel.togglingPersistence(on, descriptors: [persistence])
        XCTAssertEqual(off.optionSelections, [ProviderOptionSelection(id: "persistenceMode", value: .bool(false))])
        XCTAssertEqual(ComposerAttachmentMenuModel.togglingPersistence(base, descriptors: []), base)
    }

    func testCameraRefusalCopyMatchesRN() {
        XCTAssertEqual(ComposerCameraRefusal.permissionDenied.title, "Camera access needed")
        XCTAssertEqual(ComposerCameraRefusal.permissionDenied.message, "Camera access was denied for this app. Open Settings to enable it.")
        XCTAssertTrue(ComposerCameraRefusal.permissionDenied.offersSettings)
        XCTAssertEqual(ComposerCameraRefusal.unavailable.title, "Camera unavailable")
        XCTAssertEqual(
            ComposerCameraRefusal.unavailable.message,
            "This device has no camera to take a photo with. Choose one from your Photo Library instead."
        )
        XCTAssertFalse(ComposerCameraRefusal.unavailable.offersSettings)
    }

    func testComposerPlusOpensTheMenuNotTheFilesPicker() throws {
        let source = try ComposerSourceScan.composerSources()
        XCTAssertTrue(source.contains("ComposerAttachmentMenu("))
        XCTAssertTrue(source.contains(".photosPicker("))
        XCTAssertTrue(source.contains("UIImagePickerController"))
        XCTAssertFalse(source.contains("isFileImporterPresented = true\n        } label: {\n            Image(systemName: \"plus\")"))
    }

    /// P8B1-10: at 100 staged attachments Photo Library alerts with RN copy and never passes maxSelectionCount 0.
    @MainActor
    func testPhotoLibraryRefusesPresentationAtAttachmentLimitAndNeverPassesZeroMaxSelectionCount() {
        XCTAssertEqual(ComposerAttachmentMenuModel.photoLibraryPresentation(staged: 0), .present(maxSelectionCount: 100))
        XCTAssertEqual(ComposerAttachmentMenuModel.photoLibraryPresentation(staged: 99), .present(maxSelectionCount: 1))
        let expectedAlert = ComposerAlert(
            title: "Could not attach photo or video",
            message: "You can attach up to 100 attachments per message."
        )
        XCTAssertEqual(ComposerAttachmentMenuModel.photoLibraryPresentation(staged: 100), .atLimit(expectedAlert))
        XCTAssertEqual(ComposerAttachmentMenuModel.photoLibraryPresentation(staged: 140), .atLimit(expectedAlert))
        XCTAssertGreaterThanOrEqual(ComposerAttachmentPickers.photosPickerSelectionLimit(staged: 100), 1)
        XCTAssertGreaterThanOrEqual(ComposerAttachmentPickers.photosPickerSelectionLimit(staged: 140), 1)
    }
}
