import XCTest
@testable import GoatMobileiOSCore

/// Build 28 (audit P0-2, P2-4): keys in the unsaved text of a file never reach the disk, and a comment on a file of keys hides them.
@MainActor
final class Build28FileSecretsTests: XCTestCase {
    private let folder = FileManager.default.temporaryDirectory.appendingPathComponent("file-secrets-\(UUID().uuidString)", isDirectory: true)
    private let scope = FilesScope(environmentId: "env-1", threadId: "thr-1", cwd: "/work/repo")
    /// Built from parts, so no scanner takes this source for a real key.
    private let key = "sk-" + "proj-" + String(repeating: "Ab3dEf6hIj9k", count: 5)

    override func tearDown() async throws { try? FileManager.default.removeItem(at: folder) }

    private struct NoComputer: GoatWorkspaceFilesClientProtocol {
        struct Unused: Error {}
        func workspacePlace(scope: FilesScope) async -> GoatWorkspacePlace { GoatWorkspacePlace() }
        func readTextFile(scope: FilesScope, path: String) async throws -> GoatEditableFile { throw Unused() }
        func saveTextFile(scope: FilesScope, path: String, contents: String, expectedVersion: String?, textFormat: WorkspaceFileTextFormat?) async throws -> String? { throw Unused() }
        func searchFileContents(scope: FilesScope, query: String, limit: Int) async throws -> WorkspaceSearchContentsSnapshot { throw Unused() }
        func workspaceGitStatus(scope: FilesScope) async throws -> WorkspaceGitStatusSnapshot { throw Unused() }
    }

    private func editor(_ path: String, _ original: String = "A=1", in store: FileDraftStore) -> FileEditModel {
        FileEditModel(
            scope: scope, path: path, file: GoatEditableFile(contents: original, version: "v1", textFormat: nil),
            client: NoComputer(), drafts: store, draftKey: .init(scope: scope, path: path)
        )
    }

    private var filesOnDisk: [URL] {
        let all = FileManager.default.enumerator(at: folder, includingPropertiesForKeys: [.isRegularFileKey])?.allObjects as? [URL] ?? []
        return all.filter { (try? $0.resourceValues(forKeys: [.isRegularFileKey]).isRegularFile) == true }
    }
    private var textOnDisk: String { filesOnDisk.compactMap { try? String(contentsOf: $0, encoding: .utf8) }.joined() }

    /// What Build 27 left: the same record, written without a question.
    private func leave(_ path: String, original: String = "A=1", draft: String) throws {
        let store = FileDraftStore()
        let editor = editor(path, original, in: store)
        editor.draft = draft
        let computer = folder.appendingPathComponent("computer", isDirectory: true)
        try FileManager.default.createDirectory(at: computer, withIntermediateDirectories: true)
        try JSONEncoder().encode(FileDraftRecord(editor)).write(to: computer.appendingPathComponent(UUID().uuidString + ".json"))
    }

    func testAKeyInAnUnsavedFileStaysOffTheDisk() {
        XCTAssertTrue(ComposerSecretScanner.containsSecret(key), "control: the scanner knows this shape")
        for (path, original, draft) in [
            (".env", "A=1", "A=2"), ("notes.txt", "A=1", "use \(key)"), ("notes.txt", "use \(key)", "use the vault"),
        ] {
            let store = FileDraftStore(folder: folder), editor = editor(path, original, in: store)
            editor.draft = draft
            store.flush()
            XCTAssertEqual(filesOnDisk, [], "\(path): \(draft.prefix(5))")
            XCTAssertTrue(store.editor(scope: scope, path: path, client: nil) === editor, "it is kept while the app runs")
            XCTAssertEqual(editor.draft, draft)
        }
    }

    func testAKeyTypedLaterTakesTheOldTextOffTheDisk() {
        let store = FileDraftStore(folder: folder), editor = editor("notes.txt", in: store)
        editor.draft = "A=2"
        store.flush()
        XCTAssertEqual(filesOnDisk.count, 1, "control: ordinary text is stored")
        editor.draft = "A=\(key)"
        store.flush()
        XCTAssertEqual(filesOnDisk, [])
        editor.draft = "A=3"
        store.flush()
        XCTAssertEqual(filesOnDisk.count, 1, "without the key it is ordinary text again")
        XCTAssertFalse(textOnDisk.contains(key))
    }

    func testTheNextLaunchDeletesTheKeysBuild27Left() throws {
        try leave(".env", draft: "PASSWORD=hunter2")
        try leave("notes.txt", draft: "use \(key)")
        try leave("old.txt", original: key, draft: "gone")
        try leave("readme.md", draft: "ordinary text")
        try Data("{ \(key)".utf8).write(to: folder.appendingPathComponent("computer/half-written.json"))
        XCTAssertEqual(filesOnDisk.count, 5)
        // Nobody opens a file. Starting is enough.
        let store = FileDraftStore(folder: folder)
        store.flush()
        XCTAssertEqual(filesOnDisk.count, 1)
        XCTAssertTrue(textOnDisk.contains("ordinary text"))
        XCTAssertFalse(textOnDisk.contains(key) || textOnDisk.contains("hunter2"))
    }

    func testNoBackupTakesTheFolder() throws {
        try leave("readme.md", draft: "ordinary text")
        func isLeftOut() throws -> Bool? {
            var fresh = URL(fileURLWithPath: folder.path, isDirectory: true)
            fresh.removeAllCachedResourceValues()
            return try fresh.resourceValues(forKeys: [.isExcludedFromBackupKey]).isExcludedFromBackup
        }
        XCTAssertEqual(try isLeftOut(), false, "control: as Build 27 left it")
        FileDraftStore(folder: folder).flush()
        XCTAssertEqual(try isLeftOut(), true, "a folder that is there already")
        try FileManager.default.removeItem(at: folder)
        let store = FileDraftStore(folder: folder), editor = editor("notes.txt", in: store)
        editor.draft = "A=2"
        store.flush()
        XCTAssertEqual(try isLeftOut(), true, "a new folder")
    }

    // MARK: Comments on lines

    private func comment(_ path: String, _ lines: [String]) throws -> [String] {
        try XCTUnwrap(FileLineComment.target(path: path, lines: lines, selection: 1...lines.count)).selectedLines.map(\.content)
    }

    func testACommentOnAFileOfKeysHidesTheValues() throws {
        XCTAssertEqual(
            try comment("app/.env.local", ["# where the data is", "DB_PASSWORD=hunter2", "export TOKEN = a=b", "", "# OLD=hunter1", "loose words", "EMPTY="]),
            ["# where the data is", "DB_PASSWORD=••••", "export TOKEN =••••", "", "# OLD=••••", "••••", "EMPTY=••••"]
        )
        let body = "MIIEvQIBADANBgkqhkiG9w0BAQEFAASC"
        XCTAssertEqual(try comment("certs/server.key", ["-----BEGIN KEY-----", body, "Ab3dEf6h==", "-----END KEY-----"]), Array(repeating: "••••", count: 4))
        XCTAssertEqual(try comment(".env", ["CERT=\"first", "Ab3dEf6h==", "Ab3dEf6hZ="]), ["CERT=••••", "••••", "••••"], "the lines of a longer value")
        XCTAssertEqual(try comment("C:\\app\\.pgpass", ["db:5432:app:me:pa=ss"]), ["••••"], "the password starts before the sign")
    }

    /// The last line of a long value can end in "=", and must not pass for a name. The person may choose that line alone.
    func testTheEndOfALongKeyIsNoName() throws {
        let body = String(key.suffix(48))
        for padding in ["", "=", "=="] {
            let last = body.dropLast(padding.count) + padding
            let onOneLine = "  \"private_key\": \"-----BEGIN PRIVATE KEY-----\\n\(body)\\n\(last)\\n-----END PRIVATE KEY-----\\n\","
            let files: [(String, [String])] = [
                ("credentials", ["{", onOneLine, "  \"type\": \"service_account\"", "}"]),
                (".env", ["GOOGLE='{", onOneLine, "}'", "PORT=1"]),
                (".env", ["KEY=\"-----BEGIN PRIVATE KEY-----", body, "\(last)", "-----END PRIVATE KEY-----\"", "PORT=1"]),
                (".env", ["DATA=\"\(body)", "\(last)\"", "PORT=1"]), (".env", ["DATA='\(body)", "\(last)',", "PORT=1"]),
            ]
            for (path, lines) in files {
                for number in 1...lines.count {
                    let shown = try XCTUnwrap(FileLineComment.target(path: path, lines: lines, selection: number...number)?.selectedLines.first?.content)
                    XCTAssertFalse(shown.contains(body.prefix(12)), "\(path), line \(number), padding \(padding): \(shown.count) characters")
                }
            }
        }
        XCTAssertEqual(
            try comment(".npmrc", ["//registry.example.invalid/:_authToken=abc", "@team:registry=https://x", "always-auth = true"]),
            ["//registry.example.invalid/:_authToken=••••", "@team:registry=••••", "always-auth =••••"]
        )
        XCTAssertEqual(try comment(".aws/credentials", ["[default]", "aws_secret_access_key = abc"]), ["••••", "aws_secret_access_key =••••"])
    }

    func testACommentOnAnyFileHidesAKnownKey() throws {
        XCTAssertEqual(try comment("main.swift", ["let a = 1", "send(\"\(key)\")"]), ["let a = 1", "send(\"••••\")"])
        XCTAssertEqual(try comment("main.swift", ["let password = readLine()", "a = b"]), ["let password = readLine()", "a = b"])
        let block = ["-----BEGIN PRIVATE KEY-----"] + Array(repeating: String(key.suffix(48)), count: 3) + ["-----END PRIVATE KEY-----"]
        let shown = try comment("notes.md", ["before"] + block + ["after"])
        XCTAssertEqual(shown.count, 7, "every line keeps its number")
        XCTAssertEqual([shown.first, shown.last], ["before", "after"])
        XCTAssertFalse(shown.joined().contains(key.suffix(48)))
        let middle = try XCTUnwrap(FileLineComment.target(path: "notes.md", lines: ["before"] + block, selection: 3...3))
        XCTAssertEqual(middle.selectedLines.map(\.content), ["••••"], "one line of the block says nothing about it")
    }

    func testFilesOfKeysAreKnownByName() {
        for path in [".env", "a/.env.production", ".ENV", ".netrc", ".npmrc", ".pgpass", "home/.ssh/id_ed25519", ".aws/credentials", "a.pem", "b.KEY", "c.p12", "d.pfx", "e.jks", "f.keystore", "w\\.env"] {
            XCTAssertTrue(FileSecrets.isSecretFile(path), path)
        }
        for path in ["env", "environment.ts", "keyboard.swift", "credentials.md", "id_card.png", "a.keys", "my.env"] {
            XCTAssertFalse(FileSecrets.isSecretFile(path), path)
        }
    }
}
