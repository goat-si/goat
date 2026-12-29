import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// The words of Connect Apps and of the Connectors page.
final class ConnectAppsTextTests: XCTestCase {
    private var locales: [Locale] { GoatSupportedLocale.allCases.map { Locale(identifier: $0.rawValue) } }

    // MARK: The question about Google data, in the owner's words

    private let korean = Locale(identifier: "ko")
    private func plain(_ text: String) -> String { text.replacingOccurrences(of: ConnectAppsConsentWords.joiner, with: "") }
    private func transfer(_ policy: SettingsGoogleAITransfer.Policy, _ provider: String? = nil) -> SettingsGoogleAITransfer { .init(policy: policy, providerID: provider) }

    func testTheQuestionNamesWhatIsSentAndToWhom() {
        let mail = ConnectAppsConsentWords(transfer(.commercial, "claudeAgent"), connectorID: "gmail", locale: korean)
        XCTAssertEqual(plain(mail.title), "Google 데이터를 Claude에 보낼까요?")
        XCTAssertEqual(plain(mail.sends), "요청과 설정한 루틴(예약 작업)을 처리하는 데 필요한 메일 내용이 Anthropic으로 전송됩니다.")
        let files = ConnectAppsConsentWords(transfer(.commercial, "grok"), connectorID: "google-drive", locale: Locale(identifier: "en"))
        XCTAssertEqual(files.title, "Send Google data to Grok?")
        XCTAssertEqual(files.sends, "The file content needed to handle your requests and scheduled routines is sent to xAI.")
        let unknown = ConnectAppsConsentWords(.unknown, connectorID: "google-calendar", locale: korean)
        XCTAssertEqual(plain(unknown.title), "Google 데이터를 선택한 AI에 보낼까요?")
        XCTAssertTrue(plain(unknown.sends).contains("선택한 AI 회사로"))
    }

    func testAnAccountIdNeverReachesTheWords() {
        for policy in [SettingsGoogleAITransfer.Policy.personalPlan, .blocked, .commercial] {
            for locale in locales {
                let words = ConnectAppsConsentWords(.init(policy: policy, providerID: "opencode", accountID: "digest-1", planTier: "plus", fingerprint: "fp"), connectorID: "gmail", locale: locale)
                for secret in ["digest-1", "fp", "opencode"] { XCTAssertFalse((words.title + words.sends).contains(secret), locale.identifier) }
                XCTAssertFalse((words.title + words.sends).contains("%"), locale.identifier)
            }
        }
    }
}
