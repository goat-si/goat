import XCTest
@testable import GoatMobileiOSCore

@MainActor
final class SecretProvidersTests: XCTestCase {
    private static let repoRoot = (0..<5).reduce(URL(fileURLWithPath: #filePath).resolvingSymlinksInPath()) { url, _ in url.deletingLastPathComponent() }
    private let work = OnePasswordAccount(id: "work", label: "Work", account: "team.1password.com", vault: "Dev")
    private let home = OnePasswordAccount(id: "home", account: "my.1password.com")

    private func model(_ answers: @escaping (SecretProvidersCall) throws -> SecretProvidersReply) -> (SecretProvidersViewModel, () -> [SecretProvidersCall]) {
        final class Log { var calls: [SecretProvidersCall] = [] }
        let log = Log()
        return (SecretProvidersViewModel(machine: "Studio") { log.calls.append($0); return try answers($0) }, { log.calls })
    }

    func testRequestsAndRepliesMatchTheContract() throws {
        func fixture(_ kind: String, _ name: String) throws -> NSDictionary {
            let url = Self.repoRoot.appendingPathComponent("crates/goat2-contracts/tests/fixtures/\(kind)/\(name).json")
            return try XCTUnwrap(JSONSerialization.jsonObject(with: Data(contentsOf: url)) as? NSDictionary)
        }
        XCTAssertEqual(SecretProvidersCall.list.wire as NSDictionary, try fixture("secret_providers_request", "list"))
        XCTAssertEqual(SecretProvidersCall.remove(id: "work", revision: "abc", inUseConfirmed: true).wire as NSDictionary, try fixture("secret_providers_request", "remove"))
        XCTAssertEqual(SecretProvidersCall.test(id: "work").wire as NSDictionary, try fixture("secret_providers_request", "test"))
        XCTAssertEqual(SecretProvidersCall.whereUsed(id: "work").wire as NSDictionary, try fixture("secret_providers_request", "where_used"))
        XCTAssertEqual((SecretProvidersCall.set(home, revision: "r").wire["account"] as? [String: String]), ["id": "home", "account": "my.1password.com"], "empty fields stay out")
        let raw = LiveGoatCoreClientProjections.encodeJSON(["secretProviders": try fixture("secret_providers_reply", "basic")])
        let reply = try XCTUnwrap(SecretProvidersReply.parse(raw))
        XCTAssertEqual(reply, SecretProvidersReply(revision: "abc", accounts: [OnePasswordAccount(id: "work", account: "team.1password.com")],
                                                   uses: [OnePasswordUse(kind: .project, name: "Shop")], test: .ok))
        let later = SecretProvidersReply.parse(#"{"secretProviders":{"revision":"a","accounts":[],"uses":[{"kind":"spaceship","name":"X"}],"test":"new_result"}}"#)
        XCTAssertEqual(later?.uses, [OnePasswordUse(kind: .other, name: "X")])
        XCTAssertEqual(later.flatMap { $0.uses?.first }.map(SecretProvidersL10n.use), "X", "an unknown place keeps a neutral label")
        XCTAssertEqual(later?.test, .failed)
        XCTAssertNil(SecretProvidersReply.parse("{}"))
    }

    func testAnAccountInUseNeedsASecondYes() async {
        var accounts = [work, home]
        let (model, calls) = model { call in
            switch call {
            case .remove(let id, _, false): return SecretProvidersReply(revision: "1", accounts: accounts, uses: [OnePasswordUse(kind: .project, name: id)])
            case .remove(let id, _, true): accounts.removeAll { $0.id == id }
            default: break
            }
            return SecretProvidersReply(revision: "1", accounts: accounts)
        }
        await model.load()
        let removed = await model.remove(work)
        XCTAssertFalse(removed)
        XCTAssertEqual(model.pendingRemoval?.uses, [OnePasswordUse(kind: .project, name: "work")])
        XCTAssertEqual(model.accounts.count, 2, "nothing was removed yet")
        XCTAssertNil(model.problem)
        let confirmed = await model.remove(work, inUseConfirmed: true)
        XCTAssertTrue(confirmed)
        XCTAssertNil(model.pendingRemoval)
        XCTAssertEqual(model.accounts, [home])
        XCTAssertEqual(calls().suffix(2), [.remove(id: "work", revision: "1", inUseConfirmed: false), .remove(id: "work", revision: "1", inUseConfirmed: true)])
    }

    func testAnUnusedAccountIsRemovedAtOnce() async {
        let (model, _) = model { call in
            if case .remove = call { return SecretProvidersReply(revision: "2", accounts: []) }
            return SecretProvidersReply(revision: "1", accounts: [self.home])
        }
        await model.load()
        let removed = await model.remove(home)
        XCTAssertTrue(removed)
        XCTAssertNil(model.pendingRemoval)
    }

    func testAConflictShowsTheNewListAndKeepsTheEdit() async {
        var revision = "1"
        let (model, calls) = model { call in
            if case .set(_, "1") = call { revision = "2"; throw LiveStructuredRPCError(reason: "accounts_changed", message: "x") }
            return SecretProvidersReply(revision: revision, accounts: revision == "1" ? [self.home] : [self.home, self.work])
        }
        await model.load()
        let saved = await model.save(home)
        XCTAssertFalse(saved)
        XCTAssertEqual(model.problem, .changed)
        XCTAssertEqual(model.accounts.count, 2)
        let again = await model.save(home)
        XCTAssertTrue(again)
        XCTAssertEqual(calls().last, .set(home, revision: "2"))
        XCTAssertNil(model.problem)
    }

    func testATestShowsItsResultAndEveryReasonHasBothLanguages() async {
        let (model, _) = model { call in
            var reply = SecretProvidersReply(revision: "1", accounts: [self.work])
            if case .test = call { reply.test = .signedOut }
            return reply
        }
        await model.load()
        await model.test(work)
        XCTAssertEqual(model.tests["work"], .signedOut)
        XCTAssertNil(model.testingID)
        XCTAssertEqual(Set(OnePasswordTestResult.allCases.map(SecretProvidersL10n.test)).count, OnePasswordTestResult.allCases.count)
    }

    func testHostRefusalsBecomeClearProblems() {
        for (reason, problem) in [("accounts_changed", SecretProvidersProblem.changed), ("name_taken", .nameTaken), ("accounts_damaged", .damagedFile),
                                  ("invalid_id", .invalidID), ("invalid_account", .invalidAccount), ("invalid_vault", .invalidVault), ("invalid_label", .invalidLabel),
                                  ("not_allowed", .notAllowed), ("remote_outdated", .notSupported), ("internal", .failed)] {
            XCTAssertEqual(SecretProvidersProblem(LiveStructuredRPCError(reason: reason, message: "raw")), problem)
            XCTAssertFalse(SecretProvidersL10n.problem(problem, machine: "Studio").contains("raw"))
        }
        XCTAssertEqual(SecretProvidersProblem(GoatCoreError.environmentOffline(environmentID: "x")), .offline)
    }

    func testAMachineThatDoesNotOfferItIsNotAsked() async throws {
        let world = SealedWorld()
        XCTAssertFalse(world.client.canLoadSecretProviders(at: .machine(world.hub)))
        do { _ = try await world.client.secretProviders(.list, at: .machine(world.hub)); XCTFail("asked") }
        catch { XCTAssertEqual(error as? SecretProvidersProblem, .notSupported) }
        XCTAssertTrue(world.sent("secret_providers").isEmpty)
        SecretIntakeCapability.shared.record(["type": "host_status", "secretProviders": true], environmentID: world.hub)
        world.bridge.rpcStructuredResponder = { _, _ in (true, #"{"secretProviders":{"revision":"1","accounts":[]}}"#, nil, nil) }
        _ = try await world.client.secretProviders(.list, at: .machine(world.hub))
        // The accounts of the machine behind the hub.
        _ = try await world.client.secretProviders(.list, at: .thread(world.threadID))
        XCTAssertEqual(world.sent("secret_providers").map { $0.contains(world.mac) }, [false, true])
    }

    func testATypedReferenceNamesOneAccount() {
        XCTAssertEqual(SecretReferenceAccounts.notReported.provider(chosen: nil), "1password")
        XCTAssertNil(SecretReferenceAccounts.loading.provider(chosen: "work"))
        XCTAssertNil(SecretReferenceAccounts.list([]).provider(chosen: nil))
        XCTAssertEqual(SecretReferenceAccounts.list([work]).provider(chosen: nil), "work")
        XCTAssertNil(SecretReferenceAccounts.list([work, home]).provider(chosen: nil), "several accounts need a choice")
        XCTAssertEqual(SecretReferenceAccounts.list([work, home]).provider(chosen: "home"), "home")
        XCTAssertNil(SecretReferenceAccounts.list([work, home]).provider(chosen: "gone"))
        XCTAssertEqual(ComposerAddSecretSheet.moved("", from: nil, to: work), "op://Dev/")
        XCTAssertEqual(ComposerAddSecretSheet.moved("op://Dev/", from: work, to: home), "")
        XCTAssertEqual(ComposerAddSecretSheet.moved("op://Dev/npm/token", from: work, to: home), "op://Dev/npm/token", "typed text stays")
    }

    func testThePageHasARoute() {
        XCTAssertEqual(SettingsRouteName.settingsSecretProviders.linkingPath, GoatRouteName.settingsSecretProviders.linkingPath)
        XCTAssertEqual(SettingsRouteName.settingsSecretProviders.owner, .page)
        let route = GoatRoute(settings: SettingsRouteRequest(.settingsSecretProviders, params: ["environmentId": "m"]))
        XCTAssertEqual(route.flatMap(SettingsRouteRequest.init(route:))?.params, ["environmentId": "m"])
    }
}
