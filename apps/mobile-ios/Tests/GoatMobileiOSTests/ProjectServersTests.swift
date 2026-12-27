import XCTest
@testable import GoatMobileiOSCore

/// The shared cases, and rules that answer with them.
private enum Golden {
    nonisolated(unsafe) static let fixture: [String: Any] = {
        let repo = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent()
            .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
        let file = repo.appendingPathComponent("crates/goat2-client-core/tests/fixtures/project-servers.json")
        guard let data = try? Data(contentsOf: file) else { return [:] }
        return (try? JSONSerialization.jsonObject(with: data)) as? [String: Any] ?? [:]
    }()

    static func cases(_ key: String) -> [[String: Any]] { fixture[key] as? [[String: Any]] ?? [] }

    static func same(_ left: Any?, _ right: Any?) -> Bool { (left as? NSObject)?.isEqual(right as? NSObject) == true }

    private static func envelope(_ item: [String: Any]?) -> String {
        guard let data = (item?["expect"] as? [String: Any])?["data"] else { return #"{"ok":false,"error":{"code":"refused"}}"# }
        return LiveGoatCoreClientProjections.encodeJSON(["ok": true, "data": data])
    }

    private static func find(_ key: String, _ input: String, _ json: String) -> [String: Any]? {
        let value = LiveGoatCoreClientProjections.parseJSONObject(json)
        return cases(key).first { same($0[input], value) }
    }

    /// Answers with the shared cases, and with nothing for an input that is not one of them.
    static let rules = ProjectServersRules(
        isAvailable: { find("available", "status", $0)?["expect"] as? Bool ?? false },
        request: { envelope(find("requests", "step", $0)) },
        project: { reply, access in
            let reply = LiveGoatCoreClientProjections.parseJSONObject(reply)
            return envelope(cases("projections").first { item in
                let wanted = item["access"] as? [String: Any]
                return same(item["reply"], reply) && wanted?["canOperate"] as? Bool == access.canOperate
                    && wanted?["canWriteSettings"] as? Bool == access.canWriteSettings
            })
        },
        logs: { envelope(find("logs", "reply", $0)) },
        failure: { code in cases("failures").first { $0["code"] as? String == code }?["expect"] as? String ?? "no case" }
    )

    static func reply(_ key: String, _ name: String) -> Result<String, ProjectServersFailure> {
        let item = cases(key).first { $0["name"] as? String == name }
        return .success(LiveGoatCoreClientProjections.encodeJSON(item?["reply"] as? [String: Any] ?? [:]))
    }
}

/// Local servers in Project overview. The rules are the shared core's: these tests give the page the core's own answers
/// (crates/goat2-client-core/tests/fixtures/project-servers.json), and run the same cases through the library when a build has it.
@MainActor
final class ProjectServersTests: XCTestCase {
    /// Answers a list with `list`, logs with `logs`, and any other step with `step`.
    private final class Computer: GoatProjectServersClientProtocol, @unchecked Sendable {
        var list = Golden.reply("projections", "every status")
        var logs = Golden.reply("logs", "plain")
        var step: Result<String, ProjectServersFailure> = .success(#"{"servers":[]}"#)
        var sent: [(step: String, params: [String: Any])] = []
        var ids: [String] = []
        /// Runs once, while the next list is on its way.
        var duringList: (@Sendable () async -> Void)?

        func runsProjectServers(environmentID: String) async -> Bool { true }

        func sendProjectServerCommand(environmentID: String, command: ProjectServerCommand, clientRequestID: String) async throws -> String {
            let name = command.method.replacingOccurrences(of: "project_server_", with: "")
            sent.append((name, LiveGoatCoreClientProjections.parseJSONObject(command.paramsJSON) ?? [:]))
            ids.append(clientRequestID)
            if name == "list", let run = duringList {
                duringList = nil
                await run()
            }
            return try (name == "list" ? list : name == "logs" ? logs : step).get()
        }

        var steps: [String] { sent.map(\.step) }
    }

    private static let full = ProjectServersAccess(canOperate: true, canWriteSettings: true)

    private func loaded(_ computer: Computer, access: ProjectServersAccess = ProjectServersTests.full) async -> ProjectServersModel {
        let model = ProjectServersModel(environmentID: "studio", projectID: "prj_1", client: computer, rules: Golden.rules)
        await model.load(access: access)
        return model
    }

    private func server(_ model: ProjectServersModel, _ id: String = "srv_web") throws -> ProjectServerItem {
        try XCTUnwrap(model.page?.servers.first { $0.id == id })
    }

    private func choose(_ name: String, on model: ProjectServersModel, _ id: String = "srv_web") async throws {
        let server = try server(model, id)
        await model.choose(try XCTUnwrap(server.action(name)), for: server)
    }

    func testThePageShowsEveryServerAsTheCoreSays() async throws {
        let computer = Computer(), model = await loaded(computer)
        let page = try XCTUnwrap(model.page)
        XCTAssertEqual(page.active, 3)
        XCTAssertTrue(page.canStopAll)
        XCTAssertEqual(page.servers.map(\.status), ["running", "starting", "running", "crashed", "stopped", "stopped"])
        XCTAssertEqual(page.servers.map(\.exitCode), [nil, nil, nil, 3, nil, nil])
        XCTAssertEqual(page.servers.filter(\.keepRunning).map(\.id), ["srv_kept"])
        XCTAssertEqual(computer.sent.first?.params["projectId"] as? String, "prj_1")
    }

    /// A code of the core without words would show nothing, or a wrong state.
    func testEveryCodeOfTheCoreHasItsOwnWords() {
        let states = ["starting", "running", "stopped", "crashed", "unknown"].map(ProjectServersText.status)
        XCTAssertEqual(Set(states).count, states.count)
        let reasons = [
            "exited", "idle_timeout", "loopback_unverified", "loopback_violation", "memory_limit_exceeded", "signaled", "start_failed",
            "terminal_lost", "other",
        ].compactMap { ProjectServersText.reason($0, exitCode: nil) }
        XCTAssertEqual(Set(reasons).count, 9)
        XCTAssertEqual(ProjectServersText.reason("exited", exitCode: 3)?.contains("3"), true)
        XCTAssertNil(ProjectServersText.reason(nil, exitCode: nil))
    }

    func testAStepIsSentAndTheListIsReadAgain() async throws {
        let computer = Computer(), model = await loaded(computer)
        await model.show("srv_web")
        XCTAssertEqual(model.output?.text, "ready\nGET /")
        computer.sent = []
        try await choose("stop", on: model)
        XCTAssertEqual(computer.steps, ["action", "list", "logs"])
        XCTAssertEqual(computer.sent.first?.params["action"] as? String, "stop")
        XCTAssertFalse(model.isBusy)
        XCTAssertEqual(Set(computer.ids).count, computer.ids.count)
    }

    func testAStepThatIsNotAvailableIsNotSent() async throws {
        let computer = Computer(), model = await loaded(computer)
        try await choose("open", on: model, "srv_kept")
        try await choose("stop", on: model, "srv_crash")
        XCTAssertEqual(computer.steps, ["list"])
    }

    func testRemovingAsksFirstAndClosesTheServer() async throws {
        let computer = Computer(), model = await loaded(computer)
        await model.show("srv_web")
        computer.sent = []
        try await choose("remove", on: model)
        let prompt = try XCTUnwrap(model.prompt)
        guard case .remove(_, let confirm) = prompt else { return XCTFail("no question") }
        XCTAssertEqual(confirm, "stops_and_removes")
        XCTAssertTrue(computer.sent.isEmpty)
        // The alert clears the prompt when it closes, before the button's task runs.
        model.prompt = nil
        computer.list = Golden.reply("projections", "no servers")
        await model.agree(to: prompt)
        XCTAssertEqual(computer.steps, ["action", "list"])
        XCTAssertEqual(computer.sent.first?.params["action"] as? String, "remove")
        XCTAssertNil(model.openID)
        XCTAssertEqual(model.page?.servers.isEmpty, true)
    }

    func testKeepingAServerOnAsksFirst() async throws {
        let computer = Computer(), model = await loaded(computer)
        computer.sent = []
        await model.setKeepRunning(true, for: try server(model))
        XCTAssertTrue(computer.sent.isEmpty)
        let prompt = try XCTUnwrap(model.prompt)
        XCTAssertEqual(prompt, .keep(try server(model)))
        await model.agree(to: prompt)
        XCTAssertEqual(computer.steps, ["set_keep_running", "list"])
        XCTAssertEqual(computer.sent.first?.params["keepRunning"] as? Bool, true)
    }

    func testAPhoneThatMayOnlyReadSendsNoStep() async throws {
        let computer = Computer()
        computer.list = Golden.reply("projections", "a phone that may only read")
        let model = await loaded(computer, access: ProjectServersAccess(canOperate: false, canWriteSettings: true))
        XCTAssertEqual(model.page?.readOnly, true)
        for name in ["open", "restart", "stop", "remove"] { try await choose(name, on: model) }
        await model.setKeepRunning(true, for: try server(model))
        model.stopAll()
        XCTAssertNil(model.prompt)
        XCTAssertEqual(computer.steps, ["list"])
    }

    func testStoppingAllAsksFirstAndNamesTheProject() async {
        let computer = Computer(), model = await loaded(computer)
        model.stopAll()
        XCTAssertEqual(model.prompt, .stopAll)
        computer.sent = []
        await model.agree(to: .stopAll)
        XCTAssertEqual(computer.steps, ["stop_all", "list"])
        XCTAssertEqual(computer.sent.first?.params["projectId"] as? String, "prj_1")
    }

    /// A restart can stop the server and then fail, so the page shows both what went wrong and where things stand.
    func testAFailedStepKeepsItsMessageAndTheListIsReadAgain() async throws {
        let message = "No port is free."
        let shown: [(String?, String)] = [
            ("failed_precondition", message), ("permission_denied", message), ("outcome_unknown", ProjectServersText.unsure(message)),
            (nil, ProjectServersText.unsure(message)), ("not_found", ProjectServersText.gone()),
        ]
        for (code, problem) in shown {
            let computer = Computer(), model = await loaded(computer)
            computer.sent = []
            computer.step = .failure(.init(message: message, code: code))
            computer.list = Golden.reply("projections", "no servers")
            try await choose("restart", on: model)
            XCTAssertEqual(model.problem, problem, code ?? "no answer")
            XCTAssertEqual(computer.steps, ["action", "list"])
            XCTAssertEqual(model.page?.servers.isEmpty, true)
            XCTAssertFalse(model.isHidden)
        }
    }

    /// A changed permission or a reconnect reads the list while a step is under way.
    func testAnotherReadingNeitherHidesWhatWentWrongNorEndsTheStepEarly() async throws {
        let computer = Computer(), model = await loaded(computer)
        computer.sent = []
        computer.step = .failure(.init(message: "No port is free.", code: "failed_precondition"))
        computer.duringList = {
            await model.load()
            let isBusy = await model.isBusy
            XCTAssertTrue(isBusy)
        }
        try await choose("restart", on: model)
        XCTAssertEqual(computer.steps, ["action", "list", "list", "list"])
        XCTAssertEqual(model.problem, "No port is free.")
        XCTAssertFalse(model.isBusy)
        await model.refresh()
        XCTAssertNil(model.problem)
    }

    func testAComputerThatDoesNotLetThisPhoneSeeThemShowsNothing() async {
        let computer = Computer(), servers = computer.list
        computer.list = .failure(.init(message: "Not allowed.", code: "permission_denied"))
        let model = await loaded(computer)
        XCTAssertTrue(model.isHidden)
        computer.list = servers
        await model.load()
        XCTAssertFalse(model.isHidden)
        XCTAssertNil(model.problem)
    }

    func testAFailedLoadCanBeRetriedAndKeepsWhatWasShown() async {
        let computer = Computer(), servers = computer.list
        computer.list = .failure(.init(message: "Offline."))
        let model = await loaded(computer)
        XCTAssertNil(model.page)
        XCTAssertEqual(model.problem, ProjectServersText.unsure("Offline."))
        computer.list = servers
        await model.load()
        XCTAssertNil(model.problem)
        computer.list = .success("{}")
        await model.load()
        XCTAssertEqual(model.problem, ProjectServersText.unreadable())
        XCTAssertEqual(model.page?.servers.count, 6)
    }

    func testStartingTheIdleTimeAgainIsConfirmedOnThePage() async throws {
        let computer = Computer(), model = await loaded(computer)
        await model.show("srv_web")
        try await choose("open", on: model)
        XCTAssertTrue(model.isIdleReset)
        computer.step = .failure(.init(message: "Offline."))
        try await choose("open", on: model)
        XCTAssertFalse(model.isIdleReset)
    }

    /// With the library the answer is the core's. Without it no machine has servers.
    func testTheHostStatusSaysWhetherAMachineHasThem() {
        let catalog = LiveGoatCoreClientFrames().catalog
        let hasLibrary = ProjectServersRules.core.isAvailable(#"{"projectServers":true}"#)
        catalog.updateRemoteCapabilitiesFromHostStatus(["type": "host_status", "projectServers": true], environmentID: "studio")
        XCTAssertEqual(catalog.runsProjectServers(environmentID: "studio"), hasLibrary)
        catalog.clearEnvironment("studio")
        XCTAssertFalse(catalog.runsProjectServers(environmentID: "studio"))
    }

    #if canImport(GoatClientCore)
    func testTheLibraryAnswersTheSharedCases() throws {
        let json = { (value: Any?) in LiveGoatCoreClientProjections.encodeJSON(value as? [String: Any] ?? [:]) }
        func check(_ answer: String, _ item: [String: Any]) {
            let root = LiveGoatCoreClientProjections.parseJSONObject(answer), expect = item["expect"] as? [String: Any]
            XCTAssertTrue(Golden.same(root?["data"], expect?["data"]) || root?["data"] == nil && expect?["data"] == nil, "\(item)")
            XCTAssertEqual((root?["error"] as? [String: Any])?["code"] as? String, expect?["error"] as? String, "\(item)")
        }
        let core = ProjectServersRules.core
        for item in Golden.cases("requests") { check(core.request(json(item["step"])), item) }
        for item in Golden.cases("projections") {
            let access = try XCTUnwrap(item["access"] as? [String: Bool])
            check(core.project(json(item["reply"]), ProjectServersAccess(
                canOperate: access["canOperate"] == true, canWriteSettings: access["canWriteSettings"] == true
            )), item)
        }
        for item in Golden.cases("logs") { check(core.logs(json(item["reply"])), item) }
        for item in Golden.cases("available") { XCTAssertEqual(core.isAvailable(json(item["status"])), item["expect"] as? Bool, "\(item)") }
        for item in Golden.cases("failures") { XCTAssertEqual(core.failure(item["code"] as? String), item["expect"] as? String, "\(item)") }
    }
    #endif
}
