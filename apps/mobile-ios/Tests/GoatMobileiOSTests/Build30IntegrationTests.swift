import XCTest
@testable import GoatMobileiOSCore

/// What joins the Build 30 lanes: approval words, the account texts in the catalog, and the account in the composer of a thread.
final class Build30IntegrationTests: XCTestCase {
    private static let root = URL(fileURLWithPath: #filePath)
        .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()

    private func code(_ path: String) throws -> String {
        try String(contentsOf: Self.root.appendingPathComponent("Sources/" + path), encoding: .utf8)
    }

    /// Found on a simulator in Korean: the first button of an approval said "Approve".
    func testApprovalButtonsReadEveryLanguage() {
        func label(_ word: String, _ language: String) -> String {
            InboxApprovalOption(decision: .accept, label: word).localizedLabel(Locale(identifier: language))
        }
        let approve = ["en": "Approve", "ko": "승인", "ja": "承認", "zh": "批准", "de": "Genehmigen", "es": "Aprobar",
                       "fr": "Approuver", "pt-BR": "Aprovar", "ru": "Одобрить"]
        XCTAssertEqual(Set(approve.keys), Set(GoatSupportedLocale.allCases.map(\.rawValue)))
        for (language, word) in approve { XCTAssertEqual(label("Approve", language), word, language) }
        XCTAssertEqual(
            ["Deny", "Reject", "Approve for session", "Allow for session"].map { label($0, "ko") },
            ["거부", "거부", "이 세션 동안 승인", "이 세션 동안 허용"]
        )
        XCTAssertEqual(label("Deny", "en"), "Deny")
    }

    /// The check of the other source texts does not read `ProviderAccountL10n`.
    func testEveryAccountTextHasACatalogEntry() throws {
        let data = try Data(contentsOf: Self.root.appendingPathComponent("Resources/Localizable.xcstrings"))
        let catalog = try XCTUnwrap((JSONSerialization.jsonObject(with: data) as? [String: Any])?["strings"] as? [String: Any])
        let literal = #""((?:[^"\\]|\\.)*)""#
        let call = try NSRegularExpression(pattern: #"(?:ProviderAccountL10n\.text|\bcopy)\(\s*"# + literal)
        let value = try NSRegularExpression(pattern: #"\\\([^)]*\)"#)
        var checked = 0
        for case let file as URL in try XCTUnwrap(FileManager.default.enumerator(
            at: Self.root.appendingPathComponent("Sources"), includingPropertiesForKeys: nil
        )) where file.pathExtension == "swift" {
            let code = try String(contentsOf: file, encoding: .utf8)
            guard code.contains("ProviderAccountL10n.text(") else { continue }
            for match in call.matches(in: code, range: NSRange(code.startIndex..., in: code)) {
                var text = String(code[try XCTUnwrap(Range(match.range(at: 1), in: code))]), count = 0
                while let found = value.firstMatch(in: text, range: NSRange(text.startIndex..., in: text)), let range = Range(found.range, in: text) {
                    count += 1
                    text.replaceSubrange(range, with: "%\(count)$@")
                }
                let entry = try XCTUnwrap(catalog["source:" + text] as? [String: Any], "\(file.lastPathComponent): \(text)")
                XCTAssertEqual((entry["localizations"] as? [String: Any])?.count, 9, text)
                checked += 1
            }
        }
        XCTAssertGreaterThan(checked, 25)
        XCTAssertEqual(ProviderAccountL10n.text("Add another account", "", locale: Locale(identifier: "de")), "Weiteres Konto hinzufügen")
    }

    /// An account called "work" names no brand, so the rail of a thread needs the model and its siblings.
    func testTheComposerOfAThreadPassesTheAccountOn() throws {
        let bar = try code("Features/Threads/Detail/ThreadComposerBarView.swift")
        let phrase = try XCTUnwrap(bar.range(of: "return ComposerRailPhrase("))
        let arguments = bar[phrase.upperBound...].prefix(480)
        XCTAssertTrue(arguments.contains("model: model,"))
        XCTAssertTrue(arguments.contains("models: viewModel.availableModels"))
        let sheet = try code("Features/Threads/Detail/ThreadDetailView.swift")
        XCTAssertTrue(sheet.contains("onModelPick: { viewModel.pickedModel($0) }"), "going back to the running account cancels a waiting switch")
    }
}
