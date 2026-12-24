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
        isDefinite: { code in cases("refusals").first { $0["code"] as? String == code }?["expect"] as? Bool ?? false },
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

    private func loaded(_ client: Client) async -> CloudAgentsModel {
        var next = 0
        let model = CloudAgentsModel(environmentID: "studio", client: client, rules: Golden.rules) {
            next += 1
            return "id-\(next)"
        }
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
    private func step(_ action: String, confirm: String?, results: [Result<String, CloudAgentsFailure>]) async -> (CloudAgentsModel, Client) {
        let client = Client()
        let model = await loaded(client)
        client.sent = []
        client.answers = results
        let shown = CloudAgentSession(
            id: "s-1", providerId: "devinCloud", accountName: nil, title: nil, repository: nil, branch: nil, message: nil,
            badge: .init(key: "sleeping", tone: "quiet"), notice: nil, url: nil, pullRequestUrl: nil, spentCents: nil, maxCostCents: 500,
            actions: [], updatedAt: ""
        )
        let chosen = CloudAgentSession.Action(action: action, available: true, confirm: confirm)
        for _ in results {
            await model.choose(chosen, for: shown)
            if let prompt = model.prompt {
                model.newLimit = "9"
                await model.agree(to: prompt)
            }
        }
        return (model, client)
    }

    func testAnUnansweredStepIsSentAgainWithTheSameRequestID() async {
        let lost = CloudAgentsFailure(message: "Connection lost.", isDefinite: false)
        let (model, client) = await step("wake", confirm: "costs_money", results: [.failure(lost), .failure(lost)])
        XCTAssertEqual(client.sent.count, 2)
        XCTAssertEqual(Set(client.sent.map(\.id)).count, 1)
        XCTAssertEqual(model.notice, CloudAgentsText.unsure("Connection lost."))
    }

    func testARefusedStepGetsANewRequestID() async {
        let refused = CloudAgentsFailure(message: "The account is paused.", isDefinite: true)
        let (model, client) = await step("sleep", confirm: nil, results: [.failure(refused), .failure(refused)])
        XCTAssertEqual(Set(client.sent.map(\.id)).count, 2)
        XCTAssertEqual(model.notice, "The account is paused.")
    }

    func testRaisingTheLimitSendsTheTypedAmount() async throws {
        let (_, client) = await step("raise_budget", confirm: "costs_money", results: [.success(Golden.answer(0))])
        let control = try XCTUnwrap(client.sent.first?.request["control"] as? [String: Any])
        XCTAssertEqual(control["maxCostCents"] as? Int, 900)
    }

    func testATypedLimitIsReadAgainstTheOldOne() async throws {
        let client = Client()
        let model = await loaded(client)
        let session = try XCTUnwrap(model.session("budget"))
        let raise = try XCTUnwrap(session.offered.first { $0.action == "raise_budget" })
        await model.choose(raise, for: session)
        let prompt = try XCTUnwrap(model.prompt)
        model.newLimit = "5.01"
        XCTAssertEqual(model.newLimitCents, 501)
        model.newLimit = "5"
        XCTAssertNil(model.newLimitCents)
        let before = client.sent.count
        await model.agree(to: prompt)
        XCTAssertEqual(client.sent.count, before)
        XCTAssertEqual(model.notice, CloudAgentsText.limitTooLow())
    }

    func testAFailedLoadCanBeRetried() async {
        let client = Client()
        client.answers = [.failure(CloudAgentsFailure(message: "Offline.", isDefinite: false))]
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
        for item in Golden.cases("refusals") {
            XCTAssertEqual(CloudAgentsRules.core.isDefinite(item["code"] as? String), item["expect"] as? Bool, "\(item)")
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
