import Foundation
import Testing
@testable import GoatMobileiOSCore

@MainActor
private final class AccountSource: SettingsProviderConfigurationServing {
    var environment: SettingsProviderEnvironment
    var mutations: [SettingsProviderInstanceMutation] = []
    var accents: [String: String?] = [:]
    /// The computer does the work and its answer is lost.
    var losesAnswer = false
    var conflictOnce = false
    var replaySucceeds = false
    var losesConflict = false
    var conflictsRemaining = 0
    var refusal: LiveStructuredRPCError?
    init(_ environment: SettingsProviderEnvironment) { self.environment = environment }
    func load(environmentID: String) async throws -> SettingsProviderEnvironment { environment }
    func mutate(environmentID: String, mutation: SettingsProviderInstanceMutation) async throws -> SettingsProviderEnvironment {
        mutations.append(mutation)
        if let refusal { throw refusal }
        if conflictsRemaining > 0 { conflictsRemaining -= 1; throw LiveStructuredRPCError(reason: "instance_exists", message: "Account already exists") }
        if losesConflict, case let .create(id, _, _) = mutation {
            losesConflict = false; conflictOnce = true
            environment.providers.append(SettingsProviderAccount(instanceID: id, driver: "codex", displayName: nil, enabled: true, installed: true,
                authStatus: "unknown", authType: nil, email: nil, canLogout: nil, canAuthenticate: true, documentationURL: nil, modelRoute: nil))
            throw GoatCoreError.rpcFailure(message: "timed out")
        }
        if conflictOnce, case let .create(id, _, _) = mutation {
            conflictOnce = false
            if !environment.providers.contains(where: { $0.instanceID == id }) {
                environment.providers.append(SettingsProviderAccount(instanceID: id, driver: "codex", displayName: nil, enabled: true, installed: true,
                    authStatus: "unknown", authType: nil, email: nil, canLogout: nil, canAuthenticate: true, documentationURL: nil, modelRoute: nil))
            }
            throw LiveStructuredRPCError(reason: "instance_exists", message: "Account already exists")
        }
        if replaySucceeds { return environment }
        if losesAnswer, case let .create(id, .object(fields), _) = mutation, case let .string(driver)? = fields["driver"] {
            let name = fields["displayName"].flatMap { value in
                if case let .string(text) = value { return text }
                return nil
            }
            environment.providers.append(SettingsProviderAccount(instanceID: id, driver: driver, displayName: name, enabled: true, installed: true,
                authStatus: "unknown", authType: nil, email: nil, canLogout: nil, canAuthenticate: true, documentationURL: nil, modelRoute: nil))
            throw GoatCoreError.rpcFailure(message: "timed out")
        }
        return environment
    }
    func refresh(environmentID: String, instanceID: String) async throws -> SettingsProviderEnvironment { environment }
    func setAccent(environmentID: String, instanceID: String, accentColor: String?) async throws { accents[instanceID] = accentColor }
}

/// Adding, editing and removing an account of each provider with separate sign-ins.
@MainActor
@Suite("Provider accounts in Settings")
struct SettingsProviderMultiAccountTests {
    nonisolated static let drivers = ["codex", "claudeAgent", "antigravity", "grok"]

    private func account(_ id: String, _ driver: String, name: String? = nil, accountName: String? = nil, enabled: Bool = true, installed: Bool = true,
                         accent: String? = nil, keys: [String] = []) -> SettingsProviderAccount {
        SettingsProviderAccount(instanceID: id, driver: driver, displayName: name, enabled: enabled, installed: installed,
            authStatus: "authenticated", authType: nil, email: "bob@example.org", canLogout: nil, canAuthenticate: false,
            documentationURL: nil, modelRoute: nil, accountName: accountName, accentColor: accent, configuredKeys: keys)
    }

    private func environment(_ driver: String, writable: Bool = true, keys: [String] = []) -> SettingsProviderEnvironment {
        SettingsProviderEnvironment(id: "mac", label: "Mac", canManageProviders: writable, canMutateProviderInstance: writable,
            canRefreshProviders: true, canRemoveAuthMethod: false, supportsProviderInstancePreconditions: false,
            providerInstances: [
                driver: .object(["driver": .string(driver), "enabled": .bool(true)]),
                "\(driver)_work": .object(["driver": .string(driver), "enabled": .bool(true), "displayName": .string("Work")]),
            ],
            providers: [account(driver, driver), account("\(driver)_work", driver, name: "Work", accent: "#DB2777", keys: keys)])
    }

    @Test(arguments: drivers) func addsAnAccount(driver: String) async throws {
        let source = AccountSource(environment(driver))
        var created: String?
        let model = SettingsAddProviderAccountModel(environment: source.environment, driver: driver, source: source, onCreated: { created = $0 }, onChange: {})
        await model.save()
        guard case let .create(id, instance, _)? = source.mutations.first, case let .object(fields) = instance else { Issue.record("Expected create"); return }
        #expect(id == "\(driver)-2", "an id in use is never reused")
        #expect(fields == ["driver": .string(driver), "enabled": .bool(true)])
        #expect(source.accents[id] == nil)
        #expect(created == id, "sign-in opens on the new account")
    }

    @Test(arguments: drivers) func typedNameIsOptionalButStillWins(driver: String) async throws {
        let source = AccountSource(environment(driver))
        let model = SettingsAddProviderAccountModel(environment: source.environment, driver: driver, source: source, onChange: {})
        model.name = " Work "
        await model.save()
        guard case let .create(id, .object(fields), _)? = source.mutations.first else { Issue.record("Expected create"); return }
        #expect(id == "\(driver)-2")
        #expect(fields["displayName"] == .string("Work"))
    }

    @Test(arguments: drivers) func editsNameAndColour(driver: String) async throws {
        let source = AccountSource(environment(driver)), id = "\(driver)_work"
        let model = SettingsProviderAccountControlsModel(environment: source.environment, instanceID: id, source: source, onChange: {})
        model.beginEditing()
        #expect(model.name == "Work")
        #expect(model.accentColor == "#DB2777")
        model.name = "Office"; model.accentColor = "#0891B2"
        await model.saveEdit()
        guard case let .upsert(saved, instance, _)? = source.mutations.first, case let .object(fields) = instance else { Issue.record("Expected upsert"); return }
        #expect(saved == id)
        #expect(fields["displayName"] == .string("Office"))
        #expect(fields["driver"] == .string(driver))
        #expect(source.accents[id] == .some("#0891B2"))
    }

    @Test func automaticNameIsAPlaceholderAndNeverAnEditValue() async {
        let source = AccountSource(environment("codex"))
        source.environment.providerInstances["codex-2"] = .object(["driver": .string("codex"), "enabled": .bool(true)])
        source.environment.providers.append(account("codex-2", "codex", accountName: "b•••@example.org"))
        let model = SettingsProviderAccountControlsModel(environment: source.environment, instanceID: "codex-2", source: source, onChange: {})
        model.beginEditing()
        #expect(model.name.isEmpty)
        #expect(model.accountName == "b•••@example.org")
        model.accentColor = "#0891B2"
        await model.saveEdit()
        guard case let .upsert(_, .object(fields), _)? = source.mutations.first else { Issue.record("Expected upsert"); return }
        #expect(fields["displayName"] == nil)
        #expect(fields["accountName"] == nil)
    }

    @Test(arguments: drivers) func removesOnlyAnAddedAccount(driver: String) async throws {
        let source = AccountSource(environment(driver))
        let builtIn = SettingsProviderAccountControlsModel(environment: source.environment, instanceID: driver, source: source, onChange: {})
        #expect(builtIn.enabled && !builtIn.canRemove)
        builtIn.requestRemoval(); await builtIn.confirmRemoval()
        #expect(source.mutations.isEmpty)
        let work = SettingsProviderAccountControlsModel(environment: source.environment, instanceID: "\(driver)_work", source: source, onChange: {})
        work.requestRemoval()
        #expect(source.mutations.isEmpty, "removal waits for the alert")
        await work.confirmRemoval()
        guard case let .remove(id)? = source.mutations.first else { Issue.record("Expected remove"); return }
        #expect(id == "\(driver)_work")
    }

    @Test func nothingIsWrittenWithoutPermission() async {
        let source = AccountSource(environment("codex", writable: false))
        let add = SettingsAddProviderAccountModel(environment: source.environment, driver: "codex", source: source, onChange: {})
        add.name = "Work"
        await add.save()
        let edit = SettingsProviderAccountControlsModel(environment: source.environment, instanceID: "codex_work", source: source, onChange: {})
        edit.beginEditing(); edit.requestRemoval(); await edit.confirmRemoval()
        #expect(edit.opened == nil)
        #expect(source.mutations.isEmpty)
    }

    @Test func idsFollowThePCRule() {
        func id(_ taken: Set<String> = []) -> String { SettingsProviderAccountPlan.instanceID(driver: "codex", existingIDs: taken) }
        #expect(id() == "codex-2")
        #expect(id(["Codex-2"]) == "codex-3", "ids that differ only in case are the same to the host")
        #expect(id(["codex-2", "CODEX-3"]) == "codex-4")
    }

    @Test func everyAccountInUseIsListedAlsoWhenThePhoneOnlyReads() {
        #expect(SettingsProviderAccountInclusion.showsAccount(account("grok", "grok")))
        #expect(SettingsProviderAccountInclusion.showsAccount(account("grok_work", "grok", enabled: false)))
        #expect(!SettingsProviderAccountInclusion.showsAccount(account("grok", "grok", enabled: false, installed: false)))
        #expect(!SettingsProviderAccountInclusion.showsAccount(account("fx", "fx")))
        #expect(!SettingsProviderAccountInclusion.showsAccount(account("cursor_work", "cursor")), "a retired account that cannot sign in is not listed")
    }

    @Test func theRowNamesProviderAndMaskedSignIn() {
        let header = SettingsProviderAccountHeader(provider: account("codex_work", "codex", name: "Work"))
        #expect(header.name == "Work")
        #expect(header.detail == "Codex · b•••@example.org")
        #expect(SettingsProviderAccountHeader(provider: account("codex", "codex")).detail == "b•••@example.org")
    }

    /// Accounts whose addresses mask alike, as the host names them: with the slot behind the address.
    private var alike: [SettingsProviderAccount] {
        ["codex", "codex-2", "codex-3"].map { account($0, "codex", accountName: "j•••@example.com (\($0))") }
    }

    @Test func accountsWhoseAddressesMaskAlikeKeepTheirSlot() {
        let names = alike.map {
            SettingsProviderAccountsSelection.displayName(driver: $0.driver, instanceID: $0.instanceID, displayName: nil,
                                                          accountName: $0.accountName, modelRoute: nil)
        }
        #expect(names == ["j•••@example.com (codex)", "j•••@example.com (codex-2)", "j•••@example.com (codex-3)"])
        // The line below the name does not repeat its address (bob@example.org is the sign-in of every account here).
        let row = account("codex-2", "codex", accountName: "b•••@example.org (codex-2)")
        #expect(SettingsProviderAccountHeader(provider: row).detail == "Codex")
    }

    @Test func theRemovalAlertSaysWhichAccountGoes() {
        for locale in [Locale(identifier: "en"), Locale(identifier: "ko")] {
            let titles = alike.dropFirst().map { SettingsProviderAccountPlan.removalTitle(for: $0, locale: locale) }
            #expect(Set(titles).count == 2)
            #expect(titles[0].contains("codex-2") && titles[1].contains("codex-3"), "\(titles)")
        }
    }

    @Test func anAddressInTheClearIsNeverPartOfAnAutomaticName() {
        func name(_ accountName: String) -> String {
            SettingsProviderAccountsSelection.displayName(driver: "codex", instanceID: "codex-2", displayName: nil, accountName: accountName, modelRoute: nil)
        }
        #expect(name("jane.doe@example.com") == "j•••@example.com")
        #expect(name("jane.doe@example.com (codex-2)") == "j•••@example.com (codex-2)")
        #expect(name("Team of jane.doe@example.com and bob@corp.io") == "Team of j•••@example.com and b•••@corp.io")
        #expect(name("<jane.doe@example.com>") == "<j•••@example.com>")
        // What cannot be hidden names nobody, so the slot does.
        for text in ["jane.doe@", "jane.doe @ example.com", "jane.doe@example.com@corp.io", "jane.doe＠example.com"] {
            #expect(name(text) == "Codex 2", "\(text)")
        }
    }

    @Test func aHiddenConfigFolderIsMentioned() {
        let source = AccountSource(environment("claudeAgent", keys: ["homePath"]))
        let model = SettingsProviderAccountControlsModel(environment: source.environment, instanceID: "claudeAgent_work", source: source, onChange: {})
        model.beginEditing()
        #expect(model.keepsHiddenFolder)
        model.directory = "/new"
        #expect(!model.keepsHiddenFolder)
    }

    @Test func conflictMovesToNextIDWithoutChangingTheOtherAccount() async {
        let source = AccountSource(environment("codex"))
        source.conflictOnce = true
        var created: String?
        let model = SettingsAddProviderAccountModel(environment: source.environment, driver: "codex", source: source, onCreated: { created = $0 }, onChange: {})
        await model.save()
        guard source.mutations.count == 2 else { Issue.record("Expected two creates"); return }
        guard case let .create(firstID, _, firstRequest) = source.mutations[0],
              case let .create(secondID, _, secondRequest) = source.mutations[1] else { Issue.record("Expected creates"); return }
        #expect(firstID == "codex-2" && secondID == "codex-3" && firstRequest != secondRequest)
        #expect(created == "codex-3")
        #expect(source.environment.providers.filter { $0.instanceID == "codex-2" }.count == 1)
        #expect(model.errorMessage == nil)
    }

    @Test func lostAnswerReplaysTheRequestInsteadOfGuessing() async {
        let source = AccountSource(environment("codex"))
        source.losesAnswer = true
        var created: String?
        let model = SettingsAddProviderAccountModel(environment: source.environment, driver: "codex", source: source, onCreated: { created = $0 }, onChange: {})
        await model.save()
        source.losesAnswer = false; source.replaySucceeds = true
        await model.save()
        guard source.mutations.count == 2 else { Issue.record("Expected two creates"); return }
        guard case let .create(firstID, firstFields, firstRequest) = source.mutations[0],
              case let .create(secondID, secondFields, secondRequest) = source.mutations[1] else { Issue.record("Expected creates"); return }
        #expect(firstID == secondID && firstFields == secondFields && firstRequest == secondRequest)
        #expect(source.environment.providers.filter { $0.instanceID == "codex-2" }.count == 1)
        #expect(created == "codex-2")
    }

    @Test func lostConflictDoesNotAdoptAnotherDevicesAccount() async {
        let source = AccountSource(environment("codex"))
        source.losesConflict = true
        var created: String?
        let model = SettingsAddProviderAccountModel(environment: source.environment, driver: "codex", source: source, onCreated: { created = $0 }, onChange: {})
        await model.save()
        await model.save()
        guard source.mutations.count == 3 else { Issue.record("Expected three creates"); return }
        guard case let .create(firstID, firstFields, firstRequest) = source.mutations[0],
              case let .create(secondID, secondFields, secondRequest) = source.mutations[1],
              case let .create(thirdID, _, thirdRequest) = source.mutations[2] else { Issue.record("Expected creates"); return }
        #expect(firstID == secondID && firstFields == secondFields && firstRequest == secondRequest)
        #expect(thirdID == "codex-3" && thirdRequest != firstRequest)
        #expect(source.environment.providers.filter { $0.instanceID == "codex-2" }.count == 1)
        #expect(created == "codex-3")
    }

    @Test func repeatedConflictsStopAfterSixteenRequests() async {
        let source = AccountSource(environment("codex"))
        source.conflictsRemaining = 16
        let model = SettingsAddProviderAccountModel(environment: source.environment, driver: "codex", source: source, onChange: {})
        await model.save()
        #expect(source.mutations.count == 16)
        #expect(model.errorMessage != nil)
        let requests = source.mutations.compactMap { mutation -> String? in
            if case let .create(_, _, requestID) = mutation { return requestID }
            return nil
        }
        #expect(Set(requests).count == 16)
    }

    @Test func anotherRefusalIsShownAndNextAttemptUsesNewRequest() async {
        let source = AccountSource(environment("codex"))
        source.refusal = LiveStructuredRPCError(reason: "not_authorized", message: "Not permitted.")
        let model = SettingsAddProviderAccountModel(environment: source.environment, driver: "codex", source: source, onChange: {})
        await model.save()
        #expect(model.errorMessage == "Not permitted.")
        source.refusal = nil
        await model.save()
        guard source.mutations.count == 2,
              case let .create(_, _, firstRequest) = source.mutations[0],
              case let .create(_, _, secondRequest) = source.mutations[1] else { Issue.record("Expected two creates"); return }
        #expect(firstRequest != secondRequest)
    }

    @Test func anAnswerThatLeavesTheOutcomeOpenKeepsTheRequest() async {
        let source = AccountSource(environment("codex"))
        source.refusal = LiveStructuredRPCError(reason: "unknown_outcome", message: "No answer")
        let model = SettingsAddProviderAccountModel(environment: source.environment, driver: "codex", source: source, onChange: {})
        await model.save()
        source.refusal = nil
        await model.save()
        let requests = source.mutations.compactMap { if case let .create(id, _, request) = $0 { "\(id) \(request)" } else { nil } }
        #expect(requests.count == 2)
        #expect(Set(requests).count == 1, "the same id and request are asked again")
    }

    @Test func aCorrectedFolderIsNotDroppedAfterALostAnswer() async {
        let source = AccountSource(environment("claudeAgent"))
        source.losesAnswer = true
        let model = SettingsAddProviderAccountModel(environment: source.environment, source: source, onChange: {})
        model.name = "Office"; model.directory = "/wrong"
        await model.save()
        source.losesAnswer = false
        model.directory = "/right"
        await model.save()
        guard case let .create(id, .object(fields), _)? = source.mutations.last else { Issue.record("Expected create"); return }
        guard source.mutations.count == 2 else { Issue.record("Expected two creates"); return }
        guard case let .create(_, _, firstRequest) = source.mutations[0],
              case let .create(_, _, secondRequest) = source.mutations[1] else { Issue.record("Expected creates"); return }
        #expect(firstRequest != secondRequest)
        #expect(id == "claudeAgent-3")
        #expect(fields["config"] == .object(["homePath": .string("/right")]))
    }

    @Test func signInWaitsUntilTheComputerCheckedTheAccount() {
        func row(_ status: String) -> SettingsProviderAccount {
            SettingsProviderAccount(instanceID: "claudeAgent_work", driver: "claudeAgent", displayName: "Work", enabled: true, installed: true,
                authStatus: status, authType: nil, email: nil, canLogout: nil, canAuthenticate: true, documentationURL: nil, modelRoute: nil)
        }
        #expect(!SettingsProviderAccountInclusion.canOpenSignIn(row("unknown")))
        #expect(SettingsProviderAccountInclusion.canOpenSignIn(row("unauthenticated")))
        #expect(SettingsProviderAccountInclusion.canOpenSignIn(row("authenticated")), "openSignInOnce then finishes without a request")
    }
}

/// The frames the phone sends, and what it refuses to send. In order, because all of them keep account colours for one computer in the shared store.
@Suite("Provider account frames", .serialized)
struct LiveProviderInstanceMutationTests {
    private static let list = """
    {"type":"providers","subId":"p","providers":[
      {"instanceId":"claudeAgent","driver":"claudeAgent","enabled":true,"probe":{"installed":true,"status":"ready","auth":{"status":"authenticated"}}},
      {"instanceId":"claudeAgent_work","driver":"claudeAgent","displayName":"Work","enabled":true,"config":["homePath"],
       "probe":{"installed":true,"status":"disabled","auth":{"status":"authenticated","email":"bob@example.org"}}}]}
    """

    private func connected(_ capabilities: [String]) -> (LiveGoatCoreClient, FakeNativeClientBridge) {
        let bridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainBackend(), accessGroup: "test.group")
        store.savePairedMachines([PersistedPairedMachineRecord(environmentID: "mac", nodeID: "node-mac", displayName: "mac",
            remoteNoisePubB64: "bm9pc2VwdWI", relays: [], direct: [], hostAddress: "localhost", routeKindRaw: "tailscale")])
        let client = LiveGoatCoreClient(bridge: bridge, machineStore: store, enableNetworkMonitor: false)
        client.lock.withLock { client.socketIDByEnv = ["mac": "s"]; client.connectionStatusByEnv = ["mac": .online] }
        let names = capabilities.map { "\"\($0)\"" }.joined(separator: ",")
        bridge.emitInboundFrame(environmentID: "mac", socketID: "s",
            rawJSON: #"{"type":"phone_hello","hello":{"capabilities":[\#(names)]},"scopes":["orchestration:read","providers:manage"]}"#)
        publish(Self.list, to: client)
        return (client, bridge)
    }

    private func publish(_ raw: String, to client: LiveGoatCoreClient) {
        client.frames.receiveProviderAccounts(LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:], environmentID: "mac", socketID: "s", label: "Mac")
        client.notifyWorkspaceChanged()
    }

    private let edit: SettingsProviderInstanceMutation = .upsert(
        instanceID: "claudeAgent_work", instance: .object(["driver": .string("claudeAgent"), "displayName": .string("Work"), "config": .object([:])]),
        expectedInstance: nil
    )

    @Test func aHostWithoutTheCapabilityIsReadOnlyButListsEveryAccount() async throws {
        for capabilities in [[], ["provider_auth"], ["provider_instances"]] {
            let (client, bridge) = connected(capabilities)
            let value = try await client.loadProviderAccounts(environmentID: "mac")
            #expect(!value.canMutateProviderInstance)
            #expect(value.providers.map(\.instanceID) == ["claudeAgent", "claudeAgent_work"])
            #expect(value.providers[0].accentColor == nil)
            #expect(value.providers[1].accentColor != nil)
            #expect(value.providers[1].configuredKeys == ["homePath"])
            await #expect(throws: GoatCoreError.self) { try await client.mutateProviderInstance(environmentID: "mac", mutation: edit) }
            #expect(bridge.recordedRPCs.isEmpty)
        }
    }

    @Test func anEditKeepsWhatThePhoneCannotSee() async throws {
        let (client, bridge) = connected(["provider_auth", "provider_instances"])
        #expect(try await client.loadProviderAccounts(environmentID: "mac").canMutateProviderInstance)
        bridge.rpcResponder = { _, _ in (true, "{}", nil) }
        _ = try await client.mutateProviderInstance(environmentID: "mac", mutation: edit)
        let sent = try #require(bridge.recordedRPCs.first)
        #expect(sent.method == "set_provider_instance")
        let params = try #require(LiveGoatCoreClientProjections.parseJSONObject(sent.paramsJSON))
        #expect(params["config"] == nil, "a rename must not touch the config folder")
        #expect(params["enabled"] as? Bool == true, "a failed probe must not switch the account off")
        #expect(params["displayName"] as? String == "Work")
    }

    @Test func listedAccountStillReplaysAndTheBuiltInAccountStays() async throws {
        let (client, bridge) = connected(["provider_auth", "provider_instances"])
        bridge.rpcStructuredResponder = { _, _ in (false, nil, "instance_exists", "Account already exists") }
        let instance: SettingsProviderJSONValue = .object(["driver": .string("claudeAgent"), "displayName": .string("Work")])
        do {
            _ = try await client.mutateProviderInstance(environmentID: "mac",
                mutation: .create(instanceID: "CLAUDEAGENT_work", instance: instance, clientRequestID: "same-request"))
            Issue.record("Expected a host refusal")
        } catch let error as LiveStructuredRPCError { #expect(error.reason == "instance_exists") }
        #expect(bridge.recordedRPCs.count == 1)
        #expect(bridge.recordedRPCs.first?.clientRequestID == "same-request")
        #expect(LiveGoatCoreClientProjections.parseJSONObject(bridge.recordedRPCs.first?.paramsJSON)?["createOnly"] as? Bool == true)
        await #expect(throws: GoatCoreError.self) {
            try await client.mutateProviderInstance(environmentID: "mac", mutation: .remove(instanceID: "claudeAgent"))
        }
        #expect(bridge.recordedRPCs.count == 1)
    }

    @Test func aColourChosenOnThePhoneShowsWithoutTheHost() async throws {
        let (client, bridge) = connected([])
        defer { client.frames.catalog.accents.forget(environmentID: "mac", instanceID: "claudeAgent") }
        try await client.setProviderAccountAccent(environmentID: "mac", instanceID: "claudeAgent", accentColor: "#0891b2")
        let value = try await client.loadProviderAccounts(environmentID: "mac")
        #expect(value.providers.first { $0.instanceID == "claudeAgent" }?.accentColor == "#0891B2")
        #expect(bridge.recordedRPCs.isEmpty)
    }

    /// Adds and removes on the wire. The connection drops right after the answer, which must not read as a failure.
    @Test func addAndRemoveSendTheContractsFields() async throws {
        let add: SettingsProviderInstanceMutation = .create(instanceID: "claudeAgent_office", instance: .object([
            "driver": .string("claudeAgent"), "enabled": .bool(true), "displayName": .string("Office"), "config": .object(["homePath": .string("~/.claude-office")]),
        ]), clientRequestID: "create-office")
        let expected: [(SettingsProviderInstanceMutation, String, [String: Any])] = [
            (add, "set_provider_instance", ["instanceId": "claudeAgent_office", "driver": "claudeAgent", "enabled": true, "displayName": "Office",
                                            "config": ["homePath": "~/.claude-office"], "createOnly": true]),
            (.remove(instanceID: "claudeAgent_work"), "delete_provider_instance", ["instanceId": "claudeAgent_work"]),
        ]
        for (mutation, method, fields) in expected {
            let (client, bridge) = connected(["provider_auth", "provider_instances"])
            bridge.rpcResponder = { [weak client] _, _ in
                client?.frames.providerAccountsStore.clear("mac")
                return (true, "{}", nil)
            }
            _ = try await client.mutateProviderInstance(environmentID: "mac", mutation: mutation)
            #expect(bridge.recordedRPCs.map(\.method) == [method])
            if case .create = mutation { #expect(bridge.recordedRPCs.first?.clientRequestID == "create-office") }
            var params = try #require(LiveGoatCoreClientProjections.parseJSONObject(bridge.recordedRPCs.first?.paramsJSON))
            for key in ["type", "reqId", "clientRequestId"] { params[key] = nil }
            #expect(NSDictionary(dictionary: params).isEqual(to: fields), "\(params)")
        }
    }
}
