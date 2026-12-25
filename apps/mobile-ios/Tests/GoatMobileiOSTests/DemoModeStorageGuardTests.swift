import Foundation
import XCTest
@testable import GoatMobileiOSCore

final class DemoModeStorageGuardTests: XCTestCase {
    private var support: URL!
    private var suite: String!
    private var defaults: UserDefaults!

    override func setUpWithError() throws {
        suite = "demo-mode-guard-\(UUID().uuidString)"
        defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        support = FileManager.default.temporaryDirectory.appendingPathComponent(suite, isDirectory: true)
        try FileManager.default.createDirectory(at: support, withIntermediateDirectories: true)
    }

    override func tearDownWithError() throws {
        defaults.removePersistentDomain(forName: suite)
        try? FileManager.default.removeItem(at: support)
    }

    private func makeGuard() -> DemoModeStorageGuard { DemoModeStorageGuard(defaults: defaults, domain: suite, support: support) }

    private func write(_ text: String, to path: String) throws {
        let url = support.appendingPathComponent(path)
        try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        try Data(text.utf8).write(to: url)
    }

    private func read(_ path: String) -> String? {
        try? String(contentsOf: support.appendingPathComponent(path), encoding: .utf8)
    }

    func testEndRemovesWhatTheDemoAddedAndRestoresWhatItChanged() throws {
        defaults.set("dark", forKey: "goat.theme")
        defaults.set(["real"], forKey: "goat.pins")
        try write("real draft", to: "composer-drafts/drafts.json")
        try write("cache", to: "goat-conversation-cache/shell.json")

        try makeGuard().begin()
        defaults.set("light", forKey: "goat.theme")
        defaults.removeObject(forKey: "goat.pins")
        defaults.set(["demo"], forKey: "goat.demo-only")
        try write("demo draft", to: "composer-drafts/drafts.json")
        try write("demo", to: "composer-drafts/attachments/a.txt")
        try write("demo", to: "goat-bot-outbox/m.json")
        try write("demo", to: "goat-work-locally.json")
        try write("cache, newer", to: "goat-conversation-cache/shell.json")
        try makeGuard().end()

        XCTAssertEqual(defaults.string(forKey: "goat.theme"), "dark")
        XCTAssertEqual(defaults.stringArray(forKey: "goat.pins"), ["real"])
        XCTAssertNil(defaults.object(forKey: "goat.demo-only"))
        XCTAssertEqual(read("composer-drafts/drafts.json"), "real draft")
        XCTAssertNil(read("composer-drafts/attachments/a.txt"))
        XCTAssertEqual(try FileManager.default.contentsOfDirectory(atPath: support.path).sorted(), ["composer-drafts", "goat-conversation-cache"])
        XCTAssertEqual(read("goat-conversation-cache/shell.json"), "cache, newer", "the real client's own cache is not touched")
    }

    /// A demo that the system ended leaves its session, and the next launch undoes it.
    func testANewGuardUndoesASessionThatWasLeftOpen() throws {
        try makeGuard().begin()
        defaults.set("demo", forKey: "goat.demo-only")
        try write("demo", to: "new-task-drafts/drafts.json")

        let nextLaunch = makeGuard()
        XCTAssertTrue(nextLaunch.hasOpenSession)
        try nextLaunch.end()
        XCTAssertFalse(nextLaunch.hasOpenSession)
        XCTAssertNil(defaults.object(forKey: "goat.demo-only"))
        XCTAssertNil(read("new-task-drafts/drafts.json"))
    }

    /// The first copy is the state to go back to, so no second demo may start on it or replace it.
    func testAnOpenSessionRefusesASecondBegin() throws {
        defaults.set("real", forKey: "goat.value")
        try makeGuard().begin()
        defaults.set("demo", forKey: "goat.value")
        XCTAssertThrowsError(try makeGuard().begin())
        try makeGuard().end()
        XCTAssertEqual(defaults.string(forKey: "goat.value"), "real")
    }

    /// The restore stopped halfway: the next try keeps what was already put back and finishes the rest.
    func testARestoreThatStoppedHalfwayCanBeRepeated() throws {
        try write("real draft", to: "composer-drafts/drafts.json")
        try write("real task", to: "new-task-drafts/drafts.json")
        let storage = makeGuard()
        try storage.begin()
        try write("demo task", to: "new-task-drafts/drafts.json")
        // What the first step of the restore leaves behind.
        let drafts = support.appendingPathComponent("composer-drafts"), copy = storage.session.appendingPathComponent("files/composer-drafts")
        try FileManager.default.removeItem(at: drafts)
        try FileManager.default.moveItem(at: copy, to: drafts)

        try storage.end()
        XCTAssertEqual(read("composer-drafts/drafts.json"), "real draft")
        XCTAssertEqual(read("new-task-drafts/drafts.json"), "real task")
        XCTAssertFalse(storage.hasOpenSession)
    }

    /// The app ended while the copy was made: the demo never started, so nothing may be replaced with half a copy.
    func testAnIncompleteCopyReplacesNothing() throws {
        try write("real draft", to: "composer-drafts/drafts.json")
        try write("", to: "goat-demo-session/files/placeholder")
        let storage = makeGuard()
        XCTAssertFalse(storage.hasOpenSession)
        try storage.end()
        XCTAssertEqual(read("composer-drafts/drafts.json"), "real draft")
        XCTAssertFalse(FileManager.default.fileExists(atPath: storage.session.path))
    }
}

final class DemoModeTextTests: XCTestCase {
    func testEveryTextExistsInEveryLanguage() {
        for text in DemoModeText.allCases {
            XCTAssertEqual(Set(text.translations.keys), Set(DemoModeText.languages), text.rawValue)
            XCTAssertTrue(text.translations.values.allSatisfy { !$0.isEmpty }, text.rawValue)
        }
    }

    func testRegionsFindTheirLanguage() {
        XCTAssertEqual(DemoModeText.explore.string(Locale(identifier: "ko_KR")), "데모 둘러보기")
        XCTAssertEqual(DemoModeText.explore.string(Locale(identifier: "pt_PT")), "Explorar a demonstração")
        XCTAssertEqual(DemoModeText.explore.string(Locale(identifier: "zh-Hant_TW")), "浏览演示")
        XCTAssertEqual(DemoModeText.explore.string(Locale(identifier: "it_IT")), "Explore demo")
    }
}
