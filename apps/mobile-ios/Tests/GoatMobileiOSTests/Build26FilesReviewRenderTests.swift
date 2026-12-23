import SwiftUI
import XCTest
@testable import GoatMobileiOSCore
#if canImport(UIKit)
import UIKit

/// The editor on the phone is a UIKit view, so only a simulator runs it.
@MainActor
final class Build26FileEditorTests: XCTestCase {
    private struct Client: GoatWorkspaceFilesClientProtocol {
        func workspacePlace(scope: FilesScope) async -> GoatWorkspacePlace { GoatWorkspacePlace() }
        func readTextFile(scope: FilesScope, path: String) async throws -> GoatEditableFile { throw CancellationError() }
        func saveTextFile(
            scope: FilesScope, path: String, contents: String, expectedVersion: String?, textFormat: WorkspaceFileTextFormat?
        ) async throws -> String? { throw GoatFileRefusal(reason: "changed_on_disk", message: "Changed") }
        func searchFileContents(scope: FilesScope, query: String, limit: Int) async throws -> WorkspaceSearchContentsSnapshot { throw CancellationError() }
        func workspaceGitStatus(scope: FilesScope) async throws -> WorkspaceGitStatusSnapshot { throw CancellationError() }
    }

    private func textView(in view: UIView) -> UITextView? {
        (view as? UITextView) ?? view.subviews.lazy.compactMap { self.textView(in: $0) }.first
    }

    func testTheEditorKeepsCodeAsItIsTyped() async throws {
        let editor = FileEditModel(
            scope: FilesScope(environmentId: "e", threadId: "t"), path: "a.swift",
            file: GoatEditableFile(contents: "let a = 1\n", version: "v1", textFormat: WorkspaceFileTextFormat()), client: Client(),
            drafts: FileDraftStore(), draftKey: FileDraftStore.Key(scope: FilesScope(environmentId: "e", threadId: "t"), path: "a.swift")
        )
        let controller = UIHostingController(rootView: FileEditView(
            editor: editor, fontSize: 13, locale: Locale(identifier: "en"), onOverwrite: {}, onReload: {}
        ))
        let window = UIWindow(frame: CGRect(x: 0, y: 0, width: 393, height: 852))
        window.rootViewController = controller
        window.makeKeyAndVisible()
        defer { window.isHidden = true }
        await waitUntilPolled("the editor is on screen") {
            controller.view.layoutIfNeeded()
            return self.textView(in: controller.view)?.text == "let a = 1\n"
        }
        let view = try XCTUnwrap(textView(in: controller.view))
        XCTAssertEqual(view.smartQuotesType, .no)
        XCTAssertEqual(view.smartDashesType, .no)
        XCTAssertEqual(view.autocorrectionType, .no)
        XCTAssertEqual(view.autocapitalizationType, .none)
        XCTAssertTrue(view.becomeFirstResponder())
        view.selectedRange = NSRange(location: 0, length: 0)
        view.insertText("// \"x\" -- y\n")
        XCTAssertEqual(editor.draft, "// \"x\" -- y\nlet a = 1\n")

        // A redraw while a syllable is being composed leaves the composition alone.
        view.setMarkedText("하", selectedRange: NSRange(location: 1, length: 0))
        XCTAssertNotNil(view.markedTextRange)
        _ = await editor.save()
        await waitUntilPolled("the conflict is shown") {
            controller.view.layoutIfNeeded()
            return editor.conflict == .changed && !editor.isSaving
        }
        XCTAssertTrue(view.text.contains("하"))
        view.unmarkText()
        view.insertText("나")
        XCTAssertTrue(editor.draft.contains("하나"), editor.draft)
    }
}
#elseif canImport(AppKit)
import AppKit

/// Draws the views of Build 26 lane I1. Set GOAT_SNAPSHOT_DIR to keep the pictures.
@MainActor
final class Build26FilesReviewRenderTests: XCTestCase {
    private typealias Support = Build22GitWorktreesFilesTests

    private static let themes: [(name: String, palette: GoatColorPalette, scheme: ColorScheme)] = [
        ("light", .light, .light), ("dark", .dark, .dark),
    ]

    private func draw(
        _ view: some View, _ name: String, theme: (name: String, palette: GoatColorPalette, scheme: ColorScheme), height: CGFloat = 620,
        until isReady: (NSBitmapImageRep) -> Bool
    ) async throws -> NSBitmapImageRep {
        let host = NSHostingView(rootView: view
            .frame(width: 393, height: height, alignment: .top)
            .background(theme.palette.sheet.color)
            .environment(\.goatPalette, theme.palette)
            .environment(\.colorScheme, theme.scheme))
        host.appearance = NSAppearance(named: theme.scheme == .dark ? .darkAqua : .aqua)
        host.frame = CGRect(x: 0, y: 0, width: 393, height: height)
        let window = NSWindow(contentRect: host.frame, styleMask: .borderless, backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.contentView = host
        defer { window.contentView = nil }
        var bitmap = try XCTUnwrap(host.bitmapImageRepForCachingDisplay(in: host.bounds))
        await waitUntilPolled("\(name) \(theme.name) is drawn") {
            host.layoutSubtreeIfNeeded()
            guard let next = host.bitmapImageRepForCachingDisplay(in: host.bounds) else { return false }
            bitmap = next
            host.cacheDisplay(in: host.bounds, to: bitmap)
            return isReady(bitmap)
        }
        if let directory = ProcessInfo.processInfo.environment["GOAT_SNAPSHOT_DIR"], !directory.isEmpty {
            let url = URL(fileURLWithPath: directory, isDirectory: true)
            try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
            try XCTUnwrap(bitmap.representation(using: .png, properties: [:])).write(to: url.appendingPathComponent("\(name)-\(theme.name).png"))
        }
        return bitmap
    }

    private func pixels(of color: Color, in bitmap: NSBitmapImageRep) throws -> Int {
        let wanted = try XCTUnwrap(NSColor(color).usingColorSpace(.sRGB))
        var count = 0
        for y in 0..<bitmap.pixelsHigh {
            for x in 0..<bitmap.pixelsWide {
                guard let pixel = bitmap.colorAt(x: x, y: y)?.usingColorSpace(.sRGB) else { continue }
                let distance = abs(pixel.redComponent - wanted.redComponent) + abs(pixel.greenComponent - wanted.greenComponent)
                    + abs(pixel.blueComponent - wanted.blueComponent)
                // Thin text is mostly blended with its background and seldom reaches its full color.
                if distance < 0.3 { count += 1 }
            }
        }
        return count
    }

    // DIFF-BEGIN
    /// D4-NEW-20: the diff itself shows the colors, not only the model that holds them.
    func testTheReviewDrawsSyntaxColors() async throws {
        let patch = """
        diff --git a/run.swift b/run.swift
        --- a/run.swift
        +++ b/run.swift
        @@ -1,6 +1,6 @@
         import Foundation
         func run(limit: Int) -> Int {
        -    let count = limit + 1
        +    let total = limit + 2
             // Adds everything up.
        -    return count
        +    return total * "text".count
         }

        """
        let (client, bridge, _) = try await Support.makeClient()
        bridge.rpcStructuredResponder = { method, _ in
            switch method {
            case "git_status": (true, #"{"gitStatus":{"isRepo":true,"refName":"feat/x"}}"#, nil, nil)
            case "vcs_diff":
                (true, #"{"diff":{"scope":"branch","state":"ready","from":"A","to":"B","files":[{"path":"run.swift","additions":2,"deletions":2}]}}"#, nil, nil)
            case "vcs_patch": (true, LiveGoatCoreClientProjections.encodeJSON(["patch": ["patch": patch, "truncated": false]]), nil, nil)
            default: (true, "{}", nil, nil)
            }
        }
        let model = Support.makeReviewModel(client: await Support.gated(client))
        await model.load()
        XCTAssertEqual(model.visibleFiles.map(\.path), ["run.swift"])
        for theme in Self.themes {
            let isDark = theme.scheme == .dark
            // The color of type names appears nowhere else in the review.
            let type = SourceCodeSyntaxHighlighter.color(for: .type, palette: theme.palette, isDark: isDark)
            let bitmap = try await draw(
                ThreadReviewDiffContent(viewModel: model, files: model.visibleFiles, onOpenCommentSheet: {}), "review-diff", theme: theme, height: 420
            ) { ((try? self.pixels(of: type, in: $0)) ?? 0) > 20 }
            XCTAssertGreaterThan(try pixels(of: type, in: bitmap), 20, "type names have their color in \(theme.name)")
        }
    }
    // DIFF-END

    func testTheFileViewsDraw() async throws {
        let (client, bridge, _) = try await Support.makeClient()
        let source = """
        import Foundation

        /// Adds two numbers.
        func add(_ first: Int, _ second: Int) -> Int {
            let total = first + second
            return total
        }
        """
        bridge.rpcStructuredResponder = { method, raw in
            switch method {
            case "workspace_list_entries": return (true, Support.listing(["report.xlsx", "add.swift", "new.txt", "README.md"]), nil, nil)
            case "workspace_read_file" where raw.contains("report.xlsx"): return (false, nil, "binary_file", "Binary")
            case "workspace_read_file":
                return (true, LiveGoatCoreClientProjections.encodeJSON(["workspaceFile": [
                    "contents": source, "truncated": false, "version": "v1", "textFormat": ["encoding": "utf-8", "bom": false, "lineEnding": "lf"],
                ] as [String: Any]]), nil, nil)
            case "workspace_write_file": return (false, nil, "changed_on_disk", "The file changed on disk.")
            case "workspace_asset_url": return (true, #"{"assetUrl":{"relativeUrl":"/api/assets/one"}}"#, nil, nil)
            case "workspace_git_status":
                return (true, #"{"workspaceGitStatus":{"entries":[{"path":"add.swift","status":"modified"},{"path":"new.txt","status":"untracked"}],"truncated":false}}"#, nil, nil)
            case "workspace_search_contents":
                return (true, #"{"workspaceSearchContents":{"matches":[{"path":"add.swift","lineNumber":5,"lineContent":"    let total = first + second","matchRanges":[{"start":8,"end":13}]},{"path":"add.swift","lineNumber":6,"lineContent":"    return total","matchRanges":[{"start":11,"end":16}]},{"path":"README.md","lineNumber":12,"lineContent":"The total is printed.","matchRanges":[{"start":4,"end":9}]}],"truncated":true}}"#, nil, nil)
            default: return (true, "{}", nil, nil)
            }
        }
        bridge.penHttpFetchHandler = { _, _ in PenHttpBinaryResponse(status: 200, contentType: "", data: Data([0])) }
        let gated = await Support.gated(client)
        let scope = FilesScope(environmentId: "env-1", threadId: "thr-1", cwd: "/work/repo")
        func file(_ path: String) async -> FileScreenViewModel {
            let model = FileScreenViewModel(
                scope: scope, client: gated, path: path, line: nil, preferences: SettingsPreferences(storage: MemoryPreferenceStorage()),
                drafts: FileDraftStore()
            )
            await model.load()
            await model.loadWriteAccess()
            return model
        }
        let binary = await file("report.xlsx")
        let found = await file("add.swift")
        found.beginFind()
        found.find?.query = "total"
        await found.find?.search()
        let chosen = await file("add.swift")
        chosen.startLineSelection(4)
        chosen.extendLineSelection(to: 6)
        let edited = await file("add.swift")
        edited.beginEditing()
        edited.editor?.draft += "// mine"
        await edited.saveEdits()
        XCTAssertEqual(edited.editor?.conflict, .changed)
        let tree = FilesBrowserViewModel(scope: scope, client: gated)
        await tree.load()
        await tree.loadGitStatus()
        let search = FilesBrowserViewModel(scope: scope, client: gated)
        search.searchMode = .contents
        await search.updateSearchQuery("total")

        for theme in Self.themes {
            for (name, view) in [
                ("file-binary", AnyView(FileScreen(viewModel: binary))), ("file-find", AnyView(FileScreen(viewModel: found))),
                ("file-comment", AnyView(FileScreen(viewModel: chosen))), ("file-conflict", AnyView(FileScreen(viewModel: edited))),
                ("files-tree", AnyView(FilesTreeContent(viewModel: tree, highlightedPath: nil, onOpenFile: { _ in }, onOpenMatch: { _, _ in }))),
                ("files-contents", AnyView(FilesTreeContent(viewModel: search, highlightedPath: nil, onOpenFile: { _ in }, onOpenMatch: { _, _ in }))),
            ] {
                _ = try await draw(view, name, theme: theme) {
                    ((try? self.pixels(of: theme.palette.foreground.color, in: $0)) ?? 0) > 40
                }
            }
        }
    }
}
#endif
