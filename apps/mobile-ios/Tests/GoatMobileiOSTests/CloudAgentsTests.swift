import SwiftUI
import XCTest
@testable import GoatMobileiOSCore
#if canImport(UIKit)
import UIKit
#endif

/// The shared cases, and rules that answer with them.
private enum Golden {
    nonisolated(unsafe) static let fixture: [String: Any] = {
        let repo = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent()
            .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
        let file = repo.appendingPathComponent("crates/goat2-client-core/tests/fixtures/cloud-agents.json")
        guard let data = try? Data(contentsOf: file) else { return [:] }
        return (try? JSONSerialization.jsonObject(with: data)) as? [String: Any] ?? [:]
    }()

    static func cases(_ key: String) -> [[String: Any]] { fixture[key] as? [[String: Any]] ?? [] }

    static func same(_ left: Any?, _ right: Any?) -> Bool { (left as? NSObject)?.isEqual(right as? NSObject) == true }

    private static func expect(_ key: String, _ input: String, _ value: [String: Any]?) -> Any? {
        cases(key).first { same($0[input], value) }?["expect"]
    }

    private static func envelope(_ expect: Any?) -> String {
        guard let data = (expect as? [String: Any])?["data"] else { return #"{"ok":false,"error":{"code":"refused"}}"# }
        return LiveGoatCoreClientProjections.encodeJSON(["ok": true, "data": data])
    }

    /// Answers with the shared cases, and with nothing for an input that is not one of them.
    static let rules = CloudAgentsRules(
        isAvailable: { expect("available", "status", LiveGoatCoreClientProjections.parseJSONObject($0)) as? Bool ?? false },
        project: { answer, _ in envelope(expect("projections", "result", LiveGoatCoreClientProjections.parseJSONObject(answer))) },
        request: { step in
            var step = LiveGoatCoreClientProjections.parseJSONObject(step) ?? [:]
            // The cases leave out a value that is the default.
            if step["allowWake"] as? Bool == false { step["allowWake"] = nil }
            return envelope(expect("requests", "step", step))
        },
        stepOutcome: { action, code, held in
            cases("outcomes").first {
                $0["action"] as? String == action && $0["code"] as? String == code && $0["held"] as? String == held
            }?["expect"] as? String ?? "no case"
        },
        refreshSettles: { outcome, waited in
            // The cases stand at the limit, so a longer or shorter wait has the answer of the nearest one.
            cases("settles").last { $0["outcome"] as? String == outcome && ($0["waitedMs"] as? Int ?? 0) <= Int(waited) }?["expect"] as? Bool ?? false
        },
        limitCents: { typed, current in
            cases("limits").first { $0["typed"] as? String == typed && $0["current"] as? Int == current }?["expect"] as? Int
        }
    )

    static func answer(_ index: Int) -> String {
        LiveGoatCoreClientProjections.encodeJSON(cases("projections")[index]["result"] as? [String: Any] ?? [:])
    }
}

/// The cloud agents page. The rules are the shared core's: these tests give the page the core's own answers
/// (crates/goat2-client-core/tests/fixtures/cloud-agents.json), and run the same cases through the library when a build has it.
@MainActor
final class CloudAgentsTests: XCTestCase {
    @MainActor
    private final class Client: GoatCloudAgentsClientProtocol {
        var sent: [(request: [String: Any], id: String)] = []
        var answers: [Result<String, CloudAgentsFailure>] = []
        nonisolated func runsCloudAgents(environmentID: String) async -> Bool { true }
        nonisolated func sendCloudAgentStep(environmentID: String, requestJSON: String, clientRequestID: String) async throws -> String {
            try await MainActor.run {
                let request = LiveGoatCoreClientProjections.parseJSONObject(requestJSON) ?? [:]
                sent.append((request, clientRequestID))
                if request["kind"] as? String == "overview" {
                    return LiveGoatCoreClientProjections.encodeJSON(Golden.fixture["overview"] as? [String: Any] ?? [:])
                }
                return try answers.isEmpty ? Golden.answer(0) : answers.removeFirst().get()
            }
        }
    }

    /// The app's clock and held steps, shared by the pages of one test.
    @MainActor
    private final class Phone {
        let held = CloudAgentsHeldSteps()
        var nowMs: UInt64 = 1_000_000
        var ids = 0
    }

    private func loaded(_ client: Client, on phone: Phone = Phone()) async -> CloudAgentsModel {
        let model = CloudAgentsModel(
            environmentID: "studio", client: client, rules: Golden.rules, held: phone.held, now: { phone.nowMs },
            makeID: {
                phone.ids += 1
                return "id-\(phone.ids)"
            }
        )
        await model.load()
        return model
    }

    func testThePageShowsEverySessionAsTheCoreSays() async throws {
        let model = await loaded(Client())
        XCTAssertEqual(model.loadState, .loaded)
        let expect = try XCTUnwrap((Golden.cases("projections")[0]["expect"] as? [String: Any])?["data"] as? [String: Any])
        let sessions = try XCTUnwrap(expect["sessions"] as? [[String: Any]])
        XCTAssertEqual(model.sessions.count, sessions.count)
        XCTAssertEqual(model.needsYou, expect["needsYou"] as? Int)
        XCTAssertEqual(model.working, expect["working"] as? Int)
        for (shown, wanted) in zip(model.sessions, sessions) {
            XCTAssertEqual(shown.badge.key, (wanted["badge"] as? [String: Any])?["key"] as? String)
            let offered = (wanted["actions"] as? [[String: Any]] ?? []).filter { $0["available"] as? Bool == true }
            XCTAssertEqual(shown.offered.map(\.action), offered.compactMap { $0["action"] as? String }, shown.id)
        }
    }

    /// A code of the core without words would show nothing, or a wrong state.
    func testEveryCodeOfTheCoreHasWords() async {
        let model = await loaded(Client())
        let unknown = CloudAgentsText.badge("a code nobody knows")
        for session in model.sessions {
            XCTAssertEqual(CloudAgentsText.badge(session.badge.key) == unknown, session.badge.key == "unrecognized", session.badge.key)
            if let notice = session.notice { XCTAssertNotNil(CloudAgentsText.notice(notice), notice) }
            for action in session.actions { XCTAssertNotNil(CloudAgentsText.action(action.action), action.action) }
        }
    }

    func testAStepThatCostsMoneyAsksFirstAndSendsNothingUntilThen() async throws {
        let client = Client()
        let model = await loaded(client)
        let before = client.sent.count
        let session = try XCTUnwrap(model.session("sleeping"))
        let wake = try XCTUnwrap(session.offered.first { $0.action == "wake" })
        await model.choose(wake, for: session)
        XCTAssertEqual(client.sent.count, before)
        XCTAssertEqual(model.prompt?.action.action, "wake")
    }

    func testAStepThatIsNotOfferedIsNotSent() async throws {
        let client = Client()
        let model = await loaded(client)
        let before = client.sent.count
        let session = try XCTUnwrap(model.session("expired"))
        for action in session.actions { await model.choose(action, for: session) }
        XCTAssertEqual(client.sent.count, before)
        XCTAssertNil(model.prompt)
    }

    /// The golden requests are for session s-1, so the steps go to a session with that id.
    private static let session = CloudAgentSession(
        id: "s-1", providerId: "devinCloud", accountName: nil, title: nil, repository: nil, branch: nil, message: nil,
        badge: .init(key: "sleeping", tone: "quiet"), notice: nil, url: nil, pullRequestUrl: nil, spentCents: nil, maxCostCents: 500,
        actions: [], updatedAt: ""
    )

    /// Takes a step as a person does, agreeing to it when asked, and returns the request id it was sent with.
    private func take(
        _ action: String, confirm: String? = "costs_money", on model: CloudAgentsModel, _ client: Client,
        answer: Result<String, CloudAgentsFailure>
    ) async -> String? {
        client.answers = [answer]
        let before = client.sent.count
        await model.choose(CloudAgentSession.Action(action: action, available: true, confirm: confirm), for: Self.session)
        if let prompt = model.prompt {
            model.newLimit = "9"
            await model.agree(to: prompt)
        }
        return client.sent.count == before + 1 ? client.sent.last?.id : nil
    }

    private func lost(_ code: String? = nil) -> Result<String, CloudAgentsFailure> { .failure(.init(message: "Connection lost.", code: code)) }

    func testAnUnansweredStepIsSentAgainWithTheSameRequestID() async throws {
        for code in [nil, "unknown_outcome", "internal", "timeout"] as [String?] {
            let client = Client(), model = await loaded(client)
            let first = await take("wake", on: model, client, answer: lost(code))
            let second = await take("wake", on: model, client, answer: lost(code))
            XCTAssertNotNil(first)
            XCTAssertEqual(first, second, code ?? "no answer")
            XCTAssertEqual(model.notice, CloudAgentsText.unsure("Connection lost."))
        }
    }

    func testARefusedStepGetsANewRequestID() async {
        for code in ["unavailable", "failed_precondition"] {
            let client = Client(), model = await loaded(client)
            let refused = Result<String, CloudAgentsFailure>.failure(.init(message: "The account is paused.", code: code))
            let first = await take("wake", on: model, client, answer: refused)
            let second = await take("wake", on: model, client, answer: refused)
            XCTAssertNotEqual(first, second, code)
            XCTAssertEqual(model.notice, "The account is paused.")
        }
    }

    /// The refusal says nothing about the first try, which may have started the machine.
    func testARefusalBeforeTheStepRanKeepsTheIDOfAnUnansweredOne() async {
        let client = Client(), model = await loaded(client)
        let first = await take("wake", on: model, client, answer: lost())
        _ = await take("wake", on: model, client, answer: .failure(.init(message: "Busy.", code: "unavailable")))
        XCTAssertEqual(model.notice, CloudAgentsText.unsure("Busy."))
        let third = await take("wake", on: model, client, answer: lost())
        XCTAssertEqual(first, third)
    }

    /// The computer answers a used id with "unknown" forever, so with the old id a running session could not be stopped.
    func testAStopThatEndedUnknownIsSentAnew() async {
        let client = Client(), model = await loaded(client)
        let first = await take("stop", confirm: "ends_session", on: model, client, answer: lost("unknown_outcome"))
        XCTAssertEqual(model.notice, CloudAgentsText.unsure("Connection lost."))
        let second = await take("stop", confirm: "ends_session", on: model, client, answer: lost("unknown_outcome"))
        XCTAssertNotNil(second)
        XCTAssertNotEqual(first, second)
    }

    func testAPaidStepIsGivenUpOnlyByARefreshAfterItCannotTakeEffectAnyMore() async {
        for code in [nil, "unknown_outcome"] as [String?] {
            let phone = Phone(), client = Client(), model = await loaded(client, on: phone)
            let first = await take("wake", on: model, client, answer: lost(code))
            phone.nowMs += 44_999
            await model.refresh("s-1")
            let second = await take("wake", on: model, client, answer: lost(code))
            XCTAssertEqual(first, second)
            phone.nowMs += 45_000
            client.answers = [lost()]
            await model.refresh("s-1")
            let afterFailedRefresh = await take("wake", on: model, client, answer: lost(code))
            XCTAssertEqual(first, afterFailedRefresh)
            phone.nowMs += 45_000
            await model.refresh("s-1")
            let third = await take("wake", on: model, client, answer: lost(code))
            XCTAssertNotNil(third)
            XCTAssertNotEqual(first, third)
        }
    }

    /// The computer answers the old id with the old success, and the session may have slept again since.
    func testAHeldStepThatSucceedsShowsTheSessionAsItIsNow() async {
        let phone = Phone(), client = Client()
        _ = await take("wake", on: await loaded(client, on: phone), client, answer: lost())
        let model = await loaded(client, on: phone)
        client.answers = [.success(Golden.answer(0))]
        let before = client.sent.count
        await model.choose(CloudAgentSession.Action(action: "wake", available: true, confirm: "costs_money"), for: Self.session)
        if let prompt = model.prompt { await model.agree(to: prompt) }
        XCTAssertEqual(client.sent.dropFirst(before).map { $0.request["kind"] as? String }, ["control", "session"])
        XCTAssertEqual(client.sent.last?.request["refresh"] as? Bool, true)
        XCTAssertTrue(phone.held.steps.values.allSatisfy(\.isEmpty))
    }

    func testAnUnansweredStepOutlivesThePage() async {
        let phone = Phone(), client = Client()
        let first = await take("wake", on: await loaded(client, on: phone), client, answer: lost())
        let reopened = await take("wake", on: await loaded(client, on: phone), client, answer: lost())
        XCTAssertNotNil(first)
        XCTAssertEqual(first, reopened)
    }

    func testRaisingTheLimitSendsTheTypedAmount() async throws {
        let client = Client(), model = await loaded(client)
        _ = await take("raise_budget", on: model, client, answer: .success(Golden.answer(0)))
        let control = try XCTUnwrap(client.sent.last?.request["control"] as? [String: Any])
        XCTAssertEqual(control["maxCostCents"] as? Int, 900)
    }

    func testATypedLimitIsReadAgainstTheOldOne() async throws {
        let client = Client()
        let model = await loaded(client)
        let session = try XCTUnwrap(model.session("budget"))
        let raise = try XCTUnwrap(session.offered.first { $0.action == "raise_budget" })
        await model.choose(raise, for: session)
        let prompt = try XCTUnwrap(model.prompt)
        model.newLimit = "5"
        // The alert clears the prompt when it closes, before the button's task runs.
        model.prompt = nil
        let before = client.sent.count
        await model.agree(to: prompt)
        XCTAssertEqual(client.sent.count, before)
        XCTAssertEqual(model.notice, CloudAgentsText.limitTooLow())
    }

    func testAFailedLoadCanBeRetried() async {
        let client = Client()
        client.answers = [.failure(CloudAgentsFailure(message: "Offline."))]
        let model = await loaded(client)
        XCTAssertEqual(model.loadState, .failed("Offline."))
        await model.load()
        XCTAssertEqual(model.loadState, .loaded)
    }

    #if canImport(GoatClientCore)
    func testTheLibraryAnswersTheSharedCases() throws {
        let overview = LiveGoatCoreClientProjections.encodeJSON(Golden.fixture["overview"] as? [String: Any] ?? [:])
        for item in Golden.cases("projections") {
            let result = LiveGoatCoreClientProjections.encodeJSON(item["result"] as? [String: Any] ?? [:])
            let answer = CloudAgentsRules.core.project(result, item["overview"] as? Bool == true ? overview : "")
            let data = LiveGoatCoreClientProjections.parseJSONObject(answer)?["data"]
            XCTAssertTrue(Golden.same(data, (item["expect"] as? [String: Any])?["data"]), "\(item["name"] ?? "")")
        }
        for item in Golden.cases("requests") {
            let step = LiveGoatCoreClientProjections.encodeJSON(item["step"] as? [String: Any] ?? [:])
            let root = LiveGoatCoreClientProjections.parseJSONObject(CloudAgentsRules.core.request(step))
            let expect = item["expect"] as? [String: Any]
            XCTAssertTrue(Golden.same(root?["data"], expect?["data"]) || root?["data"] == nil && expect?["data"] == nil, step)
            XCTAssertEqual((root?["error"] as? [String: Any])?["code"] as? String, expect?["error"] as? String, step)
        }
        for item in Golden.cases("available") {
            let status = LiveGoatCoreClientProjections.encodeJSON(item["status"] as? [String: Any] ?? [:])
            XCTAssertEqual(CloudAgentsRules.core.isAvailable(status), item["expect"] as? Bool, status)
        }
        for item in Golden.cases("outcomes") {
            let outcome = CloudAgentsRules.core.stepOutcome(item["action"] as? String ?? "", item["code"] as? String, item["held"] as? String)
            XCTAssertEqual(outcome, item["expect"] as? String, "\(item)")
        }
        for item in Golden.cases("settles") {
            let settles = CloudAgentsRules.core.refreshSettles(item["outcome"] as? String ?? "", UInt64(item["waitedMs"] as? Int ?? 0))
            XCTAssertEqual(settles, item["expect"] as? Bool, "\(item)")
        }
        for item in Golden.cases("limits") {
            let cents = CloudAgentsRules.core.limitCents(item["typed"] as? String ?? "", item["current"] as? Int)
            XCTAssertEqual(cents, item["expect"] as? Int, "\(item)")
        }
    }
    #endif

    /// Opt-in evidence, as in SettingsProviderAccountsSnapshotTests.
    func testWriteCloudAgentsSnapshots() async throws {
        #if canImport(UIKit)
        guard let path = ProcessInfo.processInfo.environment["GOAT_SNAPSHOT_DIR"], !path.isEmpty else {
            throw XCTSkip("Set TEST_RUNNER_GOAT_SNAPSHOT_DIR to write evidence PNGs")
        }
        let directory = URL(fileURLWithPath: path, isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let model = await loaded(Client())
        for scheme in [ColorScheme.light, .dark] {
            let palette = GoatColorPalette.resolved(for: scheme)
            let pages: [(String, AnyView)] = [
                ("list", AnyView(CloudAgentsSheet(model: model))),
                ("session", AnyView(NavigationStack { CloudAgentSessionPage(model: model, sessionID: "running") })),
                ("limit", AnyView(NavigationStack { CloudAgentSessionPage(model: model, sessionID: "budget") })),
            ]
            for (name, page) in pages {
                let view = page.environment(\.goatPalette, palette).tint(palette.focus.color)
                let file = "ios-cloud-agents-\(name)-\(scheme == .dark ? "dark" : "light").png"
                try render(view, scheme: scheme, to: directory.appendingPathComponent(file))
            }
        }
        #else
        throw XCTSkip("Snapshot rendering needs UIKit (run on an iOS Simulator)")
        #endif
    }

    #if canImport(UIKit)
    /// Different colors in a small copy of the picture. A blank one has a single color.
    private static func colorCount(_ image: UIImage) -> Int {
        let side = 96
        var pixels = [UInt32](repeating: 0, count: side * side)
        guard let source = image.cgImage, let context = CGContext(
            data: &pixels, width: side, height: side, bitsPerComponent: 8, bytesPerRow: side * 4,
            space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
        ) else { return 0 }
        context.draw(source, in: CGRect(x: 0, y: 0, width: side, height: side))
        return Set(pixels).count
    }

    private func render(_ view: some View, scheme: ColorScheme, to url: URL) throws {
        let size = CGSize(width: 402, height: 874)
        let controller = UIHostingController(rootView: view)
        let window = UIWindow(frame: CGRect(origin: .zero, size: size))
        window.overrideUserInterfaceStyle = scheme == .dark ? .dark : .light
        window.rootViewController = controller
        window.makeKeyAndVisible()
        controller.view.layoutIfNeeded()
        RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.6))
        let format = UIGraphicsImageRendererFormat()
        format.scale = 2
        // A test without an app has no render server, so drawHierarchy would write a blank picture.
        let image = UIGraphicsImageRenderer(size: size, format: format).image { context in
            // System colors, such as the title's, follow the current traits and would take the device's.
            UITraitCollection.current = window.traitCollection
            window.layer.render(in: context.cgContext)
        }
        XCTAssertGreaterThan(Self.colorCount(image), 8, "\(url.lastPathComponent) is blank")
        try XCTUnwrap(image.pngData()).write(to: url)
        window.isHidden = true
    }
    #endif
}
