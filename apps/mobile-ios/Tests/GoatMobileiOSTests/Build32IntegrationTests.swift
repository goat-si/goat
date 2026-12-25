import XCTest
@testable import GoatMobileiOSCore

/// Build 32: what the lanes left for the joined app.
@MainActor
final class Build32IntegrationTests: XCTestCase {
    private static let languages = ["en", "ko", "de", "es", "fr", "ja", "pt-BR", "ru", "zh"]

    func testTheQueueSpeaksEveryLanguage() {
        let texts: [(english: String, text: (Locale) -> String)] = [
            ("Failed to send", ThreadQueueHoldL10n.failedToSend), ("Queued message", ThreadQueueHoldL10n.queuedMessage),
            ("Queued attachment", ThreadQueueHoldL10n.queuedAttachment), ("Retry queued message", ThreadQueueHoldL10n.retry),
            ("Edit queued message", ThreadQueueHoldL10n.edit), ("Remove queued message", ThreadQueueHoldL10n.remove),
            ("Move queued message up", ThreadQueueHoldL10n.moveUp), ("Move queued message down", ThreadQueueHoldL10n.moveDown),
        ]
        for (english, text) in texts {
            XCTAssertEqual(text(Locale(identifier: "en")), english)
            let translated = Self.languages.dropFirst().map { text(Locale(identifier: $0)) }
            XCTAssertFalse(translated.contains(english), english)
            XCTAssertEqual(Set(translated).count, translated.count, english)
        }
        XCTAssertEqual(ThreadQueueHoldL10n.remove(Locale(identifier: "ko")), "대기 중인 메시지 제거")
    }

    /// The phone is never "this computer".
    func testAComputerOfABotHasItsPlainName() {
        for language in Self.languages {
            let copy = GoatBotParityCopy(Locale(identifier: language))
            XCTAssertEqual(copy.choice(GoatBotPoolMachine(id: "studio", name: "Studio", isOnline: true)), "Studio")
            XCTAssertNotEqual(copy.choice(GoatBotPoolMachine(id: "studio", name: "Studio", isOnline: false)), "Studio", "away is said")
        }
    }

    /// VoiceOver hears the account the model button does not write, and the effort, in the reader's language.
    func testTheModelButtonSpeaksItsAccountAndEffortInKorean() {
        let before = GoatL10n.activeLocale
        GoatL10n.setActiveLocale(Locale(identifier: "ko"))
        defer { GoatL10n.setActiveLocale(before) }
        let phrase = Build32ComposerModelNameTests.Words().phrase
        XCTAssertTrue(phrase.accessibilityLabel.hasPrefix("모델 Gemini Neon, "), phrase.accessibilityLabel)
        XCTAssertTrue(phrase.accessibilityLabel.contains("Antigravity"), phrase.accessibilityLabel)
        XCTAssertTrue(phrase.accessibilityLabel.hasSuffix("추론 강도 높음"), phrase.accessibilityLabel)
        XCTAssertEqual("모델 " + phrase.spokenWords, phrase.accessibilityLabel)
    }

    /// A whole message is quoted without its marks. Selected words are quoted as they were read.
    func testAQuoteLeavesTheMarksOut() async {
        let model = await GoatBotFullTestHarness.loaded(ScriptedGoatBotService())
        defer { model.cancelAllTasks() }
        model.composerText = ""
        model.quoteReply(text: "The build is :mark[ready]{rank=1 tone=good}.")
        XCTAssertTrue(model.composerText.hasPrefix("> The build is ready."), model.composerText)
        model.composerText = ""
        model.quoteReply(text: ":mark[x]{rank=1}", limit: nil)
        XCTAssertTrue(model.composerText.hasPrefix("> :mark[x]{rank=1}"), model.composerText)
    }

    /// SwiftUI compares a palette at once only while it is plain bytes. Otherwise a reply that is being written builds every message on
    /// screen again (Build32BotRowBuildTests, when it runs first).
    func testThePaletteIsPlainBytes() {
        XCTAssertTrue(_isPOD(GoatColorPalette.self))
        var marks = GoatMarkTheme(shape: .plate, intensity: .high)
        for rank in 1...3 { marks.ranks[rank] = GoatHexColor(hex: UInt32(rank)) }
        XCTAssertEqual((0...4).map { marks.ranks[$0]?.blue }, [nil, 1, 2, 3, nil])
    }
}
