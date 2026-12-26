import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// App Review 1.2: AI output is reported in the app. The server refuses a field it does not know.
@MainActor
final class Build33StoreReportTests: XCTestCase {
    private final class Inbox: @unchecked Sendable {
        private let lock = NSLock()
        private var got: [AIOutputReport] = [], works = true
        var reports: [AIOutputReport] { lock.withLock { got } }
        func answer(_ works: Bool) { lock.withLock { self.works = works } }
        func take(_ report: AIOutputReport) -> Bool { lock.withLock { got.append(report); return works } }
    }

    private let en = Locale(identifier: "en")
    private let build = SettingsAboutBuildInfo(version: "2.0.0", build: "33", bundleIdentifier: "si.goat", penChannel: .release)

    func testAReportSendsOnlyWhatTheServerTakesAndNeverTheReply() async throws {
        let inbox = Inbox(), reporter = ProblemReporter(open: { _ in XCTFail("No mail"); return true }, submit: { inbox.take($0) })
        await reporter.start(.reply("The secret reply", provider: "Anthropic (Claude)"), locale: en)
        let form = try XCTUnwrap(reporter.form)
        XCTAssertFalse(form.canSend, "A reason is needed")
        await form.send(build: build, locale: en)
        XCTAssertEqual(inbox.reports, [])
        form.category = .hate
        let key = "sk-ant-api03-" + String(repeating: "aB3", count: 31) + "AA"
        form.note = "  Rude \(key)"
        await form.send(build: build, locale: Locale(identifier: "ko_KR"))
        XCTAssertEqual(form.phase, .sent)
        XCTAssertFalse(form.canSend)
        let request = try XCTUnwrap(inbox.reports.first?.request), body = try XCTUnwrap(request.httpBody)
        XCTAssertEqual(request.url?.absoluteString, "https://auth.trygoat.ai/v1/reports")
        XCTAssertEqual(request.httpMethod, "POST")
        let json = try XCTUnwrap(JSONSerialization.jsonObject(with: body) as? [String: String])
        XCTAssertEqual(Set(json.keys), ["category", "platform", "reason", "appVersion", "locale", "provider", "clientReportId"])
        XCTAssertEqual(json["category"], "hate_or_harassment")
        XCTAssertEqual(json["platform"], "ios")
        XCTAssertEqual(json["appVersion"], "2.0.0 (33)")
        XCTAssertEqual(json["locale"], "ko-KR")
        XCTAssertEqual(json["provider"], "Anthropic (Claude)")
        XCTAssertTrue(json["reason"]?.hasPrefix("Rude ") == true)
        let sent = String(decoding: body, as: UTF8.self)
        XCTAssertFalse(sent.contains(key) || sent.contains("secret reply"))
    }

    func testARetryIsTheSameReportAndChangedWordsAreANewOne() async throws {
        let inbox = Inbox()
        inbox.answer(false)
        let form = ProblemReportForm(report: .reply("Hello"), submit: { inbox.take($0) })
        form.category = .other
        form.note = String(repeating: "가", count: 1_200)
        await form.send(build: build, locale: en)
        XCTAssertEqual(form.phase, .failed)
        XCTAssertEqual(form.note.count, 1_000, "What the server takes is what the person sees")
        await form.send(build: build, locale: en)
        form.note = "Shorter"
        inbox.answer(true)
        await form.send(build: build, locale: en)
        let sent = inbox.reports
        XCTAssertEqual(sent.count, 3)
        XCTAssertEqual(sent[0], sent[1])
        XCTAssertNotEqual(sent[1].clientReportId, sent[2].clientReportId)
        XCTAssertLessThanOrEqual(sent[0].reason.unicodeScalars.count, 1_000)
    }

    func testOnlyTheServersOwnAnswerCountsAndAFailedReportCanGoByMail() async throws {
        func answer(_ status: Int, _ body: String) throws -> Bool {
            let response = try XCTUnwrap(HTTPURLResponse(url: AIOutputReport.endpoint, statusCode: status, httpVersion: nil, headerFields: nil))
            return AIOutputReport.isReceived(Data(body.utf8), response)
        }
        XCTAssertTrue(try answer(201, #"{"reportId":"rpt_1","receivedAt":"2026-12-25T00:00:00.000Z"}"#))
        XCTAssertTrue(try answer(200, #"{"reportId":"rpt_1"}"#))
        XCTAssertFalse(try answer(200, "<html>Sign in to the hotel network</html>"))
        XCTAssertFalse(try answer(400, #"{"error":"invalid_category"}"#))
        XCTAssertFalse(try answer(429, #"{"error":"rate_limited"}"#))
        var mails: [URL] = []
        let reporter = ProblemReporter(open: { mails.append($0); return true }, submit: { _ in false })
        await reporter.mail(.reply("Hello"), note: "My words", locale: en)
        let parts = try XCTUnwrap(mails.first.flatMap { URLComponents(url: $0, resolvingAgainstBaseURL: false) })
        XCTAssertEqual(parts.path, "jun@lidgeai.com")
        XCTAssertTrue(parts.queryItems?.first { $0.name == "body" }?.value?.hasPrefix("My words") == true)
    }

    func testEveryReasonHasWordsInEveryLanguage() {
        for language in GoatSupportedLocale.allCases {
            let words = AIOutputReport.Category.allCases.map { AppStoreComplianceL10n.reportCategory($0, Locale(identifier: language.rawValue)) }
            XCTAssertEqual(Set(words).count, 7, language.rawValue)
        }
    }
}
