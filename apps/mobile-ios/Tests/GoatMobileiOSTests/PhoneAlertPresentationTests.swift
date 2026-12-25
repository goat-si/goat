import UserNotifications
import XCTest
@testable import GoatMobileiOSCore

/// The rules both phones share (phone_alert_content_v1.json), on the live connection and in the notification extension.
final class PhoneAlertPresentationTests: XCTestCase {
    private static let iosRoot = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()

    private func golden() throws -> [String: Any] {
        let url = Self.iosRoot.deletingLastPathComponent().deletingLastPathComponent()
            .appendingPathComponent("crates/goat2-contracts/tests/fixtures/phone_alert_content_v1.json")
        return try XCTUnwrap(JSONSerialization.jsonObject(with: Data(contentsOf: url)) as? [String: Any])
    }

    private func words(_ file: String, _ language: String) throws -> (String) -> String {
        let data = try Data(contentsOf: Self.iosRoot.appendingPathComponent(file))
        let strings = try XCTUnwrap((JSONSerialization.jsonObject(with: data) as? [String: Any])?["strings"] as? [String: [String: Any]])
        return { key in
            let texts = strings[key]?["localizations"] as? [String: [String: [String: String]]]
            return texts?[language]?["stringUnit"]?["value"] ?? key
        }
    }

    func testBothCatalogsHoldTheSharedWords() throws {
        let shared = try XCTUnwrap(golden()["words"] as? [String: [String: String]])
        for (key, texts) in shared where !key.hasPrefix("preview_notice") {
            for (language, text) in texts {
                XCTAssertEqual(try words("Resources/Localizable.xcstrings", language)("phone_alert_" + key), text)
                if !key.hasPrefix("action_") {
                    XCTAssertEqual(try words("Extensions/NotificationService/Localizable.xcstrings", language)("phone_alert_" + key), text)
                }
            }
        }
    }

    func testEveryAlertLooksAsAgreed() throws {
        let cases = try XCTUnwrap(golden()["alerts"] as? [[String: Any]])
        XCTAssertGreaterThan(cases.count, 20)
        for item in cases {
            let name = try XCTUnwrap(item["name"] as? String)
            let event = try XCTUnwrap(HostPhoneAlertEvent.parse(from: XCTUnwrap(item["frame"] as? [String: Any]), environmentID: "env"), name)
            for (privacy, expected, actions) in [(NotificationPrivacyMode.fullPreview, "shown", "actions"), (.safeGeneric, "hidden", "hiddenActions")] {
                for (language, raw) in try XCTUnwrap(item[expected] as? [String: [String: String]]) {
                    let payload = PhoneAlertCoordinator.buildPayload(
                        alert: event, privacy: privacy, threadTitle: item["localTitle"] as? String, locale: Locale(identifier: language)
                    )
                    let label = "\(name) \(expected) \(language)"
                    XCTAssertEqual(payload.title, raw["title"], label)
                    XCTAssertEqual(payload.subtitle, raw["subtitle"], label)
                    XCTAssertEqual(payload.body, raw["body"], label)
                    XCTAssertEqual(payload.presentation.actions.map(\.rawValue), item[actions] as? [String], label)
                    // The buttons iOS draws are those of the category.
                    let category = InteractiveNotificationActionCoordinator.categoryDescriptors().first { $0.identifier == payload.presentation.categoryIdentifier }
                    XCTAssertEqual(category?.actions.count, payload.presentation.actions.count, label)
                    let content = UNMutableNotificationContent()
                    payload.presentation.apply(to: content, conversation: payload.conversation) { true }
                    XCTAssertEqual(content.interruptionLevel == .timeSensitive, item["level"] as? String == "time_sensitive", label)
                    XCTAssertEqual(content.sound == nil, item["group"] as? String == "updates", "only a request sounds in a burst: \(label)")
                    XCTAssertEqual(content.threadIdentifier, "env:thr_1")
                }
            }
        }
    }

    /// What a person approves is the request, or there is nothing to approve with.
    func testRequestTextIsNeverChangedAndStillApprovable() throws {
        for item in try XCTUnwrap(golden()["requests"] as? [[String: Any]]) {
            guard let body = item["body"] as? String, let cut = item["bodyCut"] as? Bool else { continue }
            let facts = PhoneAlertFacts(kind: "needs_you", title: "t", body: body, detail: "approval", bodyCut: cut, hasRequest: true)
            let shown = PhoneAlertPresentation.make(facts, privacy: .full) { $0 }
            XCTAssertEqual(shown.body, body)
            XCTAssertEqual(shown.actions, cut ? [] : [.approve, .deny])
        }
        for changed in [String(repeating: "a ", count: 200), "rm \u{7} x"] {
            let facts = PhoneAlertFacts(kind: "needs_you", title: "t", body: changed, detail: "approval", hasRequest: true)
            let shown = PhoneAlertPresentation.make(facts, privacy: .full) { $0 }
            XCTAssertNotEqual(shown.body, changed)
            XCTAssertLessThanOrEqual(shown.body.utf8.count, 240)
            XCTAssertEqual(shown.actions, [])
        }
        let noRequest = PhoneAlertFacts(kind: "needs_you", title: "t", body: "ls", detail: "approval")
        XCTAssertEqual(PhoneAlertPresentation.make(noRequest, privacy: .full) { $0 }.actions, [])
    }

    func testARequestFromASideChatStillSaysWhatItIs() {
        let facts = PhoneAlertFacts(kind: "needs_you", title: "Alfred", subtitle: "Release", body: "ls", detail: "approval", hasRequest: true)
        XCTAssertEqual(PhoneAlertPresentation.make(facts, privacy: .full) { $0 }.subtitle, "phone_alert_status_approval")
    }

    func testTheThirdUpdateInAMinuteIsQuiet() throws {
        let suite = "burst-\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let quiet = [0, 1_000, 2_000, 59_000, 70_000, 200_000].map { PhoneAlertBurst.isQuiet(defaults, nowMs: 1_000_000 + $0) }
        XCTAssertEqual(quiet, [false, false, true, true, false, false])
    }

    /// Both routes name an alert the same, so the later one takes the place of the earlier.
    func testALiveAlertHasTheIdOfItsPush() {
        let key = SealedPushKey(accountID: "a", deviceID: "d", environmentID: "host_env", pairedAs: "env", epoch: 1, root: Data(repeating: 7, count: 32))
        func payload(_ kind: HostPhoneAlertEvent.Kind, thread: String = "t", bot: String? = nil, request: String? = nil, key: SealedPushKey?) -> PhoneAlertNotificationPayload {
            let alert = HostPhoneAlertEvent(environmentID: "env", eventID: UUID().uuidString, kind: kind, threadID: thread, botID: bot, requestID: request)
            return PhoneAlertCoordinator.buildPayload(alert: alert, privacy: .fullPreview, threadTitle: nil, key: key)
        }
        let reply = payload(.botReply, bot: "main", key: key)
        XCTAssertEqual(reply.structuralKey, "env:host_env/bot:main/thr:t")
        XCTAssertEqual(reply.identifier, key.collapseToken(reply.structuralKey))
        XCTAssertEqual(reply.userInfo["goatStructuralKey"] as? String, reply.structuralKey)
        XCTAssertEqual(payload(.turnCompleted, key: nil).identifier, payload(.turnFailed, key: nil).identifier, "the newest result wins")
        XCTAssertNotEqual(payload(.needsYou, request: "1", key: nil).identifier, payload(.needsYou, request: "2", key: nil).identifier)
        XCTAssertNotEqual(payload(.botReply, thread: "a", bot: "x", key: nil).identifier, payload(.botReply, thread: "b", bot: "y", key: nil).identifier)
    }
}
