import XCTest
@testable import GoatMobileiOSCore

/// One word for one thing in Korean, as on the web: 기기 is a computer, 모바일 기기 a phone or simulator, 새 대화 a chat a person
/// starts. 스레드 stays the word for a thread that exists, and for one that a scheduled task starts.
final class KoreanOneWordTests: XCTestCase {
    private static let app = URL(fileURLWithPath: #filePath)
        .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
    private static let newThreadTexts: Set<String> = [
        "실행마다 새 스레드", "실행할 때마다 새 스레드를 시작해요.", // a scheduled task starts these
        "새 스레드 그룹", // a new group for threads that exist
    ]
    private let ko = Locale(identifier: "ko")

    private func catalogTexts() throws -> [String] {
        func values(_ node: Any) -> [String] {
            guard let node = node as? [String: Any] else { return [] }
            return node.flatMap { key, value in key == "value" ? [value as? String].compactMap { $0 } : values(value) }
        }
        return try ["Resources", "Extensions/NotificationService"].flatMap { folder -> [String] in
            let data = try Data(contentsOf: Self.app.appendingPathComponent("\(folder)/Localizable.xcstrings"))
            let catalog = try XCTUnwrap(JSONSerialization.jsonObject(with: data) as? [String: Any])
            let strings = try XCTUnwrap(catalog["strings"] as? [String: [String: Any]])
            return strings.values.flatMap { entry in values((entry["localizations"] as? [String: Any])?["ko"] ?? [:]) }
        }
    }

    /// The Korean string literals of the Swift files. Comments do not count.
    private func swiftTexts() throws -> [String] {
        let literal = try NSRegularExpression(pattern: #""(?:[^"\\]|\\.)*[가-힣](?:[^"\\]|\\.)*""#)
        return try ["Sources", "Extensions"].flatMap { folder -> [String] in
            let files = FileManager.default.enumerator(at: Self.app.appendingPathComponent(folder), includingPropertiesForKeys: nil)
            return try (files?.allObjects as? [URL] ?? [])
                .filter { $0.pathExtension == "swift" && $0.lastPathComponent != "FormerKoreanWords.swift" }
                .flatMap { file in
                    try String(contentsOf: file, encoding: .utf8).split(separator: "\n")
                        .filter { !$0.drop(while: \.isWhitespace).hasPrefix("//") }
                        .flatMap { line -> [String] in
                            let line = String(line)
                            return literal.matches(in: line, range: NSRange(line.startIndex..., in: line)).compactMap {
                                Range($0.range, in: line).map { String(line[$0].dropFirst().dropLast()) }
                            }
                        }
                }
        }
    }

    func testKoreanTextsKeepOneWordForOneThing() throws {
        let catalog = try catalogTexts(), swift = try swiftTexts()
        XCTAssertGreaterThan(catalog.count, 3_500)
        XCTAssertGreaterThan(swift.count, 1_000)
        let texts = catalog + swift
        XCTAssertEqual(texts.filter {
            $0.replacingOccurrences(of: "가상 머신", with: "").range(of: "머신|디바이스", options: .regularExpression) != nil
        }, [], "a computer is 기기, a phone or simulator 모바일 기기")
        XCTAssertEqual(texts.filter {
            $0.range(of: "새 ?(스레드|채팅)", options: .regularExpression) != nil && !Self.newThreadTexts.contains($0)
        }, [], "a chat that a person starts is 새 대화")
        XCTAssertEqual(texts.filter { $0.range(of: "채팅 (닫기|이름)|닫은 채팅", options: .regularExpression) != nil }, [], "the tabs of a bot are 대화")
        XCTAssertEqual(texts.filter { $0.range(of: "실기기|실제 기기|주 컴퓨터", options: .regularExpression) != nil }, [], "a real phone is 실물 기기, the main machine of a bot 주 기기")
    }

    func testBotTabsAreCalledConversations() {
        XCTAssertEqual(BotL10n.newChat(ko), "새 대화")
        XCTAssertEqual(BotL10n.chats(ko), "대화")
        XCTAssertEqual(GoatBotChatCopy.closedChats(ko), "닫은 대화")
        XCTAssertEqual(GoatBotHomeL10n.chatTabRename(ko), "대화 이름 바꾸기")
    }

    func testSearchStillFindsPagesByTheFormerWords() {
        XCTAssertEqual(FormerKoreanWords.inCurrentWords("새스레드"), "새 대화")
        XCTAssertEqual(FormerKoreanWords.inCurrentWords("머신 부하".decomposedStringWithCanonicalMapping), "기기 부하")
        XCTAssertNil(FormerKoreanWords.inCurrentWords("기기"))

        func row(_ title: String, _ kind: WorkspaceCommandPaletteItem.Kind) -> WorkspaceCommandPaletteItem {
            WorkspaceCommandPaletteItem(id: title, kind: kind, title: title, symbol: "circle", action: .settingsTab)
        }
        let items = [row("새 대화를 시작할 프로젝트 선택…", .action), row("새 스레드 이름 고치기", .thread), row("사용량", .action)]
        XCTAssertEqual(Set(WorkspaceCommandPalette.results(items, query: "새 스레드").map(\.title)), ["새 대화를 시작할 프로젝트 선택…", "새 스레드 이름 고치기"])
        XCTAssertEqual(WorkspaceCommandPalette.results(items, query: "> 새 채팅").map(\.title), ["새 대화를 시작할 프로젝트 선택…"])

        let sections = SettingsHubModel.sections(SettingsHubInput(machines: [], capabilities: .notExposed), locale: ko)
        for query in ["머신", "기기"] {
            XCTAssertEqual(SettingsHubModel.filtered(sections, query: query).flatMap(\.rows).map(\.request.name), [.settingsEnvironments], query)
        }
        XCTAssertFalse(SettingsHubModel.filtered(sections, query: "스레드 동작").isEmpty, "a page that keeps the word 스레드")
    }
}
