import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Build 33, lane 3: text that existed in English and Korean only, or in English only.
final class Build33LocalizationTests: XCTestCase {
    private static let others = ["de", "es", "fr", "ja", "pt-BR", "ru", "zh"].map(Locale.init(identifier:))
    private static let ko = Locale(identifier: "ko")
    private static let en = Locale(identifier: "en")
    private static let root = URL(fileURLWithPath: #filePath)
        .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()

    override func setUp() { GoatL10n.setActiveLocale(Self.en) }
    override func tearDown() { GoatL10n.setActiveLocale(Self.en) }

    /// Every language says something other than the English.
    private func expectTranslated(_ name: String, file: StaticString = #filePath, line: UInt = #line, _ text: (Locale) -> String?) {
        let english = text(Self.en)
        XCTAssertNotNil(english, name, file: file, line: line)
        for locale in Self.others + [Self.ko] {
            XCTAssertNotEqual(text(locale), english, "\(name) in \(locale.identifier)", file: file, line: line)
        }
    }

    // MARK: - The texts the mission names

    func testTheQueueStripReadsEveryLanguage() {
        XCTAssertEqual(ThreadQueueHoldL10n.queuedCount(1, locale: Self.en), "1 queued message")
        XCTAssertEqual(ThreadQueueHoldL10n.queuedCount(3, locale: Self.en), "3 queued messages")
        XCTAssertEqual(ThreadQueueHoldL10n.queuedCount(3, locale: Self.ko), "대기 중인 메시지 3개")
        for held in [true, false] {
            expectTranslated("button, held \(held)") { ThreadQueueHoldL10n.holdButton(held: held, locale: $0) }
            expectTranslated("spoken, held \(held)") { ThreadQueueHoldL10n.holdAccessibility(held: held, locale: $0) }
        }
        expectTranslated("badge") { ThreadQueueHoldL10n.heldBadge(locale: $0) }
        for count in [1, 3] {
            expectTranslated("count \(count)") { ThreadQueueHoldL10n.queuedCount(count, locale: $0) }
            for locale in Self.others {
                XCTAssertTrue(ThreadQueueHoldL10n.queuedCount(count, locale: locale).contains("\(count)"), locale.identifier)
            }
        }
    }

    func testANoticeAboutTheBotsComputerReadsEveryLanguage() {
        for (name, target) in [
            ("waiting", BotHubCreationTarget.waiting), ("offline", .offline(name: "Studio")), ("unpaired", .unpaired(name: "Studio")),
            ("no name", .unpaired(name: "")),
        ] {
            expectTranslated(name) { target.blockNotice(locale: $0) }
        }
        XCTAssertEqual(BotHubCreationTarget.unpaired(name: "Studio").blockNotice(locale: Self.ko), "Studio의 봇은 컴퓨터에서 만들거나 이 기기와 페어링해야 합니다.")
    }

    // MARK: - Looking texts up

    /// Without a locale, Swift took the overload for plain text here, and the name was looked up as part of the English.
    func testAPairWithAValueAndNoLocaleIsTranslated() {
        let name = "Studio"
        GoatL10n.setActiveLocale(Locale(identifier: "de"))
        XCTAssertEqual(SettingsL10n.pair(en: "\(name) is offline.", ko: "\(name) 오프라인"), "Studio ist offline.")
    }

    func testAWordTakesTheMeaningOfItsPlace() {
        let german = Locale(identifier: "de")
        XCTAssertEqual(GoatL10n.sourceTextInContext("state", "Open", locale: Self.en), "Open")
        XCTAssertNotEqual(GoatL10n.sourceTextInContext("state", "Open", locale: german), GoatL10n.sourceText("Open", locale: german))
        XCTAssertEqual(GoatL10n.sourceTextInContext("no such place", "Open", locale: german), "Open", "the English stays without an entry")
    }

    // MARK: - Errors

    /// People read an error in the app's language, and code that sorts errors by their words still finds the English.
    func testErrorsAreTranslatedForPeopleAndStayEnglishForCode() {
        let offline = GoatCoreError.environmentOffline(environmentID: "nowhere")
        let refusal = LiveStructuredRPCError(reason: "busy", message: "Host connection is busy. Please try again in a moment.")
        let slow = GoatCoreError.rpcFailure(message: "RPC 'thread.read' timed out after 15000ms.")
        for locale in Self.others + [Self.ko] {
            GoatL10n.setActiveLocale(locale)
            XCTAssertNotEqual(offline.localizedDescription, "This machine is offline.", locale.identifier)
            XCTAssertNotEqual(refusal.localizedDescription, refusal.message, locale.identifier)
            XCTAssertFalse(slow.localizedDescription.contains("timed out"), locale.identifier)
            XCTAssertEqual(offline.englishDescription, "This machine is offline.")
            XCTAssertEqual(refusal.englishDescription, refusal.message)
            XCTAssertTrue(slow.englishDescription.contains("timed out"))
            XCTAssertTrue(ThreadBranchResend.isUnanswered(slow), locale.identifier)
        }
        GoatL10n.setActiveLocale(Self.en)
        XCTAssertEqual(slow.localizedDescription, "RPC 'thread.read' timed out after 15000ms.", "English keeps the call for a bug report")
    }

    /// The kind of an artifact failure decides what the page shows, and it comes from English words.
    func testAnArtifactFailureHasTheSameKindInEveryLanguage() {
        func kind(_ error: GoatCoreError) -> String {
            String("\(ArtifactsClientError.classify(error))".prefix { $0 != "(" })
        }
        let errors: [GoatCoreError] = [
            .rpcFailure(message: "Host connection reset. Reconnecting now."), .rpcFailure(message: "permission_denied"),
            .environmentOffline(environmentID: "nowhere"),
            // The translation leaves the code out. The others need the Rust core, which a Mac build does not link.
            .rpcFailure(message: "Host request artifacts.get (permission_denied) timed out after 15000ms."),
        ]
        let english = errors.map(kind)
        for locale in Self.others + [Self.ko] {
            GoatL10n.setActiveLocale(locale)
            XCTAssertEqual(errors.map(kind), english, locale.identifier)
        }
    }

    func testWordsOfTheComputerAreLeftAlone() {
        GoatL10n.setActiveLocale(Locale(identifier: "de"))
        XCTAssertEqual(GoatCoreError.rpcFailure(message: "disk quota reached on /data").localizedDescription, "disk quota reached on /data")
    }

    // MARK: - The code

    /// A choice between Korean and English in the code leaves seven languages in English. GoatL10n.sourceText looks all nine up.
    func testNoTextIsChosenBetweenKoreanAndEnglishOnly() throws {
        let allowed: [String: Int] = [
            "GoatCoreModels.swift": 1, // Korean words of its own for a lost connection, the others take the caller's translated text
            "LiveGoatCoreClient+RemoteProviders.swift": 2, // stands in for the Rust core without it, and no screen shows it
            "InboxFeedGaps.swift": 1, // the Korean of a translated pair
            "ThreadOpenCopy.swift": 4, // shorter Korean in words that have all nine languages
            "ConnectAppsAIProvider.swift": 1, // the Korean particle after a company's name, in a translated sentence
            "SecretVaultL10n.swift": 1, // the Korean particle after a computer's name
        ]
        let choice = try NSRegularExpression(pattern: #"\?\s*"[^"]*[가-힣][^"]*"\s*:|^\s*\?\s*"[^"]*[가-힣]"#)
        let files = try XCTUnwrap(FileManager.default.enumerator(at: Self.root.appendingPathComponent("Sources"), includingPropertiesForKeys: nil))
        var found: [String: [String]] = [:]
        for case let file as URL in files where file.pathExtension == "swift" && !file.path.contains("/Preview/") {
            for line in try String(contentsOf: file, encoding: .utf8).components(separatedBy: "\n") {
                let code = line.trimmingCharacters(in: .whitespaces)
                guard !code.hasPrefix("//"), !code.contains("BotL10n"), !code.contains("ko: "), !code.contains("koHub"),
                      choice.firstMatch(in: code, range: NSRange(code.startIndex..., in: code)) != nil else { continue }
                found[file.lastPathComponent, default: []].append(code)
            }
        }
        for (file, lines) in found where lines.count > allowed[file, default: 0] {
            XCTFail("\(file): \(lines.joined(separator: "\n"))")
        }
    }
}
