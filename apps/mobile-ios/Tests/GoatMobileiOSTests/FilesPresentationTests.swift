import XCTest
@testable import GoatMobileiOSCore

final class FilesPresentationTests: XCTestCase {
    func testDefaultModesAndSwitch() {
        let markdown = FilePresentation(path: "README.MD", line: nil)
        XCTAssertEqual(markdown.mode, .preview)
        XCTAssertTrue(markdown.hasModeSwitch)
        XCTAssertEqual(FilePresentation(path: "README.md", line: 3).mode, .source)
        XCTAssertEqual(FilePresentation(path: "README.md", line: 0).mode, .preview)
        let image = FilePresentation(path: "assets/photo.png", line: nil)
        XCTAssertEqual(image.mode, .preview)
        XCTAssertFalse(image.hasModeSwitch)
        for path in ["main.swift", "archive.zip"] {
            let file = FilePresentation(path: path, line: nil)
            XCTAssertEqual(file.mode, .source, path)
            XCTAssertFalse(file.hasModeSwitch, path)
        }
        for path in ["movie.mp4", "index.html", "file.pdf", "table.csv", "image.SVG"] {
            XCTAssertEqual(FilePresentation(path: path, line: nil).mode, .preview, path)
        }
        XCTAssertTrue(FilePresentation(path: "index.html", line: nil).hasModeSwitch)
        XCTAssertFalse(FilePresentation(path: "file.pdf", line: nil).hasModeSwitch)
        XCTAssertEqual(FilePresentation(path: "table.csv", line: 7).mode, .source)
    }

    func testPreviewExtensionTable() {
        let extensions = [
            "md", "mdx", "markdown", "mdown", "mkd", "htm", "html", "pdf",
            "avif", "bmp", "gif", "ico", "heic", "heif", "jpeg", "jpg", "png", "svg", "tif", "tiff", "webp",
            "avi", "m4v", "mkv", "mov", "mp4", "ogv", "webm",
            "mp3", "wav", "ogg", "oga", "flac", "aac", "m4a", "opus", "aiff", "webm-audio", "weba", "csv", "tsv"
        ]
        for ext in extensions {
            XCTAssertEqual(FilePresentation(path: "file.\(ext.uppercased())", line: nil).mode, .preview, ext)
        }
        for ext in ["csv", "tsv", "md", "mdx", "markdown", "mdown", "mkd"] {
            XCTAssertEqual(FilePresentation(path: "file.\(ext)", line: 2).mode, .source, ext)
        }
    }

    @MainActor
    func testMenuModeActionsMatchPreviewableKinds() {
        for path in ["readme.md", "index.html", "file.pdf", "table.csv", "table.tsv"] {
            let model = FileScreenViewModel(scope: .thread(nil), client: PreviewGoatCoreClient(), path: path, line: nil)
            XCTAssertTrue(model.actions.contains(.preview), path)
            XCTAssertTrue(model.actions.contains(.source), path)
        }
        for path in ["image.svg", "photo.png", "movie.mp4", "sound.mp3", "main.swift"] {
            let model = FileScreenViewModel(scope: .thread(nil), client: PreviewGoatCoreClient(), path: path, line: nil)
            XCTAssertFalse(model.actions.contains(.preview), path)
            XCTAssertFalse(model.actions.contains(.source), path)
        }
    }

    /// P6G2-09: word wrap is the appearance preference RN keeps (codeWordBreak, ThreadFilesRouteScreen.tsx:779).
    @MainActor
    func testWordWrapIsTheSharedAppearancePreference() {
        let preferences = SettingsPreferences(storage: MemoryPreferenceStorage())
        let first = FileScreenViewModel(scope: .thread("t1"), client: PreviewGoatCoreClient(), path: "a.swift", line: nil, preferences: preferences)
        XCTAssertFalse(first.wordWrap)
        first.wordWrap = true
        XCTAssertEqual(preferences.document.codeWordBreak, true)
        let reopened = FileScreenViewModel(scope: .thread("t1"), client: PreviewGoatCoreClient(), path: "b.swift", line: nil, preferences: preferences)
        XCTAssertTrue(reopened.wordWrap)
    }

    /// P6G2-06: keyboard Return in New folder (RN NewFolderSheet.tsx:37-58): empty closes, the unchanged start folder asks
    /// for a name after it, a ready name is created.
    @MainActor
    func testNewFolderReturnKey() async {
        let model = FilesBrowserViewModel(context: GoatFilesContext(environmentId: "mac", threadId: "t1"), client: PreviewGoatCoreClient())
        let empty = await model.submitFolderName("   ", startPath: "src/")
        XCTAssertEqual(empty, .close)
        XCTAssertNil(model.folderError)
        let unchanged = await model.submitFolderName("src/", startPath: "src/")
        XCTAssertEqual(unchanged, .stay)
        XCTAssertEqual(model.folderError, "Type the new folder's name after src/.")
        let created = await model.submitFolderName("src/new", startPath: "src/")
        XCTAssertEqual(created, .created)
    }

    /// P6G2-04: a ThreadFile path that is a folder shows the Files browser for that folder, titled Files with the folder
    /// path below, and its files push ThreadFile in the same context (RN ThreadFilesRouteScreen.tsx:906-933).
    @MainActor
    func testFolderOpenedAsAFileRouteKeepsItsContext() {
        let context = GoatFilesContext(environmentId: "mac", threadId: "t1", projectId: "p1", cwd: "/repo", projectName: "goat")
        let model = FileScreenViewModel(scope: .thread("t1"), client: PreviewGoatCoreClient(), path: "apps/mobile-ios", line: nil, context: context)
        let browser = model.directoryBrowser()
        XCTAssertEqual(browser.currentDirectoryPath, "apps/mobile-ios")
        XCTAssertEqual(browser.context, GoatFilesContext(environmentId: "mac", threadId: "t1", projectId: "p1", cwd: "/repo", projectName: "apps/mobile-ios"))
        XCTAssertEqual(browser.scope, FilesScope(environmentId: "mac", threadId: "t1", projectId: "p1", cwd: "/repo"))
    }

    /// RN FileMarkdownPreview omits `preserveSoftBreaks`, so a single newline inside a paragraph reads as a space.
    @MainActor
    func testMarkdownPreviewJoinsSoftBreaksWithASpace() async throws {
        let model = FileScreenViewModel(scope: .thread("t1"), client: PreviewGoatCoreClient(), path: "README.md", line: nil)
        await model.load()
        let paragraphs: [String] = model.markdownBlocks.compactMap { block in
            if case .paragraph(_, let text) = block { return text }
            return nil
        }
        let joined = try XCTUnwrap(paragraphs.first { $0.contains("clients") })
        XCTAssertTrue(joined.contains("clients sharing"), joined)
        XCTAssertFalse(joined.contains("\n"), joined)
    }

    @MainActor
    func testImagePresentationRequiresLoadedImageAndCanClose() {
        let model = FileScreenViewModel(scope: .thread(nil), client: PreviewGoatCoreClient(), path: "a.png", line: nil)
        model.openImage()
        XCTAssertFalse(model.imagePresented)
        model.state = .image(Data([1]))
        model.openImage()
        XCTAssertTrue(model.imagePresented)
        model.closeImage()
        XCTAssertFalse(model.imagePresented)
    }

    @MainActor
    func testFolderCreationBusyBlocksSecondRequestAndErrorDoesNotDismiss() async {
        let model = FilesBrowserViewModel(client: PreviewGoatCoreClient())
        var continuation: CheckedContinuation<Void, any Error>?
        let first = Task { @MainActor in
            await model.createFolder("new") { _ in
                try await withCheckedThrowingContinuation { continuation = $0 }
            }
        }
        while continuation == nil { await Task.yield() }
        XCTAssertTrue(model.isCreatingFolder)
        var secondCalled = false
        let second = await model.createFolder("other") { _ in secondCalled = true }
        XCTAssertFalse(second)
        XCTAssertFalse(secondCalled)
        continuation?.resume(throwing: GoatCoreError.rpcFailure(message: "failed"))
        let created = await first.value
        XCTAssertFalse(created) // The sheet only dismisses after a true result.
        XCTAssertFalse(model.isCreatingFolder)
        XCTAssertEqual(model.folderError, "The folder could not be created.")
    }
    @MainActor
    func testCreateNestedFolderSelectsAndExpandsParents() async {
        let client = PreviewGoatCoreClient()
        let model = FilesBrowserViewModel(threadID: "thread", client: client)
        await model.load()
        await model.loadWriteCapability()
        XCTAssertTrue(model.canWriteFiles)
        let invalid = await model.createFolder("../outside")
        XCTAssertFalse(invalid)
        XCTAssertNotNil(model.folderError)
        let created = await model.createFolder("apps/new-folder/child")
        XCTAssertTrue(created)
        XCTAssertEqual(model.selectedDirectoryPath, "apps/new-folder/child")
        XCTAssertTrue(model.scopedEntries.contains { $0.path == "apps/new-folder/child" })
        let duplicate = await model.createFolder("apps/new-folder/child")
        XCTAssertFalse(duplicate)
        XCTAssertNotNil(model.folderError)
    }

    @MainActor
    func testSearchStartsCollapsedAndClosingClearsQueryAndResults() async {
        let model = FilesBrowserViewModel(client: PreviewGoatCoreClient())
        XCTAssertFalse(model.searchOpen)
        model.toggleSearch()
        XCTAssertTrue(model.searchOpen)
        await model.updateSearchQuery("GoatTokens")
        XCTAssertFalse(model.searchResults.isEmpty)
        model.toggleSearch()
        XCTAssertFalse(model.searchOpen)
        XCTAssertEqual(model.searchQuery, "")
        XCTAssertTrue(model.searchResults.isEmpty)
    }

    @MainActor
    func testPreviewImageAndTreeErrorRecovery() async {
        let client = PreviewGoatCoreClient()
        let image = FileScreenViewModel(scope: .thread("thread"), client: client, path: "assets/goat-icon.png", line: nil)
        await image.load()
        if case .image(let data) = image.state {
            XCTAssertGreaterThan(data.count, 100)
        } else {
            XCTFail("Expected preview image data")
        }
        let tree = FilesBrowserViewModel(client: client)
        client.forcedError = .rpcFailure(message: "offline")
        await tree.load()
        if case .failed(let message) = tree.treeState { XCTAssertTrue(message.contains("offline")) }
        else { XCTFail("Expected a tree error") }
        client.forcedError = nil
        await tree.load()
        XCTAssertFalse(tree.scopedEntries.isEmpty)
    }

    func testNewFolderRulesFollowRN() {
        XCTAssertEqual(NewFolderRules.normalizedPath(" src/./child//leaf "), "src/child/leaf")
        XCTAssertEqual(NewFolderRules.normalizedPath("src\\child"), "src/child")
        XCTAssertEqual(NewFolderRules.nameProblem("/etc"), "The folder has to stay inside this workspace.")
        XCTAssertEqual(NewFolderRules.nameProblem("~/x"), "The folder has to stay inside this workspace.")
        XCTAssertEqual(NewFolderRules.nameProblem("C:/x"), "The folder has to stay inside this workspace.")
        XCTAssertEqual(NewFolderRules.nameProblem("a/../b"), NewFolderRules.invalidName)
        XCTAssertEqual(NewFolderRules.nameProblem("./"), NewFolderRules.invalidName)
        XCTAssertNil(NewFolderRules.nameProblem("src/new"))
        XCTAssertFalse(NewFolderRules.nameReady("src/", startPath: "src/"))
        XCTAssertFalse(NewFolderRules.nameReady("  ", startPath: ""))
        XCTAssertTrue(NewFolderRules.nameReady("src/new", startPath: "src/"))
        XCTAssertTrue(NewFolderRules.nameReady("new", startPath: ""))
    }

    func testNewFolderRefusalMessagesFollowRN() {
        XCTAssertEqual(NewFolderRules.errorMessage(for: GoatFolderRefusal(reason: "already_exists")), "A file or folder with this name already exists.")
        XCTAssertEqual(NewFolderRules.errorMessage(for: GoatFolderRefusal(reason: "not_authorized")), "This connection cannot make folders.")
        XCTAssertEqual(NewFolderRules.errorMessage(for: GoatFolderRefusal(reason: "resolved_path_outside_root")), "The folder has to stay inside this workspace.")
        XCTAssertEqual(NewFolderRules.errorMessage(for: GoatFolderRefusal(reason: "quota", message: "  Disk full. ")), "Disk full.")
        XCTAssertEqual(NewFolderRules.errorMessage(for: GoatFolderRefusal(reason: "quota")), "The folder could not be created.")
        XCTAssertEqual(NewFolderRules.errorMessage(for: GoatCoreError.coreBindingNotAttached(operation: "createDirectory")), "The folder could not be created.")
    }

    @MainActor
    func testActionsFollowModeAndContentState() {
        let model = FileScreenViewModel(scope: .thread(nil), client: PreviewGoatCoreClient(), path: "README.md", line: nil)
        XCTAssertEqual(model.actions, [.preview, .source, .copyPath])
        model.mode = .source
        model.state = .content(GoatFileContent(contents: "hello", truncated: false))
        XCTAssertEqual(model.actions, [.preview, .source, .wordWrap, .selectText, .copyPath, .copyContents])
        model.state = .content(GoatFileContent(contents: "hello", truncated: true))
        XCTAssertEqual(model.actions.last, .copyPreview)
        let image = FileScreenViewModel(scope: .thread(nil), client: PreviewGoatCoreClient(), path: "a.png", line: nil)
        XCTAssertEqual(image.actions, [.copyPath, .refresh])
    }


    /// RN `ThreadFilesRouteScreen.tsx:791-816`: images and videos list the media actions in place of Copy path.
    @MainActor
    func testImagesGetMediaActionsInPlaceOfCopyPath() async throws {
        let image = FileScreenViewModel(scope: FilesScope(environmentId: "mac", threadId: "t1", cwd: "/repo"), client: PreviewGoatCoreClient(), path: "assets/goat-icon.png", line: nil)
        await image.load()
        let media = try XCTUnwrap(image.mediaActions)
        XCTAssertEqual(media.actions.map(\.title), ["Copy full path", "Copy relative path", "Copy image", "Save or share"])
        XCTAssertEqual(media.source.fullPath, "/repo/assets/goat-icon.png")
        XCTAssertEqual(media.source.mimeType, "image/png")
        XCTAssertFalse(image.actions.contains(.copyPath))
        let text = FileScreenViewModel(scope: .thread("t1"), client: PreviewGoatCoreClient(), path: "README.md", line: nil)
        await text.load()
        XCTAssertNil(text.mediaActions)
        XCTAssertTrue(text.actions.contains(.copyPath))
    }

    /// Review P1: RN gates Copy image and Save or share on the filesystem read grant and re-checks it after loading
    /// (`state/mediaActions.ts:34-57,65-84`).
    @MainActor
    func testMediaActionsFollowTheFileReadGrant() async throws {
        let client = TestGoatCoreClient()
        client.fileReadAllowed = false
        let image = FileScreenViewModel(scope: FilesScope(environmentId: "mac", threadId: "t1"), client: client, path: "assets/goat-icon.png", line: nil)
        await image.load()
        let media = try XCTUnwrap(image.mediaActions)
        XCTAssertFalse(media.canReadMedia)
        XCTAssertEqual(media.actions.filter(\.isDisabled).map(\.title), ["Copy image", "Save or share"])

        client.fileReadAllowed = true
        let granted = FileScreenViewModel(scope: FilesScope(environmentId: "mac", threadId: "t1"), client: client, path: "assets/goat-icon.png", line: nil)
        await granted.load()
        XCTAssertEqual(granted.mediaActions?.canReadMedia, true)
        client.fileReadAllowed = false
        await granted.retryPreview()
        XCTAssertEqual(granted.mediaActions?.canReadMedia, false, "each load refreshes the grant")
    }
}

