import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// The shared cases of a start (crates/goat2-client-core/tests/fixtures/cloud-agent-start.json), and rules that answer with them.
enum CloudStartGolden {
    nonisolated(unsafe) static let start = read("cloud-agent-start.json")
    nonisolated(unsafe) static let agents = read("cloud-agents.json")

    private static func read(_ name: String) -> [String: Any] {
        let repo = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent()
            .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
        let data = try? Data(contentsOf: repo.appendingPathComponent("crates/goat2-client-core/tests/fixtures/" + name))
        return data.flatMap { try? JSONSerialization.jsonObject(with: $0) as? [String: Any] } ?? [:]
    }

    static func cases(_ key: String) -> [[String: Any]] { start[key] as? [[String: Any]] ?? [] }
    static func overview(_ name: String) -> String { json((start["overviews"] as? [String: Any])?[name]) }
    static func json(_ value: Any?) -> String { LiveGoatCoreClientProjections.encodeJSON(value as? [String: Any] ?? [:]) }
    static func same(_ left: Any?, _ right: Any?) -> Bool { (left as? NSObject) == (right as? NSObject) }

    /// What a case expects, as the envelope of the library.
    static func envelope(_ expect: Any?) -> String {
        let expect = expect as? [String: Any]
        if let data = expect?["data"] { return LiveGoatCoreClientProjections.encodeJSON(["ok": true, "data": data]) }
        return LiveGoatCoreClientProjections.encodeJSON(["ok": false, "error": ["code": expect?["error"] as? String ?? "no case"]])
    }

    private static func object(_ json: String) -> [String: Any] { LiveGoatCoreClientProjections.parseJSONObject(json) ?? [:] }
    private static func isOn(_ item: [String: Any], _ json: String) -> Bool { overview(item["overview"] as? String ?? "") == json }

    static let rules = CloudStartRules(
        form: { overview, input in
            let input = object(input)
            let items = cases("forms").filter { isOn($0, overview) }
            let asked = items.first {
                let wanted = $0["input"] as? [String: Any]
                return same(wanted?["choice"] ?? [String: Any](), input["choice"]) && same(wanted?["change"], input["change"])
            }
            // The Rust replay holds that a choice alone gives the form it came from.
            let kept = input["change"] == nil ? items.first {
                same((($0["expect"] as? [String: Any])?["data"] as? [String: Any])?["choice"], input["choice"])
            } : nil
            return envelope((asked ?? kept)?["expect"])
        },
        request: { overview, step in
            // The cases leave out a value that is the default.
            let step = object(step).filter { !["refresh", "isAgreed"].contains($0.key) || $0.value as? Bool == true }
            return envelope(cases("starts").first { isOn($0, overview) && same($0["step"], step) }?["expect"])
        },
        check: { answer in
            let items = agents["preflights"] as? [[String: Any]] ?? []
            return envelope(items.first { same($0["result"], object(answer)) }?["expect"])
        },
        retry: { held, isSame in
            cases("retries").first { $0["held"] as? String == held && $0["isSame"] as? Bool == isSame }?["expect"] as? String ?? "no case"
        }
    )

    static let sessionRules = CloudAgentsRules(
        isAvailable: { _ in true },
        project: { answer, _ in
            let items = agents["projections"] as? [[String: Any]] ?? []
            return envelope(items.first { same($0["result"], object(answer)) }?["expect"])
        },
        request: { step in
            let items = agents["requests"] as? [[String: Any]] ?? []
            return envelope(items.first { same($0["step"], object(step)) }?["expect"])
        },
        stepOutcome: { _, code, held in
            cases("outcomes").first { $0["code"] as? String == code && $0["held"] as? String == held }?["expect"] as? String ?? "no case"
        },
        refreshSettles: { outcome, waited in outcome == "refused" || waited >= 45_000 },
        limitCents: { _, _ in nil }
    )

    static func check(_ index: Int) -> String { json((agents["preflights"] as? [[String: Any]])?[index]["result"]) }
    static func session() -> String { json((agents["projections"] as? [[String: Any]])?[1]["result"]) }
    static func sessions() -> String { json((agents["projections"] as? [[String: Any]])?[0]["result"]) }
}

/// A computer that answers with the shared cases.
@MainActor
final class CloudStartComputer: GoatCloudAgentsClientProtocol {
    static let ready = 0, noAccess = 2, unverified = 7

    /// The accounts as the computer knows them now.
    var accounts = "now"
    var accountsFailure: CloudAgentsFailure?
    var checks = [CloudStartComputer.ready]
    /// Runs while the computer asks the provider about a repository.
    var whileChecking: (() async -> Void)?
    /// Runs while the answer about the accounts is on its way.
    var whileReading: (() async -> Void)?
    var spawns: [Result<String, CloudAgentsFailure>] = []
    var sent: [(request: [String: Any], id: String)] = []

    var starts: [(request: [String: Any], id: String)] { sent.filter { $0.request["kind"] as? String == "spawn" } }

    nonisolated func runsCloudAgents(environmentID: String) async -> Bool { true }
    nonisolated func cloudAgentProjects(environmentID: String) async -> [CloudStartProject] {
        [CloudStartProject(id: "p-1", title: "App", repository: "github.com/acme/app"), .init(id: "p-2", title: "Website", repository: "github.com/acme/web")]
    }

    nonisolated func sendCloudAgentStep(environmentID: String, requestJSON: String, clientRequestID: String) async throws -> String {
        try await answer(LiveGoatCoreClientProjections.parseJSONObject(requestJSON) ?? [:], clientRequestID)
    }

    private func answer(_ request: [String: Any], _ id: String) async throws -> String {
        sent.append((request, id))
        switch request["kind"] as? String {
        case "overview":
            if let accountsFailure { throw accountsFailure }
            let answer = CloudStartGolden.overview(accounts), work = whileReading
            whileReading = nil
            await work?()
            return answer
        case "preflight":
            let index = checks.count > 1 ? checks.removeFirst() : checks[0]
            let work = whileChecking
            whileChecking = nil
            await work?()
            return CloudStartGolden.check(index)
        case "spawn": return try spawns.isEmpty ? CloudStartGolden.session() : spawns.removeFirst().get()
        default: return CloudStartGolden.sessions()
        }
    }
}

/// Starting a cloud session from the phone: the models and efforts of one account, and a start that never runs on another model.
@MainActor
final class CloudStartTests: XCTestCase {
    /// One run of the app.
    @MainActor
    private final class Phone {
        let held: CloudAgentsHeldSteps
        var nowMs: UInt64 = 1_000_000
        var ids: Int

        init(defaults: UserDefaults? = nil, ids: Int = 0) {
            held = CloudAgentsHeldSteps(defaults: defaults)
            self.ids = ids
        }
    }

    private static let app = CloudStartPlace(repository: "github.com/acme/app")
    private static let claude = CloudStartChoice.Account(providerId: "claudeCloud", providerInstanceId: "claude-1")
    private static let antigravity = CloudStartChoice.Account(providerId: "antigravityCloud", providerInstanceId: "antigravity")

    private func page(_ computer: CloudStartComputer, _ phone: Phone = Phone()) -> CloudAgentsModel {
        CloudAgentsModel(
            environmentID: "studio", client: computer, rules: CloudStartGolden.sessionRules, startRules: CloudStartGolden.rules,
            held: phone.held, now: { phone.nowMs },
            makeID: {
                phone.ids += 1
                return "id-\(phone.ids)"
            }
        )
    }

    private func opened(_ computer: CloudStartComputer, _ phone: Phone = Phone()) async -> CloudStartModel {
        let model = page(computer, phone).startPage()
        await model.load()
        model.message = "Fix the login test"
        return model
    }

    /// Opus 5.6 at Extra High on the Claude account, for github.com/acme/app.
    private func chosen(_ computer: CloudStartComputer, _ phone: Phone = Phone()) async -> CloudStartModel {
        let model = await opened(computer, phone)
        await model.change(.account(Self.claude))
        await model.work(in: Self.app)
        await model.change(.model("claude-opus-5-6"))
        await model.change(.effort("xhigh"))
        return model
    }

    // MARK: - Starting

    /// The accounts are read right before the start. Nothing goes out for a model or an effort that is gone, and its name is on the page.
    func testAChoiceTheAccountLostStopsTheStartAndIsNamed() async {
        for (accounts, problem, name) in [("modelLost", "model_gone", "Opus 5.6"), ("effortLost", "effort_gone", "Extra High")] {
            let computer = CloudStartComputer(), model = await chosen(computer), choice = model.form?.choice
            computer.accounts = accounts
            let session = await model.start()
            XCTAssertNil(session)
            XCTAssertTrue(computer.starts.isEmpty, accounts)
            XCTAssertEqual(model.form?.problem, problem)
            XCTAssertEqual(model.form?.choice, choice, "the choice stays in view")
            XCTAssertTrue(model.form.flatMap(CloudStartText.problem)?.contains(name) == true, accounts)
            XCTAssertFalse(model.canStart)
            await model.change(problem == "model_gone" ? .model(nil) : .effort("high"))
            XCTAssertNil(model.form?.problem)
            XCTAssertTrue(model.canStart)
        }
    }

    // MARK: - A start without an answer

    private let lost = Result<String, CloudAgentsFailure>.failure(.init(message: "Connection lost."))

    /// A start costs money, so the same one keeps its id and another one needs the person.
    func testAnUnansweredStartIsNeverSentTwice() async {
        let computer = CloudStartComputer(), phone = Phone(), model = await opened(computer, phone)
        await model.change(.account(Self.antigravity))
        computer.spawns = [lost, lost]
        _ = await model.start()
        XCTAssertEqual(model.notice, CloudStartText.unsure("Connection lost."))
        _ = await model.start()
        XCTAssertEqual(Set(computer.starts.map(\.id)).count, 1)
        await model.change(.model("gemini-4-neon"))
        _ = await model.start()
        XCTAssertTrue(model.asksForAnother)
        XCTAssertEqual(computer.starts.count, 2)
        let session = await model.start(isAnother: true)
        XCTAssertNotNil(session)
        XCTAssertEqual(Set(computer.starts.map(\.id)).count, 2)
        XCTAssertNil(phone.held.start(of: "studio"))
    }

    func testAnUnknownStartAsksBeforeTheSameRequestToo() async {
        let computer = CloudStartComputer(), model = await opened(computer)
        await model.change(.account(Self.antigravity))
        computer.spawns = [.failure(.init(message: "Not known.", code: "unknown_outcome"))]
        _ = await model.start()
        _ = await model.start()
        XCTAssertTrue(model.asksForAnother)
        XCTAssertEqual(computer.starts.count, 1)
    }

    func testARefusedStartCanBeSentAgain() async {
        let computer = CloudStartComputer(), model = await opened(computer)
        await model.change(.account(Self.antigravity))
        computer.spawns = [.failure(.init(message: "The account is paused.", code: "failed_precondition"))]
        _ = await model.start()
        XCTAssertEqual(model.notice, "The account is paused.")
        _ = await model.start()
        XCTAssertEqual(Set(computer.starts.map(\.id)).count, 2)
        XCTAssertFalse(model.asksForAnother)
    }

    func testAnUnansweredStartIsKnownAfterTheAppRestarts() async throws {
        let name = "cloud-open-start-test", defaults = try XCTUnwrap(UserDefaults(suiteName: name))
        defaults.removePersistentDomain(forName: name)
        defer { defaults.removePersistentDomain(forName: name) }
        let computer = CloudStartComputer(), before = await opened(computer, Phone(defaults: defaults))
        await before.change(.account(Self.antigravity))
        computer.spawns = [lost, lost]
        _ = await before.start()
        XCTAssertFalse("\(defaults.persistentDomain(forName: name) ?? [:])".contains("login"), "the task stays off the disk")

        let model = await opened(computer, Phone(defaults: defaults, ids: 100))
        await model.change(.account(Self.antigravity))
        _ = await model.start()
        XCTAssertEqual(Set(computer.starts.map(\.id)).count, 1, "the same start keeps its id")
        await model.change(.model("gemini-4-neon"))
        _ = await model.start()
        XCTAssertTrue(model.asksForAnother)
        _ = await model.start(isAnother: true)
        XCTAssertNil(CloudAgentsHeldSteps(defaults: defaults).start(of: "studio"))
    }

    // MARK: - Words

    private static func choice(_ item: [String: Any]) -> CloudStartChoice {
        let choice = ((item["expect"] as? [String: Any])?["data"] as? [String: Any])?["choice"] as? [String: Any] ?? [:]
        return (try? JSONDecoder().decode(CloudStartChoice.self, from: JSONSerialization.data(withJSONObject: choice))) ?? CloudStartChoice()
    }

    #if canImport(GoatClientCore)
    func testTheLibraryAnswersTheSharedCases() {
        let rules = CloudStartRules.core
        func check(_ answer: String, _ item: [String: Any]) {
            let root = LiveGoatCoreClientProjections.parseJSONObject(answer), expect = item["expect"] as? [String: Any]
            XCTAssertTrue(CloudStartGolden.same(root?["data"], expect?["data"]), "\(item["name"] ?? "")")
            XCTAssertEqual((root?["error"] as? [String: Any])?["code"] as? String, expect?["error"] as? String, "\(item["name"] ?? "")")
        }
        for item in CloudStartGolden.cases("forms") {
            check(rules.form(CloudStartGolden.overview(item["overview"] as? String ?? ""), CloudStartGolden.json(item["input"])), item)
        }
        for item in CloudStartGolden.cases("starts") {
            check(rules.request(CloudStartGolden.overview(item["overview"] as? String ?? ""), CloudStartGolden.json(item["step"])), item)
        }
        for item in CloudStartGolden.cases("retries") {
            XCTAssertEqual(rules.retry(item["held"] as? String, item["isSame"] as? Bool ?? false), item["expect"] as? String)
        }
        for item in CloudStartGolden.cases("outcomes") {
            let outcome = CloudAgentsRules.core.stepOutcome("start", item["code"] as? String, item["held"] as? String)
            XCTAssertEqual(outcome, item["expect"] as? String, "\(item)")
        }
        for item in CloudStartGolden.agents["preflights"] as? [[String: Any]] ?? [] {
            check(rules.check(CloudStartGolden.json(item["result"])), item)
        }
    }
    #endif
}
