import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// The words of Connect Apps and of the Connectors page.
final class ConnectAppsTextTests: XCTestCase {
    private var locales: [Locale] { GoatSupportedLocale.allCases.map { Locale(identifier: $0.rawValue) } }

    func testEveryWordIsInTheCatalogInNineLanguages() throws {
        let url = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
            .appendingPathComponent("Resources/Localizable.xcstrings")
        let root = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(contentsOf: url)) as? [String: Any])
        let strings = try XCTUnwrap(root["strings"] as? [String: [String: Any]])
        for (key, english) in ConnectAppsText.allCases.map({ ($0.rawValue, $0.english) }) + SettingsConnectorText.allCases.map({ ($0.rawValue, $0.english) }) {
            let entry = try XCTUnwrap(strings[key]?["localizations"] as? [String: [String: Any]], key)
            XCTAssertEqual(Set(entry.keys), Set(GoatSupportedLocale.allCases.map(\.rawValue)), key)
            XCTAssertEqual((entry["en"]?["stringUnit"] as? [String: Any])?["value"] as? String, english, key)
        }
    }

    func testTheScreensLoadTheirWordsFromTheCatalog() {
        XCTAssertEqual(ConnectAppsText.title.string(Locale(identifier: "ko")), "앱 연결")
        XCTAssertEqual(ConnectAppsText.connectedCount.format(Locale(identifier: "ko"), 3), "3개 연결됨")
        XCTAssertEqual(ConnectAppsText.connectedCount.format(Locale(identifier: "en"), 3), "3 connected")
        XCTAssertEqual(ConnectAppsText.cancelledTitle.string(Locale(identifier: "ko")), "로그인을 취소했어요")
        XCTAssertEqual(ConnectAppsText.cancelledTitle.string(Locale(identifier: "en")), "Sign-in canceled")
        XCTAssertEqual(ConnectAppsText.googleTitle.string(Locale(identifier: "ko")), "Google 클라이언트 설정이 필요합니다")
        XCTAssertEqual(SettingsConnectorText.toolCounts.format(Locale(identifier: "ko"), 1, 2, 3), "도구: 읽기 1개, 쓰기 2개, 외부 전송 3개")
    }

    /// The first screen names no protocol, in any language, even when the computer's own description does.
    func testNoRowUsesATechnicalWord() {
        let projection = ConnectAppsProjection.make(ConnectAppsInput(
            connectors: [ConnectAppsFixtures.connector("notes-server", name: "Notes server")], builtIns: ConnectAppsFixtures.builtIns(),
            catalog: SettingsConnectorCatalog(entries: ConnectAppsFixtures.entries + [ConnectAppsFixtures.entry("brand-new", "Brand New")])
        ))
        XCTAssertEqual(projection.apps.count, 18)
        for locale in locales {
            for app in projection.apps {
                for text in [ConnectAppsWords.about(app, locale: locale), ConnectAppsWords.button(app).string(locale)] {
                    XCTAssertFalse(ConnectAppsWords.isTechnical(text), "\(app.id): \(text)")
                    XCTAssertFalse(text.isEmpty)
                }
            }
        }
    }

    func testAPlainDescriptionOfANewAppIsKept() throws {
        let entry = SettingsConnectorCatalogEntry(id: "new", displayName: "New", summary: "Plans your trips.", authMode: "oauth_dcr", oauthSupported: true)
        let app = try XCTUnwrap(ConnectAppsProjection.make(ConnectAppsInput(catalog: SettingsConnectorCatalog(entries: [entry]))).apps.first)
        XCTAssertEqual(ConnectAppsWords.about(app, locale: Locale(identifier: "en")), "Plans your trips.")
    }

    // MARK: The question about Google data, in the owner's words

    private let korean = Locale(identifier: "ko")
    private func plain(_ text: String) -> String { text.replacingOccurrences(of: ConnectAppsConsentWords.joiner, with: "") }
    private func transfer(_ policy: SettingsGoogleAITransfer.Policy, _ provider: String? = nil) -> SettingsGoogleAITransfer { .init(policy: policy, providerID: provider) }

    func testTheKoreanQuestionIsTheAgreedCopy() {
        let words = ConnectAppsConsentWords(transfer(.personalPlan, "codex"), connectorID: "google-calendar", locale: korean)
        XCTAssertEqual(plain(words.title), "Google 데이터를 ChatGPT에 보낼까요?")
        XCTAssertEqual(
            plain(words.sends) + " " + ConnectAppsText.consentTraining.string(korean),
            "요청과 설정한 루틴(예약 작업)을 처리하는 데 필요한 일정 내용이 OpenAI로 전송됩니다. 계정 설정에 따라 AI 학습에 쓰일 수 있으니 먼저 학습 설정을 꺼 주세요. GOAT는 이 설정이 꺼졌는지 직접 확인할 수 없습니다."
        )
        XCTAssertEqual(ConnectAppsText.consentCheckbox.string(korean), "학습 설정을 껐으며, 전송에 동의합니다.")
        XCTAssertEqual([ConnectAppsText.consentHelp, .consentAgree].map { $0.string(korean) }, ["설정 방법", "동의하고 연결"])
        XCTAssertEqual(ConnectAppsText.blockedBody.string(korean), "무료 Gemini API는 입력 내용을 제품 개선에 사용할 수 있어 Google 데이터를 보내지 않습니다. 다른 AI를 선택해 주세요.")
        XCTAssertEqual(ConnectAppsText.paidKeyCheckbox.string(korean), "결제를 연결한 유료 키예요")
        XCTAssertEqual(ConnectAppsText.paidKeyUnverified.string(korean), "GOAT가 유료 결제 여부를 직접 확인할 수 없습니다.")
        XCTAssertEqual(ConnectAppsText.paidKeyFreeUse.string(korean), "무료 키의 입력 내용은 Google 제품 개선에 사용되고 사람이 검토할 수 있습니다.")
        XCTAssertEqual(ConnectAppsGoogle.privacyPolicy.absoluteString, "https://trygoat.ai/privacy-policy")
    }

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

    func testABlockedAISaysItsOwnReason() {
        func text(_ reason: String?, _ provider: String? = nil) -> String {
            ConnectAppsConsentWords.blocked(.init(policy: .blocked, reason: reason, providerID: provider), locale: korean)
        }
        XCTAssertEqual(text("gemini_api_key_unverified_billing"), ConnectAppsText.blockedBody.string(korean))
        XCTAssertTrue(text("antigravity_personal_telemetry_unverified").hasPrefix("Antigravity 개인 계정"))
        XCTAssertTrue(text("unverified_provider_training_policy", "cursor").hasPrefix("Cursor의"))
        XCTAssertTrue(text("unverified_provider_training_policy").hasPrefix("선택한 AI의"))
        XCTAssertTrue(text("gemini_key_not_ruled_out").contains("무료 Gemini API 키를 쓸 수 있어"))
        for reason in ["unknown_provider_or_plan", "later", nil] {
            XCTAssertEqual(text(reason), ConnectAppsText.blockedUnknown.string(korean))
            XCTAssertFalse(text(reason).contains("Gemini"))
        }
    }

    func testEachProviderHasItsOwnTrainingPage() {
        let hosts = ["codex": "help.openai.com", "claudeAgent": "privacy.claude.com", "antigravity": "antigravity.google", "grok": "help.x.com", "cursor": "cursor.com"]
        for (id, host) in hosts { XCTAssertEqual(ConnectAppsAIProvider(providerID: id)?.trainingHelp.host, host) }
        for id in ["opencode", "pi", "", nil] { XCTAssertNil(ConnectAppsAIProvider(providerID: id)) }
        XCTAssertTrue(ConnectAppsAIProvider.allCases.allSatisfy { $0.trainingHelp.scheme == "https" })
    }
}
