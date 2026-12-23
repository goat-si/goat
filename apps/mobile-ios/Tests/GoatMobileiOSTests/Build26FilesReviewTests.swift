import CoreGraphics
import ImageIO
import SwiftUI
import UniformTypeIdentifiers
import WebKit
import XCTest
@testable import GoatMobileiOSCore

/// Build 26 lane I1: opening, editing and searching files, and reviewing one commit with colored diffs.
@MainActor
final class Build26FilesReviewTests: XCTestCase {
    private typealias Support = Build22GitWorktreesFilesTests
    private typealias Reply = (ok: Bool, resultJSON: String?, errorCode: String?, error: String?)

    private static let scope = FilesScope(environmentId: "env-1", threadId: "thr-1", cwd: "/work/repo")

    nonisolated private static func json(_ value: [String: Any]) -> String { LiveGoatCoreClientProjections.encodeJSON(value) }

    /// A workspace with one text file that behaves like the host's: every write needs the version it replaces.
    private final class Disk: @unchecked Sendable {
        private let lock = NSLock()
        private var _contents: String?
        private var _revision = 1
        private var _format: [String: Any]
        private var _refusals: [String: String] = [:]
        private var _writes: [[String: Any]] = []
        private var _dropsNextAnswer = false
        private var _beforeWrite: (@Sendable () -> Void)?

        init(_ contents: String?, lineEnding: String = "lf", encoding: String = "utf-8", bom: Bool = false) {
            _contents = contents
            _format = ["encoding": encoding, "bom": bom, "lineEnding": lineEnding]
        }

        var contents: String? { lock.withLock { _contents } }
        var version: String { lock.withLock { "v\(_revision)" } }
        var writes: [[String: Any]] { lock.withLock { _writes } }
        func change(_ contents: String?) { lock.withLock { _contents = contents; _revision += 1 } }
        func refuse(_ method: String, _ reason: String) { lock.withLock { _refusals[method] = reason } }
        func dropNextAnswer() { lock.withLock { _dropsNextAnswer = true } }

        func answer(_ method: String, _ raw: String) -> Reply {
            let params = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
            return lock.withLock {
                if let reason = _refusals[method] { return (false, nil, reason, "Refused: \(reason)") }
                switch method {
                case "workspace_list_entries":
                    let names = ["notes.txt", "index.html", "guide.pdf", "report.xlsx", "README.md"]
                    return (true, Build26FilesReviewTests.json([
                        "workspaceListing": ["entries": names.map { ["path": $0, "name": $0, "kind": "file"] }],
                    ]), nil, nil)
                case "workspace_read_file":
                    guard let contents = _contents else { return (false, nil, "deleted_on_disk", "The file was deleted on disk.") }
                    return (true, Build26FilesReviewTests.json(["workspaceFile": [
                        "relativePath": params["relativePath"] ?? "", "contents": contents, "byteLength": contents.utf8.count,
                        "truncated": false, "version": "v\(_revision)", "textFormat": _format,
                    ] as [String: Any]]), nil, nil)
                case "workspace_write_file":
                    _writes.append(params)
                    if let expected = params["expectedVersion"] as? String {
                        guard _contents != nil else { return (false, nil, "deleted_on_disk", "The file was deleted on disk.") }
                        guard expected == "v\(_revision)" else { return (false, nil, "changed_on_disk", "The file changed on disk.") }
                    }
                    _contents = params["contents"] as? String
                    _revision += 1
                    if _dropsNextAnswer {
                        _dropsNextAnswer = false
                        return (false, nil, nil, "The connection was lost.")
                    }
                    return (true, Build26FilesReviewTests.json([
                        "workspaceFileWritten": ["relativePath": params["relativePath"] ?? "", "version": "v\(_revision)"],
                    ]), nil, nil)
                case "workspace_asset_url":
                    return (true, #"{"assetUrl":{"relativeUrl":"/api/assets/one"}}"#, nil, nil)
                default:
                    return (true, "{}", nil, nil)
                }
            }
        }
    }

    private func open(
        _ path: String, _ disk: Disk, line: Int? = nil, scope: FilesScope? = nil, drafts: FileDraftStore? = nil,
        platform: FileMediaActionsPlatform = .live
    ) async throws -> (model: FileScreenViewModel, bridge: FakeNativeClientBridge) {
        let (client, bridge, _) = try await Support.makeClient()
        bridge.rpcStructuredResponder = { disk.answer($0, $1) }
        bridge.penHttpFetchHandler = { _, _ in
            PenHttpBinaryResponse(status: 200, contentType: "application/octet-stream", data: Data("asset bytes".utf8))
        }
        let model = FileScreenViewModel(
            scope: scope ?? Self.scope, client: await Support.gated(client), path: path, line: line,
            preferences: SettingsPreferences(storage: MemoryPreferenceStorage()), platform: platform, drafts: drafts ?? FileDraftStore()
        )
        await model.load()
        await model.loadWriteAccess()
        return (model, bridge)
    }

    private final class Shared: @unchecked Sendable {
        var url: URL?
        var contents: Data?
    }

    private func sharing(_ shared: Shared) -> FileMediaActionsPlatform {
        FileMediaActionsPlatform(copyText: { _ in }, copyImageData: { _, _ in }, shareFile: { url, _ in
            shared.url = url
            shared.contents = try Data(contentsOf: url)
        })
    }

    // MARK: - D4-NEW-04: a downloaded page is not a web address

    func testADownloadedPageOffersQuickLookAndSharingInsteadOfSafari() async throws {
        let shared = Shared()
        let (model, _) = try await open("index.html", Disk("<p>Hi</p>"), platform: sharing(shared))
        XCTAssertEqual(model.assetURL?.isFileURL, true)
        XCTAssertFalse(model.actions.contains(.openSafari), "Safari cannot open a file of this app")
        XCTAssertTrue(model.actions.contains(.quickLook))
        XCTAssertTrue(model.actions.contains(.share))

        await model.document.share()
        XCTAssertEqual(shared.url?.lastPathComponent, "index.html", "the copy has the file's own name")
        XCTAssertEqual(shared.contents, Data("asset bytes".utf8))
        XCTAssertFalse(FileManager.default.fileExists(atPath: try XCTUnwrap(shared.url).path), "the copy is removed")
        XCTAssertNil(model.document.alert)
    }

    func testAPDFIsSharedAndKeepsOpenPDF() async throws {
        let (model, _) = try await open("guide.pdf", Disk(nil))
        XCTAssertTrue(model.actions.contains(.openPDF))
        XCTAssertTrue(model.actions.contains(.share))
        XCTAssertFalse(model.actions.contains(.openSafari))
        XCTAssertFalse(model.actions.contains(.quickLook), "Open PDF is Quick Look already")
    }

    func testQuickLookShowsACopyAndRemovesItWhenClosed() async throws {
        let (model, _) = try await open("index.html", Disk("<p>Hi</p>"))
        await model.document.quickLook()
        let copy = try XCTUnwrap(model.document.previewURL)
        XCTAssertEqual(copy.lastPathComponent, "index.html")
        XCTAssertTrue(FileManager.default.fileExists(atPath: copy.path))
        model.document.previewURL = nil
        XCTAssertFalse(FileManager.default.fileExists(atPath: copy.path))
    }

    func testAFailedShareSaysWhy() async throws {
        let platform = FileMediaActionsPlatform(copyText: { _ in }, copyImageData: { _, _ in }, shareFile: { _, _ in
            throw FileMediaActionsError.sharingUnavailable
        })
        let (model, _) = try await open("index.html", Disk("<p>Hi</p>"), platform: platform)
        await model.document.share()
        XCTAssertEqual(model.document.alert?.message, FileMediaActionsError.sharingUnavailable.localizedDescription)
        XCTAssertFalse(model.document.isPreparing)
    }

    // MARK: - DV-04: files that are not text

    func testABinaryFileIsDownloadedForQuickLookAndSharing() async throws {
        let disk = Disk("x")
        disk.refuse("workspace_read_file", "binary_file")
        let shared = Shared()
        let (model, bridge) = try await open("report.xlsx", disk, platform: sharing(shared))
        guard case .document(let url) = model.state else { return XCTFail("expected a document, got \(model.state)") }
        XCTAssertTrue(url.isFileURL)
        XCTAssertEqual(bridge.recordedRPCs.filter { $0.method == "workspace_asset_url" }.count, 1)
        XCTAssertEqual(model.actions.filter { [.quickLook, .share].contains($0) }, [.quickLook, .share])
        XCTAssertFalse(model.actions.contains(.edit))
        await model.document.share()
        XCTAssertEqual(shared.url?.lastPathComponent, "report.xlsx")
    }

    func testABinaryFileMissingFromItsFolderListStillOpens() async throws {
        let disk = Disk("x")
        disk.refuse("workspace_read_file", "binary_file")
        let (model, _) = try await open("archive.zip", disk)
        guard case .document = model.state else { return XCTFail("expected a document, got \(model.state)") }
    }

    func testOtherRefusalsStillSayWhy() async throws {
        let disk = Disk("x")
        disk.refuse("workspace_read_file", "sensitive_path_blocked")
        let (model, bridge) = try await open("notes.txt", disk)
        guard case .failed(let message) = model.state else { return XCTFail("expected a failure") }
        XCTAssertTrue(message.contains("sensitive_path_blocked"), message)
        XCTAssertFalse(bridge.recordedRPCs.contains { $0.method == "workspace_asset_url" }, "a guarded file is not asked for another way")
    }

    // MARK: - DV-02: editing

    func testASaveNamesTheVersionAndKeepsTheTextFormat() async throws {
        let disk = Disk("one\r\ntwo\r\n", lineEnding: "crlf", bom: true)
        let (model, _) = try await open("notes.txt", disk)
        XCTAssertTrue(model.actions.contains(.edit))
        model.beginEditing()
        let editor = try XCTUnwrap(model.editor)
        XCTAssertEqual(editor.draft, "one\ntwo\n")
        XCTAssertFalse(editor.isDirty, "line endings alone are no change")
        editor.draft = "one\n둘\n"
        await model.saveEdits()

        let write = try XCTUnwrap(disk.writes.first)
        XCTAssertEqual(disk.writes.count, 1)
        XCTAssertEqual(write["expectedVersion"] as? String, "v1")
        XCTAssertEqual(write["contents"] as? String, "one\n둘\n")
        XCTAssertEqual(write["threadId"] as? String, "thr-1")
        XCTAssertEqual(write["cwd"] as? String, "/work/repo")
        let format = try XCTUnwrap(write["textFormat"] as? [String: Any])
        XCTAssertEqual(format["lineEnding"] as? String, "crlf")
        XCTAssertEqual(format["bom"] as? Bool, true)
        XCTAssertNil(model.editor, "a saved file is no longer being edited")
        XCTAssertEqual(model.sourceLines, ["one", "둘", ""])

        // The next save starts from the version this one made.
        model.beginEditing()
        model.editor?.draft = "three"
        await model.saveEdits()
        XCTAssertEqual(disk.writes.last?["expectedVersion"] as? String, "v2")
        XCTAssertEqual(disk.contents, "three")
    }

    func testAChangedFileIsNotOverwrittenUntilThePersonSaysSo() async throws {
        let disk = Disk("mine")
        let (model, _) = try await open("notes.txt", disk)
        model.beginEditing()
        model.editor?.draft = "my edit"
        disk.change("theirs")
        await model.saveEdits()
        XCTAssertEqual(disk.contents, "theirs")
        XCTAssertEqual(model.editor?.conflict, .changed)
        XCTAssertEqual(model.editor?.draft, "my edit", "the draft stays")

        await model.overwriteFile()
        XCTAssertEqual(disk.contents, "my edit")
        XCTAssertEqual(disk.writes.last?["expectedVersion"] as? String, "v2", "even an overwrite names what it replaces")
        XCTAssertNil(model.editor)
    }

    func testReloadingAfterAConflictShowsTheComputersText() async throws {
        let disk = Disk("mine")
        let (model, _) = try await open("notes.txt", disk)
        model.beginEditing()
        model.editor?.draft = "my edit"
        disk.change("theirs")
        await model.saveEdits()
        await model.reloadDiscardingEdits()
        XCTAssertNil(model.editor)
        XCTAssertEqual(model.sourceLines, ["theirs"])
        XCTAssertEqual(disk.contents, "theirs")
    }

    func testADeletedFileCanBeSavedAgain() async throws {
        let disk = Disk("mine")
        let (model, _) = try await open("notes.txt", disk)
        model.beginEditing()
        model.editor?.draft = "my edit"
        disk.change(nil)
        await model.saveEdits()
        XCTAssertEqual(model.editor?.conflict, .deleted)
        XCTAssertNil(disk.contents)
        await model.overwriteFile()
        XCTAssertEqual(disk.contents, "my edit")
        XCTAssertNil(disk.writes.last?["expectedVersion"])
        XCTAssertNil(model.editor)
    }

    /// Between "deleted" and the person's answer someone made the file again. Nobody agreed to replace that one.
    func testAFileMadeAgainAfterItsDeletionIsANewConflict() async throws {
        let disk = Disk("mine")
        let (model, _) = try await open("notes.txt", disk)
        model.beginEditing()
        model.editor?.draft = "my edit"
        disk.change(nil)
        await model.saveEdits()
        disk.change("made again")
        await model.overwriteFile()
        XCTAssertEqual(disk.contents, "made again")
        XCTAssertEqual(model.editor?.conflict, .changed)
        // An unrelated refusal is no sign that the file is gone.
        disk.change(nil)
        await model.saveEdits()
        XCTAssertEqual(model.editor?.conflict, .deleted)
        let writes = disk.writes.count
        disk.refuse("workspace_read_file", "permission_denied")
        await model.overwriteFile()
        XCTAssertEqual(disk.writes.count, writes, "nothing is written blindly")
        XCTAssertNotNil(model.editor?.errorMessage)
    }

    func testASaveWhoseAnswerWasLostIsNotAConflict() async throws {
        let disk = Disk("mine")
        let (model, _) = try await open("notes.txt", disk)
        model.beginEditing()
        model.editor?.draft = "my edit"
        disk.dropNextAnswer()
        await model.saveEdits()
        XCTAssertNotNil(model.editor?.errorMessage)
        XCTAssertNil(model.editor?.conflict)
        await model.saveEdits()
        XCTAssertNil(model.editor, "the text on disk is the text that was sent")
        XCTAssertEqual(disk.contents, "my edit")
    }

    func testEditIsOfferedOnlyWhereASaveCanWork() async throws {
        func canEdit(_ disk: Disk, scope: FilesScope? = nil, path: String = "notes.txt") async throws -> Bool {
            try await open(path, disk, scope: scope).model.canEdit
        }
        let plain = try await canEdit(Disk("a\n"))
        XCTAssertTrue(plain)
        let mixed = try await canEdit(Disk("a\r\nb\n", lineEnding: "mixed"))
        XCTAssertFalse(mixed, "the host refuses mixed line endings")
        let unsupported = try await canEdit(Disk("a", encoding: "unsupported"))
        XCTAssertFalse(unsupported)
        let project = try await canEdit(Disk("a"), scope: FilesScope(environmentId: "env-1", cwd: "/work/repo"))
        XCTAssertFalse(project, "a save needs the thread that names the folder")
        let (model, _) = try await open("notes.txt", Disk("a"))
        model.canWriteFiles = false
        XCTAssertFalse(model.canEdit, "this phone may not write")
    }

    func testUnsavedTextSurvivesItsScreen() async throws {
        let (disk, drafts) = (Disk("mine"), FileDraftStore())
        let (first, _) = try await open("notes.txt", disk, drafts: drafts)
        first.beginEditing()
        first.editor?.draft = "not saved yet"
        first.screenDisappeared()
        let (second, _) = try await open("notes.txt", disk, drafts: drafts)
        XCTAssertEqual(second.editor?.draft, "not saved yet")
        second.discardEdits()
        let (third, _) = try await open("notes.txt", disk, drafts: drafts)
        XCTAssertNil(third.editor)
        third.beginEditing()
        third.screenDisappeared()
        XCTAssertNil(drafts.editor(scope: Self.scope, path: "notes.txt", client: nil), "nothing was typed, so nothing is kept")
    }

    /// The person leaves while a save is on its way and comes back before it ends. Both screens hold the same editor.
    func testASaveThatEndsOnAnOldScreenDoesNotForgetTheNewScreensText() async throws {
        let (disk, drafts) = (Disk("mine"), FileDraftStore())
        let (old, _) = try await open("notes.txt", disk, drafts: drafts)
        old.beginEditing()
        old.editor?.draft = "first"
        let (new, _) = try await open("notes.txt", disk, drafts: drafts)
        XCTAssertTrue(new.editor === old.editor)
        await old.saveEdits()
        XCTAssertNil(old.editor)

        new.editor?.draft = "second"
        new.screenDisappeared()
        let (again, _) = try await open("notes.txt", disk, drafts: drafts)
        XCTAssertEqual(again.editor?.draft, "second")
        await again.saveEdits()
        XCTAssertEqual(disk.contents, "second", "the editor knows the version the first save made")
    }

    func testAScreenShowsWhatAnotherOneSaved() async throws {
        let (disk, drafts) = (Disk("mine"), FileDraftStore())
        let (old, _) = try await open("notes.txt", disk, drafts: drafts)
        old.beginEditing()
        old.editor?.draft = "first"
        let (new, _) = try await open("notes.txt", disk, drafts: drafts)
        await old.saveEdits()
        new.followEditor()
        XCTAssertNil(new.editor)
        XCTAssertEqual(new.sourceLines, ["first"])
        XCTAssertEqual(new.loadedFile?.version, disk.version)
    }

    func testDiscardedTextStaysDiscardedOnEveryScreen() async throws {
        let (disk, drafts) = (Disk("mine"), FileDraftStore())
        let (first, _) = try await open("notes.txt", disk, drafts: drafts)
        first.beginEditing()
        first.editor?.draft = "typed"
        let (second, _) = try await open("notes.txt", disk, drafts: drafts)
        let editor = first.editor
        first.discardEdits()
        editor?.draft = "typed 한"
        XCTAssertNil(drafts.editor(scope: Self.scope, path: "notes.txt", client: nil), "a closing text view reports its last change")
        second.followEditor()
        XCTAssertNil(second.editor)
        XCTAssertEqual(second.sourceLines, ["mine"])
    }

    /// Two windows on one file: both opened it before either started to edit.
    func testTwoWindowsThatEditOneFileShareTheText() async throws {
        let (disk, drafts) = (Disk("mine"), FileDraftStore())
        let (first, _) = try await open("notes.txt", disk, drafts: drafts)
        let (second, _) = try await open("notes.txt", disk, drafts: drafts)
        first.beginEditing()
        second.beginEditing()
        XCTAssertTrue(first.editor === second.editor)

        disk.change("newer")
        let (third, _) = try await open("notes.txt", disk, drafts: FileDraftStore())
        XCTAssertEqual(third.sourceLines, ["newer"])
        await second.load()
        second.editor = nil
        second.beginEditing()
        XCTAssertEqual(second.editor?.draft, "newer", "an untouched editor of an older text is not taken over")
        first.followEditor()
        XCTAssertNil(first.editor)
    }

    func testAKeptDraftOfAPageIsSavedAsText() async throws {
        let (disk, drafts) = (Disk("<p>Hi</p>"), FileDraftStore())
        let (first, _) = try await open("index.html", disk, drafts: drafts)
        first.mode = .source
        await first.load()
        first.beginEditing()
        first.editor?.draft = "<p>Ho</p>"
        first.screenDisappeared()
        let (second, _) = try await open("index.html", disk, drafts: drafts)
        await second.saveEdits()
        XCTAssertNil(second.editor)
        XCTAssertEqual(second.mode, .source, "the preview mode would draw the page's source as Markdown")
        XCTAssertEqual(second.sourceLines, ["<p>Ho</p>"])
    }

    func testMarksLandOnTheirCharacters() {
        var text = AttributedString("하나 two 셋 two")
        text.markCharacters([10..<13, 3..<6, 12..<40], background: .red)
        let marked = text.runs.filter { $0.backgroundColor != nil }.map { String(text[$0.range].characters) }
        XCTAssertEqual(marked, ["two", "wo"])
        XCTAssertEqual(String(text.characters), "하나 two 셋 two")
    }

    /// Links in chat name files by their full path.
    func testAFileOpenedByItsFullPathCanBeEdited() async throws {
        let disk = Disk("mine")
        let (model, _) = try await open("/work/repo/src/notes.txt", disk)
        XCTAssertTrue(model.canEdit)
        model.beginEditing()
        model.editor?.draft = "edited"
        await model.saveEdits()
        XCTAssertEqual(disk.writes.last?["relativePath"] as? String, "src/notes.txt", "the host takes only paths inside the workspace")
        XCTAssertEqual(disk.contents, "edited")
        for outside in ["/etc/hosts", "/work/repository/notes.txt", "/work/repo/../x.txt", "~/notes.txt"] {
            let (other, _) = try await open(outside, Disk("a"))
            XCTAssertFalse(other.canEdit, outside)
        }
    }

    // MARK: - DV-03: search in contents

    func testContentsSearchAsksTheHostAndKeepsTheLine() async throws {
        let (client, bridge, _) = try await Support.makeClient()
        bridge.rpcStructuredResponder = { method, _ in
            guard method == "workspace_search_contents" else { return (true, "{}", nil, nil) }
            return (true, Self.json(["workspaceSearchContents": ["truncated": true, "matches": [[
                "path": "src/main.rs", "lineNumber": 42, "lineContent": "\tlet total = 1;", "matchRanges": [["start": 5, "end": 10]],
            ] as [String: Any]]] as [String: Any]]), nil, nil)
        }
        let browser = FilesBrowserViewModel(scope: Self.scope, client: await Support.gated(client))
        browser.searchMode = .contents
        await browser.updateSearchQuery(" total ")
        let input = try XCTUnwrap(try Support.params(bridge, method: "workspace_search_contents")["input"] as? [String: Any])
        XCTAssertEqual(input["query"] as? String, "total")
        XCTAssertEqual(input["cwd"] as? String, "/work/repo")
        XCTAssertFalse(bridge.recordedRPCs.contains { $0.method == "workspace_search_entries" }, "names are not searched")
        let match = try XCTUnwrap(browser.contentSearch.matches.first)
        XCTAssertEqual(match.lineNumber, 42)
        XCTAssertTrue(browser.contentSearch.truncated)
        let line = FilesContentMatchLine(match)
        XCTAssertEqual(line.text, "let total = 1;", "the indent is left out")
        XCTAssertEqual(line.ranges, [4..<9])

        browser.clearSearchResults()
        XCTAssertTrue(browser.contentSearch.matches.isEmpty)
    }

    func testAContentsSearchThatFailsSaysSo() async throws {
        let (client, bridge, _) = try await Support.makeClient()
        bridge.rpcStructuredResponder = { _, _ in (false, nil, nil, "Search is not available.") }
        let browser = FilesBrowserViewModel(scope: Self.scope, client: await Support.gated(client))
        browser.searchMode = .contents
        await browser.executeSearch(for: "x")
        XCTAssertEqual(browser.contentSearch.errorMessage?.contains("Search is not available."), true)
        XCTAssertFalse(browser.contentSearch.isSearching)
        let asked = bridge.recordedRPCs.count
        await browser.executeSearch(for: String(repeating: "x", count: 257))
        XCTAssertEqual(bridge.recordedRPCs.count, asked, "the host refuses such a query")
        XCTAssertNotNil(browser.contentSearch.errorMessage)
    }

    func testAMatchFarIntoALongLineIsBroughtIntoView() {
        let content = String(repeating: "가", count: 5_000) + "needle" + String(repeating: "b", count: 5_000)
        let line = FilesContentMatchLine(WorkspaceContentSearchMatch(
            path: "a.min.js", lineNumber: 1, lineContent: content, matchRanges: [WorkspaceContentMatchRange(start: 5_000, end: 5_006)]
        ))
        XCTAssertLessThan(line.text.count, 300)
        let characters = Array(line.text)
        XCTAssertEqual(line.ranges.map { String(characters[$0]) }, ["needle"])
    }

    func testAMatchOpensAsTextAtItsLine() async throws {
        for path in ["README.md", "index.html", "icon.svg", "data.csv", "main.rs"] {
            let file = FilePresentation(path: path, line: 7)
            XCTAssertEqual(file.mode, .source, path)
            XCTAssertEqual(file.line, 7, path)
        }
        XCTAssertEqual(FilePresentation(path: "photo.png", line: 7).mode, .preview)
        XCTAssertEqual(FilePresentation(path: "guide.pdf", line: 7).mode, .preview)
        let (model, _) = try await open("README.md", Disk("a\nb\nc"), line: 2)
        guard case .content = model.state else { return XCTFail("the text is shown") }
        XCTAssertEqual(model.presentation.line, 2)
    }

    // MARK: - DV-12: find, go to line, Git marks

    func testFindStepsThroughMatches() async throws {
        let (model, _) = try await open("notes.txt", Disk("Alpha beta\nnone\nBETA beta"))
        model.beginFind()
        let find = try XCTUnwrap(model.find)
        find.query = "beta"
        await find.search()
        XCTAssertEqual(find.matches, [
            FileFindMatch(line: 1, range: 6..<10), FileFindMatch(line: 3, range: 0..<4), FileFindMatch(line: 3, range: 5..<9),
        ])
        XCTAssertEqual(find.current?.line, 1)
        find.step(-1)
        XCTAssertEqual(find.current, FileFindMatch(line: 3, range: 5..<9), "stepping back from the first goes to the last")
        find.step(1)
        XCTAssertEqual(find.current?.line, 1)
        find.query = ""
        await find.search()
        XCTAssertTrue(find.matches.isEmpty)
        XCTAssertEqual(FileFindModel.matches(of: "a", in: [String(repeating: "a", count: 5_000)]).count, FileFindModel.maxMatches)
    }

    func testGoToLineStaysInsideTheFileAndScrollsEveryTime() async throws {
        let (model, _) = try await open("notes.txt", Disk("a\nb\nc"))
        model.goToLine(99)
        XCTAssertEqual(model.presentation.line, 3)
        let asked = model.scrollRequest
        model.goToLine(3)
        XCTAssertEqual(model.scrollRequest, asked + 1)
        model.goToLine(0)
        XCTAssertEqual(model.presentation.line, 1)
        let (page, _) = try await open("index.html", Disk("<p>\n</p>"))
        page.mode = .source
        await page.load()
        page.goToLine(2)
        XCTAssertEqual(page.mode, .source, "a page stays in its source")
    }

    func testTheTreeShowsGitMarks() async throws {
        let (client, bridge, _) = try await Support.makeClient()
        bridge.rpcStructuredResponder = { method, _ in
            guard method == "workspace_git_status" else { return (true, Support.listing(["a.txt"]), nil, nil) }
            return (true, Self.json(["workspaceGitStatus": ["truncated": false, "entries": [
                ["path": "src/deep/main.rs", "status": "modified"], ["path": "new.txt", "status": "untracked"],
                ["path": "fresh/", "status": "untracked"], ["path": "old.txt", "status": "strange"],
            ]] as [String: Any]]), nil, nil)
        }
        let browser = FilesBrowserViewModel(scope: Self.scope, client: await Support.gated(client))
        await browser.load()
        XCTAssertGreaterThan(browser.gitStatusRequest, 0, "a listed folder asks for its marks")
        await browser.loadGitStatus()
        func mark(_ path: String, _ kind: FileEntryKind = .file) -> FilesGitMark? {
            browser.gitStatus.mark(for: FileTreeEntryItem(path: path, name: path, kind: kind, depth: 0))
        }
        XCTAssertEqual(mark("src/deep/main.rs"), .modified)
        XCTAssertEqual(mark("src", .directory), .containsChanges)
        XCTAssertEqual(mark("src/deep", .directory), .containsChanges)
        XCTAssertEqual(mark("new.txt"), .untracked)
        XCTAssertEqual(mark("fresh", .directory), .untracked)
        XCTAssertEqual(mark("fresh/inside.txt"), .untracked)
        XCTAssertNil(mark("freshly.txt"))
        XCTAssertNil(mark("old.txt"), "a status this app does not know has no mark")
        XCTAssertNil(mark("clean.txt"))
    }

    // MARK: - I-20, I-21: links in previews

    func testMarkdownLinksStartFromTheirOwnFolder() {
        func resolve(_ link: String, _ file: String = "docs/guide/README.md", root: String? = "/work/repo") -> String? {
            FileLinkPath.resolve(link, inFile: file, workspaceRoot: root)
        }
        XCTAssertEqual(resolve("setup.md"), "docs/guide/setup.md")
        XCTAssertEqual(resolve("./img/a.png"), "docs/guide/img/a.png")
        XCTAssertEqual(resolve("../../src/main.rs"), "src/main.rs")
        XCTAssertEqual(resolve("a.md", "README.md"), "a.md")
        XCTAssertEqual(resolve("/work/repo/src/main.rs"), "src/main.rs", "an absolute path inside the workspace")
        XCTAssertEqual(resolve("/etc/hosts"), "/etc/hosts")
        XCTAssertEqual(resolve("../other/a.md", "README.md"), "/work/other/a.md")
        XCTAssertNil(resolve("../a.md", "README.md", root: nil), "the folder above an unknown one is unknown")
        XCTAssertEqual(resolve("b.md", "/tmp/notes/a.md", root: nil), "/tmp/notes/b.md")
        XCTAssertNil(resolve("~/../x"))
        XCTAssertEqual(FileLinkPath.folder(ofFile: "docs/a.md", workspaceRoot: "/work/repo/"), "/work/repo/docs")
    }

    func testAPreviewKnowsWhereItsLinksGo() async throws {
        let context = GoatFilesContext(environmentId: "env-1", threadId: "thr-1", projectId: "proj-1", cwd: "/work/repo")
        let (client, bridge, _) = try await Support.makeClient()
        let disk = Disk("[Setup](setup.md#L4)")
        bridge.rpcStructuredResponder = { disk.answer($0, $1) }
        bridge.penHttpFetchHandler = { _, _ in PenHttpBinaryResponse(status: 200, contentType: "image/svg+xml", data: Data("<svg/>".utf8)) }
        let model = FileScreenViewModel(
            scope: FilesScope(environmentId: "env-1", threadId: "thr-1", projectId: "proj-1", cwd: "/work/repo"),
            client: await Support.gated(client), path: "docs/README.md", line: nil, context: context,
            preferences: SettingsPreferences(storage: MemoryPreferenceStorage()), drafts: FileDraftStore()
        )
        XCTAssertEqual(model.fileRoute(link: "setup.md", line: 4), .threadFile(context, path: "docs/setup.md", line: 4))
        let load = try XCTUnwrap(model.linkedMediaLoader)
        _ = try await load("img/logo.svg")
        XCTAssertEqual(try Support.params(bridge, method: "workspace_asset_url")["relativePath"] as? String, "docs/img/logo.svg")

        let pull = try XCTUnwrap(URL(string: "https://github.com/goat-si/goat/pull/7086"))
        guard case .pullRequest(let environment, let project, let repository, let number, _, let thread, _) = model.appRoute(web: pull) else {
            return XCTFail("a pull request opens in the app")
        }
        XCTAssertEqual([environment, project, repository, thread], ["env-1", "proj-1", "goat-si/goat", "thr-1"])
        XCTAssertEqual(number, 7086)
        XCTAssertNil(model.appRoute(web: try XCTUnwrap(URL(string: "https://github.com/goat-si/goat/issues/1"))), "there is no issue screen")
        XCTAssertNil(model.appRoute(web: try XCTUnwrap(URL(string: "https://example.com/a/b/pull/x"))))
    }

    func testAThreadsFilesLearnTheirFolderAndProject() async throws {
        let (client, bridge, socketID) = try await Support.makeClient()
        await Support.emitCard(bridge, client: client, socketID: socketID, threadID: "thr-1", root: "/work/repo")
        let model = FileScreenViewModel(
            scope: FilesScope(environmentId: "env-1", threadId: "thr-1"), client: await Support.gated(client), path: "docs/a.md", line: nil,
            preferences: SettingsPreferences(storage: MemoryPreferenceStorage()), drafts: FileDraftStore()
        )
        await model.resolveLinkContext()
        XCTAssertEqual(model.place, GoatWorkspacePlace(folder: "/work/repo", projectID: "proj-1"))
        XCTAssertEqual(model.markdownFolder, "/work/repo/docs")
    }

    /// Every live page is a downloaded file, and none of its web links worked.
    func testATappedWebLinkLeavesADownloadedPage() throws {
        let page = FileManager.default.temporaryDirectory.appendingPathComponent("b26-\(UUID().uuidString).html")
        try Data("<p>".utf8).write(to: page)
        defer { try? FileManager.default.removeItem(at: page) }
        let link = "https://github.com/goat-si/goat/pull/7086"
        func decide(_ target: String, top: Bool = true, tap: Bool = true) -> FileNavigationDecision {
            FileNavigationPolicy.evaluate(target, initial: page.absoluteString, isTopFrame: top, isTap: tap)
        }
        XCTAssertEqual(decide(link), .openExternal)
        XCTAssertEqual(decide(link, tap: false), .block, "a script cannot open anything")
        XCTAssertEqual(decide(link, top: false), .block)
        XCTAssertEqual(decide("http://example.com"), .block)
        XCTAssertEqual(decide("file:///etc/hosts"), .block)
        XCTAssertEqual(decide("goat2://settings"), .block)
        XCTAssertEqual(decide(page.absoluteString), .allow)
    }

    /// A downloaded page may click its own links. Only a touch lets it leave.
    func testAPageCannotOpenALinkByItself() async throws {
        let page = FileManager.default.temporaryDirectory.appendingPathComponent("b26-click-\(UUID().uuidString).html")
        try Data("<a id='a' href='https://outside.example/a' style='position:fixed;inset:0'>a</a><script>window.ready = true; document.getElementById('a').click()</script>".utf8)
            .write(to: page)
        defer { try? FileManager.default.removeItem(at: page) }
        var opened: [URL] = []
        let preview = FileWebView(url: page, fixtureHTML: nil, progress: .constant(0), error: .constant(nil), linkedPDF: .constant(nil),
                                  openURL: OpenURLAction { opened.append($0); return .handled })
        let coordinator = preview.makeCoordinator()
        let webView = preview.makeWebView(coordinator: coordinator)
        defer { FileWebView.dismantle(webView, coordinator: coordinator) }
        await waitUntilPolled("the page ran its script") { (try? await webView.evaluateJavaScript("window.ready === true")) as? Bool == true }
        _ = try await webView.evaluateJavaScript("document.getElementById('a').click()")
        // The answer to a later question arrives after the click was decided.
        _ = try await webView.evaluateJavaScript("1")
        await Task.yield()
        XCTAssertEqual(opened, [], "no one touched the page")
        #if canImport(AppKit)
        // The link fills the page, so a click anywhere in it is a click on the link.
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 200, height: 200), styleMask: .borderless, backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        webView.frame = NSRect(x: 0, y: 0, width: 200, height: 200)
        window.contentView = webView
        defer { window.close() }
        await waitUntilPolled("the link has its size") {
            (try? await webView.evaluateJavaScript("document.getElementById('a').getBoundingClientRect().width")) as? Double == 200
        }
        for type in [NSEvent.EventType.leftMouseDown, .leftMouseUp] {
            let event = try XCTUnwrap(NSEvent.mouseEvent(
                with: type, location: NSPoint(x: 100, y: 100), modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime,
                windowNumber: window.windowNumber, context: nil, eventNumber: 1, clickCount: 1, pressure: 1
            ))
            type == .leftMouseDown ? webView.mouseDown(with: event) : webView.mouseUp(with: event)
        }
        await waitUntilPolled("the touch opened the link") { !opened.isEmpty }
        XCTAssertEqual(opened.map(\.absoluteString), ["https://outside.example/a"])
        _ = try await webView.evaluateJavaScript("document.getElementById('a').click()")
        _ = try await webView.evaluateJavaScript("1")
        await Task.yield()
        XCTAssertEqual(opened.count, 1, "one touch opens one link")
        #endif
    }

    // MARK: - DV-10: comments on lines

    func testChosenLinesBecomeACommentAsWebWritesIt() async throws {
        let (model, _) = try await open("notes.txt", Disk("one\ntwo\nthree\nfour"))
        model.extendLineSelection(to: 2)
        XCTAssertNil(model.lineSelection, "a tap alone chooses nothing")
        model.startLineSelection(3)
        model.extendLineSelection(to: 2)
        XCTAssertEqual(model.lineSelection, 2...3)
        let store = ThreadReviewCommentSelectionStore()
        XCTAssertTrue(model.prepareLineComment(store: store))
        XCTAssertNil(model.lineSelection)
        let target = try XCTUnwrap(store.activeTarget)
        let markup = ReviewCommentFormatter.formatCommentContext(target: target, comment: " Why? ")
        XCTAssertTrue(markup.contains("```txt\ntwo\nthree\n```"), markup)
        let comment = try XCTUnwrap(ReviewCommentMarkup.parse(markup).first)
        XCTAssertEqual(comment.sectionID, "file:notes.txt")
        XCTAssertEqual(comment.sectionTitle, "File comment")
        XCTAssertEqual(comment.rangeLabel, "L2 to L3")
        XCTAssertEqual(comment.startIndex, 1)
        XCTAssertEqual(comment.endIndex, 2)
        XCTAssertEqual(comment.text, "Why?")

        let (project, _) = try await open("notes.txt", Disk("one"), scope: FilesScope(environmentId: "env-1", cwd: "/work/repo"))
        project.startLineSelection(1)
        XCTAssertNil(project.lineSelection, "without a thread there is no draft to comment in")
    }

    // MARK: - RP-08: one commit

    nonisolated private static let shaA = String(repeating: "a", count: 40)
    nonisolated private static let shaB = String(repeating: "b", count: 40)

    nonisolated private static func commitHost(_ method: String, _ raw: String) -> Reply {
        let params = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        if method == "vcs_commits" {
            return (true, json(["threadId": "thr-1", "list": ["truncated": false, "commits": [
                ["sha": shaA, "subject": "Fix the parser", "author": "Jun", "committedAt": "2026-12-23T00:00:00Z", "parents": [shaB]],
                ["sha": shaB, "subject": "", "author": "Jun", "committedAt": "2026-12-22T00:00:00Z", "parents": []],
                ["sha": "short", "subject": "Broken", "author": "", "committedAt": "", "parents": []],
            ] as [[String: Any]]] as [String: Any]]), nil, nil)
        }
        if method == "vcs_diff", params["scope"] as? String == "commit" {
            guard let sha = params["commitSha"] as? String else { return (false, nil, "bad_frame", "commit scope requires commitSha") }
            return (true, json(["diff": [
                "scope": "commit", "state": "ready", "from": "parent-of-\(sha.prefix(1))", "to": sha,
                "files": [["path": "\(sha.prefix(1)).txt", "additions": 1, "deletions": 1]],
            ] as [String: Any]]), nil, nil)
        }
        return Build23ReviewBoardPrTests.host()(method, raw)
    }

    func testOneCommitCanBeReviewed() async throws {
        let (client, bridge, _) = try await Support.makeClient()
        bridge.rpcStructuredResponder = { Self.commitHost($0, $1) }
        let model = Support.makeReviewModel(client: await Support.gated(client))
        await model.load()
        XCTAssertEqual(model.commits.map(\.sha), [Self.shaA, Self.shaB], "only full object IDs can be asked for")
        XCTAssertEqual(model.selectedSection?.id, "git:branch-range", "the default stays")

        model.selectCommit(model.commits[0])
        await waitUntilPolled("commit diff read") { model.selectedSection?.diff != nil }
        XCTAssertEqual(model.headerTitle, "Fix the parser")
        XCTAssertEqual(model.visibleFiles.map(\.path), ["a.txt"])
        let asked = try XCTUnwrap(bridge.recordedRPCs.last { $0.method == "vcs_diff" && $0.paramsJSON.contains("commitSha") })
        let params = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(asked.paramsJSON))
        XCTAssertEqual(params["scope"] as? String, "commit")
        XCTAssertEqual(params["commitSha"] as? String, Self.shaA)
        XCTAssertEqual(params["ignoreWhitespace"] as? Bool, false)
        XCTAssertEqual(model.sectionMenu.branchChanges?.id, "git:branch-range", "the commit does not take the branch's place")
        XCTAssertTrue(model.hunkRequests(for: model.visibleFiles[0]).isEmpty, "a commit has nothing to stage")

        await model.refresh()
        XCTAssertEqual(model.selectedSection?.commitSHA, Self.shaA, "a refresh keeps the commit open")
        XCTAssertEqual(model.visibleFiles.map(\.path), ["a.txt"])

        model.selectCommit(model.commits[1])
        await waitUntilPolled("second commit read") { model.visibleFiles.map(\.path) == ["b.txt"] }
        XCTAssertEqual(model.headerTitle, "bbbbbbb", "a commit without a subject is named by its SHA")
        XCTAssertEqual(model.sections.filter(\.isCommit).count, 1)
    }

    func testACommitOpenedEarlierIsReadAndNamedAgain() async throws {
        let (client, bridge, _) = try await Support.makeClient()
        bridge.rpcStructuredResponder = { Self.commitHost($0, $1) }
        let model = Support.makeReviewModel(client: await Support.gated(client))
        model.reviewSelection.select(sectionID: "commit:\(Self.shaA)", for: Support.thread)
        await model.load()
        XCTAssertEqual(model.visibleFiles.map(\.path), ["a.txt"])
        XCTAssertEqual(model.headerTitle, "Fix the parser")
    }

    func testACommitThatIsGoneSaysSoAndLeavesTheRestAlone() async throws {
        let (client, bridge, _) = try await Support.makeClient()
        bridge.rpcStructuredResponder = { method, raw in
            if method == "vcs_diff", raw.contains("commitSha") { return (false, nil, "commit_not_found", "This commit is not on the branch.") }
            if method == "vcs_commits" { return (false, nil, nil, "git failed") }
            return Self.commitHost(method, raw)
        }
        let model = Support.makeReviewModel(client: await Support.gated(client))
        model.reviewSelection.select(sectionID: "commit:\(Self.shaA)", for: Support.thread)
        await model.load()
        XCTAssertFalse(model.isSelectedSectionLoading)
        XCTAssertEqual(model.selectedSectionProblem?.contains("not on the branch"), true)
        XCTAssertNotNil(model.commitsErrorMessage)
        XCTAssertNil(model.errorMessage)
        model.selectSection("git:branch-range")
        XCTAssertEqual(model.visibleFiles.map(\.path), ["branch.txt"])
    }

    // MARK: - D4-NEW-20: colors in the diff

    private func rows(_ changes: [(ReviewChangeKind, String)]) -> [ReviewRenderableLineRow] {
        changes.enumerated().map {
            ReviewRenderableLineRow(id: "\($0.offset)", change: $0.element.0, oldLineNumber: $0.offset, newLineNumber: $0.offset, content: $0.element.1)
        }
    }

    func testChangedWordsAreMarkedOnBothLines() throws {
        let lines = rows([
            (.context, "func run() {"), (.delete, "    let count = 1"), (.delete, "    return"), (.add, "    let total = 1"),
            (.context, "}"), (.add, "// only added"),
        ])
        let highlight = ReviewDiffHighlight(path: "a.swift", lines: lines)
        XCTAssertEqual(highlight.changedWords[1], [8..<13], "count")
        XCTAssertEqual(highlight.changedWords[3], [8..<13], "total")
        XCTAssertNil(highlight.changedWords[2], "a removed line without a partner is only removed")
        XCTAssertNil(highlight.changedWords[5])
        XCTAssertNil(ReviewDiffHighlight.changedWords(old: "alpha beta", new: "completely different text"), "a rewritten line is not marked")
        XCTAssertNil(ReviewDiffHighlight.changedWords(old: String(repeating: "a ", count: 5_000), new: "a"), "data is not compared")
        XCTAssertEqual(ReviewDiffHighlight.changedWords(old: "값 = 하나", new: "값 = 둘")?.new, [4..<5])
    }

    func testDiffLinesHaveSyntaxColors() throws {
        let lines = rows([
            (.context, "/* first"), (.delete, "let old = 1"), (.add, "still a comment */"), (.add, "let new = \"text\""), (.context, ""),
        ])
        let highlight = ReviewDiffHighlight(path: "a.swift", lines: lines)
        XCTAssertEqual(highlight.tokens[2]?.map(\.kind), [.comment], "the new side is read on its own")
        XCTAssertEqual(highlight.tokens[3]?.first, SourceSyntaxToken(text: "let", kind: .keyword))
        XCTAssertEqual(highlight.tokens[3]?.last?.kind, .string)
        for (index, line) in lines.enumerated() {
            XCTAssertEqual((highlight.tokens[index] ?? []).map(\.text).joined(), line.content, "no text is lost")
        }
        let palette = GoatColorPalette.light
        let text = highlight.text(for: lines[3], at: 3, palette: palette, isDark: false)
        XCTAssertGreaterThan(Set(text.runs.compactMap(\.foregroundColor)).count, 1)
        let words = ReviewDiffHighlight(path: "a.txt", lines: rows([(.delete, "one two"), (.add, "one six")]))
        let marked = words.text(for: rows([(.add, "one six")])[0], at: 1, palette: palette, isDark: false)
        let run = try XCTUnwrap(marked.runs.first { $0.backgroundColor != nil })
        XCTAssertEqual(String(marked[run.range].characters), "six")
    }

    func testAStrayCarriageReturnDoesNotShiftColors() {
        let lines = rows([(.add, "let a = 1\rlet b = 2"), (.add, "let c = 3")])
        XCTAssertTrue(ReviewDiffHighlight(path: "a.swift", lines: lines).tokens.isEmpty)
    }

    func testFinishedColorsAreKept() async throws {
        let cache = ReviewDiffHighlightCache()
        let file = ReviewRenderableFile(id: "f", path: "a.swift", additions: 1, deletions: 0, rows: rows([(.add, "let a = 1")]).map(ReviewRenderableRow.line))
        XCTAssertNil(cache.cached(file))
        let made = await cache.highlight(file)
        XCTAssertNotNil(made)
        XCTAssertEqual(cache.cached(file), made)
    }

    // MARK: - NQ-05: large images on a review comment

    /// Noise does not compress, so 2,200 pixels a side is over 10 MB as a PNG.
    private func noise(side: Int) throws -> Data {
        var state: UInt32 = 7
        let bytes = (0..<(side * side * 4)).map { _ -> UInt8 in
            state = state &* 1_664_525 &+ 1_013_904_223
            return UInt8(truncatingIfNeeded: state >> 24)
        }
        let provider = try XCTUnwrap(CGDataProvider(data: Data(bytes) as CFData))
        let image = try XCTUnwrap(CGImage(
            width: side, height: side, bitsPerComponent: 8, bitsPerPixel: 32, bytesPerRow: side * 4, space: CGColorSpaceCreateDeviceRGB(),
            bitmapInfo: CGBitmapInfo(rawValue: CGImageAlphaInfo.noneSkipLast.rawValue), provider: provider, decode: nil,
            shouldInterpolate: false, intent: .defaultIntent
        ))
        let data = NSMutableData()
        let destination = try XCTUnwrap(CGImageDestinationCreateWithData(data, UTType.png.identifier as CFString, 1, nil))
        CGImageDestinationAddImage(destination, image, nil)
        XCTAssertTrue(CGImageDestinationFinalize(destination))
        return data as Data
    }

    func testALargeImageOnACommentIsMadeSmaller() async throws {
        let model = ThreadReviewCommentViewModel(thread: Support.thread, client: PreviewGoatCoreClient())
        let large = try noise(side: 2_200)
        XCTAssertGreaterThan(large.count, ThreadReviewCommentViewModel.maxImageBytes)
        model.commentText = "Look"
        let line = rows([(.add, "x")])
        let target = ReviewCommentTarget(sectionId: "s", sectionTitle: "S", filePath: "a", lines: line, startIndex: 0, endIndex: 0)
        model.addImages([ThreadReviewCommentImageAttachment(filename: "photo-1.png", mimeType: "image/png", data: large)])
        model.addImages([ThreadReviewCommentImageAttachment(filename: "small.png", mimeType: "image/png", data: Data([1]))])
        XCTAssertTrue(model.isPreparingImages)
        XCTAssertFalse(model.canSubmit(target: target), "a comment never leaves without its image")
        let early = await model.submit(target: target)
        XCTAssertFalse(early)
        await waitUntilPolled("images ready", timeout: .seconds(30)) { !model.isPreparingImages }
        XCTAssertNil(model.errorMessage)
        XCTAssertEqual(model.attachments.map(\.filename), ["photo-1.jpg", "small.png"], "in the order they were picked")
        XCTAssertEqual(model.attachments.first?.mimeType, "image/jpeg")
        XCTAssertLessThanOrEqual(try XCTUnwrap(model.attachments.first).byteCount, ThreadReviewCommentViewModel.maxImageBytes)
        XCTAssertTrue(model.canSubmit(target: target))
    }

    func testAnImageThatCannotBeMadeSmallerIsRefusedByName() async throws {
        let model = ThreadReviewCommentViewModel(thread: Support.thread, client: PreviewGoatCoreClient())
        model.addImages([ThreadReviewCommentImageAttachment(
            filename: "broken.png", mimeType: "image/png", data: Data(count: ThreadReviewCommentViewModel.maxImageBytes + 1)
        )])
        await waitUntilPolled("image refused") { !model.isPreparingImages }
        XCTAssertTrue(model.attachments.isEmpty)
        XCTAssertEqual(model.errorMessage?.contains("broken.png"), true)
        XCTAssertEqual(model.errorMessage?.contains("10 MB"), true)
    }

    // MARK: - Text

    func testEveryNewTextIsInTheCatalog() throws {
        let root = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
        let data = try Data(contentsOf: root.appendingPathComponent("Resources/Localizable.xcstrings"))
        let catalog = try XCTUnwrap((JSONSerialization.jsonObject(with: data) as? [String: Any])?["strings"] as? [String: Any])
        let call = try NSRegularExpression(pattern: #"FilesL10n\.text\(\s*"((?:[^"\\]|\\.)*)""#)
        let value = try NSRegularExpression(pattern: #"\\\([^)]*\)"#)
        var checked = 0
        for folder in ["Files", "Diff"] {
            let directory = root.appendingPathComponent("Sources/Features/DevTools/\(folder)")
            for file in try FileManager.default.contentsOfDirectory(at: directory, includingPropertiesForKeys: nil) {
                let code = try String(contentsOf: file, encoding: .utf8)
                for match in call.matches(in: code, range: NSRange(code.startIndex..., in: code)) {
                    var text = String(code[try XCTUnwrap(Range(match.range(at: 1), in: code))])
                    var count = 0
                    while let found = value.firstMatch(in: text, range: NSRange(text.startIndex..., in: text)), let range = Range(found.range, in: text) {
                        count += 1
                        text.replaceSubrange(range, with: "%\(count)$@")
                    }
                    XCTAssertNotNil(catalog["source:" + text], "\(file.lastPathComponent): \(text)")
                    checked += 1
                }
            }
        }
        XCTAssertGreaterThan(checked, 45)
    }
}
