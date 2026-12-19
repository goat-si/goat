import XCTest
@testable import GoatMobileiOSCore

@MainActor
final class FileMediaActionsTests: XCTestCase {
    private final class MockPlatformState {
        var copiedTexts: [String] = []
        var copiedImages: [(Data, String)] = []
        var sharedFiles: [(name: String, data: Data)] = []
        var copyImageError: (any Error)?
        var shareError: (any Error)?
        var lastShareFileURL: URL?
    }

    private struct SampleError: LocalizedError {
        let description: String
        var errorDescription: String? { description }
    }

    private func makePlatform(_ state: MockPlatformState) -> FileMediaActionsPlatform {
        FileMediaActionsPlatform(
            copyText: { text in
                state.copiedTexts.append(text)
            },
            copyImageData: { data, mimeType in
                if let error = state.copyImageError { throw error }
                state.copiedImages.append((data, mimeType))
            },
            shareFile: { url, _ in
                state.lastShareFileURL = url
                let data = try Data(contentsOf: url)
                state.sharedFiles.append((url.lastPathComponent, data))
                if let error = state.shareError { throw error }
            }
        )
    }

    private func workspaceImageSource(
        fullPath: String = "/repo/image.png",
        relativePath: String? = "image.png",
        mimeType: String = "image/png"
    ) -> FileMediaActionsSource {
        FileMediaActionsSource(
            name: "image.png",
            mimeType: mimeType,
            fullPath: fullPath,
            relativePath: relativePath,
            environmentId: "env-1"
        )
    }

    func testRasterImageMimeFilterMatchesRN() {
        XCTAssertTrue(FileMediaActionsModel.isCopyableRasterImage("image/png"))
        XCTAssertTrue(FileMediaActionsModel.isCopyableRasterImage("IMAGE/JPEG; charset=binary"))
        XCTAssertTrue(FileMediaActionsModel.isCopyableRasterImage("image/webp"))
        XCTAssertTrue(FileMediaActionsModel.isCopyableRasterImage("image/gif"))
        XCTAssertTrue(FileMediaActionsModel.isCopyableRasterImage("image/heic"))

        XCTAssertFalse(FileMediaActionsModel.isCopyableRasterImage("image/svg+xml"))
        XCTAssertFalse(FileMediaActionsModel.isCopyableRasterImage("image/svg+xml; charset=utf-8"))
        XCTAssertFalse(FileMediaActionsModel.isCopyableRasterImage("video/mp4"))
        XCTAssertFalse(FileMediaActionsModel.isCopyableRasterImage("audio/mpeg"))
        XCTAssertFalse(FileMediaActionsModel.isCopyableRasterImage("application/octet-stream"))
        XCTAssertFalse(FileMediaActionsModel.isCopyableRasterImage(""))
    }

    func testActionInventoryMatchesSourceAndExcludesOpenFile() {
        let state = MockPlatformState()

        let workspaceRaster = FileMediaActionsModel(
            source: workspaceImageSource(),
            canReadMedia: true,
            loadData: { Data([1, 2, 3]) },
            platform: makePlatform(state)
        )
        XCTAssertEqual(
            workspaceRaster.actions.map(\.id),
            [.copyFullPath, .copyRelativePath, .copyImage, .save]
        )
        XCTAssertEqual(
            workspaceRaster.actions.map(\.title),
            ["Copy full path", "Copy relative path", "Copy image", "Save or share"]
        )

        let outsideWorkspaceVideo = FileMediaActionsModel(
            source: FileMediaActionsSource(
                name: "clip.mp4",
                mimeType: "video/mp4",
                fullPath: "/tmp/clip.mp4",
                relativePath: nil,
                environmentId: "env-1"
            ),
            canReadMedia: true,
            loadData: { Data([1]) },
            platform: makePlatform(state)
        )
        XCTAssertEqual(outsideWorkspaceVideo.actions.map(\.id), [.copyFullPath, .save])

        let svgInWorkspace = FileMediaActionsModel(
            source: workspaceImageSource(mimeType: "image/svg+xml"),
            canReadMedia: true,
            loadData: { Data([1]) },
            platform: makePlatform(state)
        )
        XCTAssertEqual(svgInWorkspace.actions.map(\.id), [.copyFullPath, .copyRelativePath, .save])
    }

    func testReadAccessDeniedGatesCopyImageAndSaveWhilePreservingPathCopies() async throws {
        let state = MockPlatformState()
        var loadCalls = 0
        let model = FileMediaActionsModel(
            source: workspaceImageSource(),
            canReadMedia: false,
            loadData: {
                loadCalls += 1
                return Data([9, 9])
            },
            platform: makePlatform(state)
        )

        let byID = Dictionary(uniqueKeysWithValues: model.actions.map { ($0.id, $0) })
        let copyFull = try XCTUnwrap(byID[.copyFullPath])
        let copyRel = try XCTUnwrap(byID[.copyRelativePath])
        let copyImg = try XCTUnwrap(byID[.copyImage])
        let save = try XCTUnwrap(byID[.save])
        XCTAssertFalse(copyFull.isDisabled)
        XCTAssertFalse(copyRel.isDisabled)
        XCTAssertTrue(copyImg.isDisabled)
        XCTAssertTrue(save.isDisabled)

        await model.run(copyFull)
        await model.run(copyRel)
        await model.run(copyImg)
        await model.run(save)

        XCTAssertEqual(state.copiedTexts, ["/repo/image.png", "image.png"])
        XCTAssertEqual(loadCalls, 0)
        XCTAssertTrue(state.copiedImages.isEmpty)
        XCTAssertTrue(state.sharedFiles.isEmpty)
    }

    func testBusyStateGatesCopyImageAndSaveOnlyWhilePathCopiesRemainAvailable() async throws {
        let state = MockPlatformState()
        var continuation: CheckedContinuation<Data, any Error>?
        var loadCalls = 0
        let model = FileMediaActionsModel(
            source: workspaceImageSource(),
            canReadMedia: true,
            loadData: {
                loadCalls += 1
                return try await withCheckedThrowingContinuation { cont in
                    continuation = cont
                }
            },
            platform: makePlatform(state)
        )

        let saveAction = try XCTUnwrap(model.actions.first { $0.id == .save })
        let shareTask = Task { await model.run(saveAction) }
        while continuation == nil {
            await Task.yield()
        }

        let duringShare = Dictionary(uniqueKeysWithValues: model.actions.map { ($0.id, $0) })
        XCTAssertEqual(duringShare[.save]?.title, "Opening share sheet…")
        XCTAssertEqual(duringShare[.save]?.isDisabled, true)
        XCTAssertEqual(duringShare[.copyImage]?.isDisabled, true)
        XCTAssertEqual(duringShare[.copyFullPath]?.isDisabled, false)
        XCTAssertEqual(duringShare[.copyRelativePath]?.isDisabled, false)

        await model.run(try XCTUnwrap(duringShare[.copyFullPath]))
        await model.run(try XCTUnwrap(duringShare[.copyImage]))
        XCTAssertEqual(state.copiedTexts, ["/repo/image.png"])
        XCTAssertEqual(loadCalls, 1)

        continuation?.resume(returning: Data([0x89, 0x50, 0x4E, 0x47]))
        await shareTask.value

        XCTAssertFalse(model.isSharing)
        XCTAssertEqual(state.sharedFiles.count, 1)
        XCTAssertEqual(state.sharedFiles.first?.name, "image.png")

        // Also verify busy state while copying an image
        continuation = nil
        let copyAction = try XCTUnwrap(model.actions.first { $0.id == .copyImage })
        let copyTask = Task { await model.run(copyAction) }
        while continuation == nil {
            await Task.yield()
        }
        let duringCopy = Dictionary(uniqueKeysWithValues: model.actions.map { ($0.id, $0) })
        XCTAssertEqual(duringCopy[.copyImage]?.title, "Copying image…")
        XCTAssertEqual(duringCopy[.copyImage]?.isDisabled, true)
        XCTAssertEqual(duringCopy[.save]?.isDisabled, true)
        XCTAssertEqual(duringCopy[.copyFullPath]?.isDisabled, false)
        XCTAssertEqual(duringCopy[.copyRelativePath]?.isDisabled, false)

        continuation?.resume(returning: Data([0x89, 0x50, 0x4E, 0x47]))
        await copyTask.value
        XCTAssertFalse(model.isCopying)
        XCTAssertEqual(state.copiedImages.count, 1)
    }

    func testRevocationMidLoadStopsCopyAndShare() async throws {
        let state = MockPlatformState()
        var model: FileMediaActionsModel!
        model = FileMediaActionsModel(
            source: workspaceImageSource(),
            canReadMedia: true,
            loadData: {
                model.canReadMedia = false
                return Data([1, 2, 3])
            },
            platform: makePlatform(state)
        )

        let save = try XCTUnwrap(model.actions.first { $0.id == .save })
        await model.run(save)
        XCTAssertTrue(state.sharedFiles.isEmpty)
        XCTAssertNil(model.alert)

        model.canReadMedia = true
        let copyImg = try XCTUnwrap(model.actions.first { $0.id == .copyImage })
        await model.run(copyImg)
        XCTAssertTrue(state.copiedImages.isEmpty)
        XCTAssertNil(model.alert)
    }

    func testWindowsAndPosixPathFormattingForClipboard() async throws {
        let state = MockPlatformState()
        let winModel = FileMediaActionsModel(
            source: FileMediaActionsSource(
                name: "chart.png",
                mimeType: "image/png",
                fullPath: "C:\\repo\\sub\\chart.png",
                relativePath: "sub/chart.png",
                environmentId: "env-win"
            ),
            canReadMedia: true,
            loadData: { Data() },
            platform: makePlatform(state)
        )
        await winModel.run(try XCTUnwrap(winModel.actions.first { $0.id == .copyFullPath }))
        await winModel.run(try XCTUnwrap(winModel.actions.first { $0.id == .copyRelativePath }))
        XCTAssertEqual(state.copiedTexts, ["C:\\repo\\sub\\chart.png", "sub\\chart.png"])
    }

    func testCopyImageSuccessAndFailureAlert() async throws {
        let state = MockPlatformState()
        let bytes = Data([0x89, 0x50, 0x4E, 0x47])
        let okModel = FileMediaActionsModel(
            source: workspaceImageSource(),
            canReadMedia: true,
            loadData: { bytes },
            platform: makePlatform(state)
        )
        await okModel.run(try XCTUnwrap(okModel.actions.first { $0.id == .copyImage }))
        XCTAssertEqual(state.copiedImages.count, 1)
        XCTAssertEqual(state.copiedImages.first?.0, bytes)
        XCTAssertNil(okModel.alert)

        let failingModel = FileMediaActionsModel(
            source: workspaceImageSource(),
            canReadMedia: true,
            loadData: { throw SampleError(description: "The image could not be loaded. Reconnect and try again.") },
            platform: makePlatform(state)
        )
        await failingModel.run(try XCTUnwrap(failingModel.actions.first { $0.id == .copyImage }))
        XCTAssertEqual(failingModel.alert?.title, "Could not copy image")
        XCTAssertEqual(failingModel.alert?.message, "The image could not be loaded. Reconnect and try again.")
    }

    func testShareFailureAlertAndTempFileCleanup() async throws {
        let state = MockPlatformState()
        state.shareError = SampleError(description: "Could not prepare the attachment for sharing.")
        let model = FileMediaActionsModel(
            source: workspaceImageSource(),
            canReadMedia: true,
            loadData: { Data([1, 2, 3, 4]) },
            platform: makePlatform(state)
        )
        await model.run(try XCTUnwrap(model.actions.first { $0.id == .save }))
        XCTAssertEqual(model.alert?.title, "Could not share file")
        XCTAssertEqual(model.alert?.message, "Could not prepare the attachment for sharing.")
        if let tempURL = state.lastShareFileURL {
            XCTAssertFalse(FileManager.default.fileExists(atPath: tempURL.path))
        } else {
            XCTFail("Expected temporary share file to be written before sharing")
        }
    }

    /// Review round 2 P1: RN checks the current read grant before starting and again before handing data out
    /// (`state/mediaActions.ts:34-41,65-68,83-84`).
    func testCurrentReadGrantIsCheckedBeforeFetchingAndAfter() async throws {
        final class Box { var loads = 0; var grants: [Bool] = [] }
        let box = Box()
        let state = MockPlatformState()
        let model = FileMediaActionsModel(
            source: workspaceImageSource(),
            canReadMedia: true,
            loadData: { box.loads += 1; return Data([1, 2, 3]) },
            platform: makePlatform(state),
            readAccess: { box.grants.isEmpty ? false : box.grants.removeFirst() }
        )
        let copyImage = try XCTUnwrap(model.actions.first { $0.id == .copyImage })
        let save = try XCTUnwrap(model.actions.first { $0.id == .save })

        box.grants = [false]
        await model.run(copyImage)
        XCTAssertEqual(box.loads, 0, "a revoked grant stops the action before any fetch")
        XCTAssertTrue(state.copiedImages.isEmpty)
        XCTAssertNil(model.alert)
        XCTAssertFalse(model.canReadMedia)

        box.grants = [true, false]
        await model.run(copyImage)
        XCTAssertEqual(box.loads, 1)
        XCTAssertTrue(state.copiedImages.isEmpty, "a grant revoked during the fetch discloses nothing")

        box.grants = [true, true]
        await model.run(save)
        XCTAssertEqual(state.sharedFiles.count, 1)
        XCTAssertTrue(model.canReadMedia)
    }

    /// Review round 2 P2: an action that finished leaves nothing behind to cancel.
    func testFinishedActionsLeaveNoPendingTask() async throws {
        let state = MockPlatformState()
        let model = FileMediaActionsModel(
            source: workspaceImageSource(), canReadMedia: true, loadData: { Data([1]) }, platform: makePlatform(state)
        )
        model.start(try XCTUnwrap(model.actions.first { $0.id == .copyFullPath }))
        XCTAssertEqual(model.pendingTaskCount, 1)
        await waitUntilPolled("pending actions completed") { model.pendingTaskCount == 0 }
        XCTAssertEqual(model.pendingTaskCount, 0)
        XCTAssertEqual(state.copiedTexts, ["/repo/image.png"])
    }

    /// Fix-check P2: leaving the screen while the second grant check is still out copies and shares nothing,
    /// as RN checks its abort signal after each await (`state/mediaActions.ts:138-140`).
    func testLeavingDuringTheSecondGrantCheckCopiesAndSharesNothing() async throws {
        for id in [FileMediaActionID.copyImage, .save] {
            final class Gate { var calls = 0; var pending: CheckedContinuation<Bool, Never>? }
            let gate = Gate()
            let state = MockPlatformState()
            let model = FileMediaActionsModel(
                source: workspaceImageSource(),
                canReadMedia: true,
                loadData: { Data([1, 2, 3]) },
                platform: makePlatform(state),
                readAccess: {
                    gate.calls += 1
                    if gate.calls == 1 { return true }
                    return await withCheckedContinuation { gate.pending = $0 }
                }
            )
            model.start(try XCTUnwrap(model.actions.first { $0.id == id }))
            await waitUntilPolled("second grant check") { gate.pending != nil }
            let pending = try XCTUnwrap(gate.pending, "the second grant check is waiting")
            model.cancelPending()
            pending.resume(returning: true)
            for _ in 0..<100 { await Task.yield() }
            XCTAssertTrue(state.copiedImages.isEmpty, "\(id): nothing copied after leaving")
            XCTAssertTrue(state.sharedFiles.isEmpty, "\(id): nothing shared after leaving")
        }
    }
}

