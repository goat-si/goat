import XCTest
@testable import GoatMobileiOSCore

/// Build 26 lane I2 (D4-NEW-21): the pull request detail is translated.
@MainActor
final class Build26PullRequestTextTests: XCTestCase {
    private static let sources = URL(fileURLWithPath: #filePath)
        .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
        .appendingPathComponent("Sources/Features/PRs", isDirectory: true)

    func testTheDetailScreensHaveNoEnglishOfTheirOwn() throws {
        let files = [
            "PullRequestOverviewContentView", "PullRequestChecksRow", "PullRequestCheckLogSheetView", "PullRequestIdentityHeaderView",
            "PullRequestActivityContentView", "PullRequestGuideView", "PRReviewDiscussionModels", "PRInlineReviewSheets",
            "PullRequestDetailView", "PullRequestDetailViewModel", "PullRequestNumberFormatting",
        ]
        // Words inside a call that shows or speaks them. sourceText( looks its words up in the catalog. Prompts for an agent and code samples are not shown.
        let shown = try NSRegularExpression(pattern:
            #"(?:(?<!source)Text|Label|Button|Picker|PrimaryButton|SecondaryButton|accessibilityLabel|showFeedback)\(\s*(?:[^"()]*\?\s*)?"[^"]*[A-Za-z]{3,}"#
                + #"|(?:title|message|confirmTitle|fallback|label|roleLabel): "[^"]*[A-Za-z]{3,}|return "[^"]*[A-Z][a-z]{3,}"#
        )
        var screens = try files.map { file in
            (file, try String(contentsOf: Self.sources.appendingPathComponent("\(file).swift"), encoding: .utf8))
        }
        // The review and comment forms before it are screens of their own.
        let routes = try String(contentsOf: Self.sources.appendingPathComponent("PullRequestReviewRouteScreens.swift"), encoding: .utf8)
        let discussion = try XCTUnwrap(routes.range(of: "public struct PullRequestDiscussionContentView"))
        screens.append(("Discussion", String(routes[discussion.lowerBound...])))
        for (file, source) in screens {
            for raw in source.components(separatedBy: "\n") where !raw.contains("systemName:") {
                let line = Self.withoutInterpolation(raw.components(separatedBy: "systemImage:")[0])
                let found = shown.firstMatch(in: line, range: NSRange(line.startIndex..., in: line))
                XCTAssertNil(found, "\(file): \(line.trimmingCharacters(in: .whitespaces).prefix(110))")
            }
        }
    }

    /// "\(count) files" becomes " files", so names inside an interpolation do not count as words.
    private static func withoutInterpolation(_ line: String) -> String {
        var result = "", depth = 0
        var rest = Substring(line)
        while let next = rest.first {
            if depth == 0, rest.hasPrefix("\\(") {
                depth = 1
                rest = rest.dropFirst(2)
                continue
            }
            rest = rest.dropFirst()
            if depth == 0 { result.append(next) } else if next == "(" { depth += 1 } else if next == ")" { depth -= 1 }
        }
        return result
    }

    func testTheDetailSpeaksTheChosenLanguage() {
        for (language, overview, merged) in [("de", "Übersicht", "Gemergt"), ("ja", "概要", "マージ済み"), ("ru", "Обзор", "Слито")] {
            let locale = Locale(identifier: language)
            XCTAssertEqual(PullRequestDetailTab.overview.localizedTitle(locale: locale), overview)
            let previous = GoatL10n.activeLocale
            GoatL10n.setActiveLocale(locale)
            defer { GoatL10n.setActiveLocale(previous) }
            XCTAssertNotEqual(PullRequestNumberFormatting.stackLayerStatusLabel(state: .merged, isDraft: false), "Merged", merged)
            XCTAssertNotEqual(PullRequestDetailViewModel.actionSuccessMessage(for: .deleteBranch), "Branch deleted.")
        }
    }

    /// A key missing from one language falls back to English, and a changed placeholder prints the wrong value.
    func testEveryTextExistsInAllNineLanguages() throws {
        let url = Self.sources.deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
            .appendingPathComponent("Resources/Localizable.xcstrings")
        let root = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(contentsOf: url)) as? [String: Any])
        let strings = try XCTUnwrap(root["strings"] as? [String: [String: Any]])
        let placeholder = try NSRegularExpression(pattern: #"%(?:\d\$)?@"#)
        func placeholders(_ text: String) -> [String] {
            placeholder.matches(in: text, range: NSRange(text.startIndex..., in: text))
                .compactMap { Range($0.range, in: text).map { String(text[$0]) } }.sorted()
        }
        for text in ForgeText.allCases {
            let entry = try XCTUnwrap(strings[text.rawValue], text.rawValue)
            let locales = try XCTUnwrap(entry["localizations"] as? [String: [String: Any]], text.rawValue)
            for language in ["en", "ko", "ja", "zh", "de", "es", "fr", "pt-BR", "ru"] {
                let value = (locales[language]?["stringUnit"] as? [String: Any])?["value"] as? String
                XCTAssertFalse(value?.isEmpty ?? true, "\(text.rawValue) in \(language)")
                XCTAssertEqual(placeholders(value ?? ""), placeholders(text.english), "\(text.rawValue) in \(language)")
            }
        }
    }
}
