import Foundation
import Testing
@testable import GoatMobileiOSCore

@MainActor
private final class OpenedHostRoutes {
    var requests: [SettingsRouteRequest] = []
    var fleet = 0
}

@MainActor
private final class Door {
    private var didEnter = false
    private var enteredWaiter: CheckedContinuation<Void, Never>?
    private var releaseWaiter: CheckedContinuation<Void, Never>?
    func block() async {
        didEnter = true
        enteredWaiter?.resume()
        enteredWaiter = nil
        await withCheckedContinuation { releaseWaiter = $0 }
    }
    func entered() async {
        if didEnter { return }
        await withCheckedContinuation { enteredWaiter = $0 }
    }
    func unlock() {
        releaseWaiter?.resume()
        releaseWaiter = nil
    }
}

@MainActor
private final class FakeMachines: SettingsMachinesClienting {
    var machines: [SettingsMachineRecord]
    var removed: [String] = []
    var reconnected: [String] = []
    init(_ machines: [SettingsMachineRecord]) { self.machines = machines }
    func loadMachines() async throws -> [SettingsMachineRecord] { machines }
    func removeMachine(id: String) async throws {
        removed.append(id)
        machines.removeAll { $0.id == id }
    }
    func reconnectMachine(id: String) async throws -> SettingsMachineRecord {
        reconnected.append(id)
        let current = machines.first { $0.id == id } ?? SettingsMachineRecord(id: id, label: id, status: .online)
        return SettingsMachineRecord(id: current.id, label: current.label, hostAddress: current.hostAddress, status: .online)
    }
}

private func machine(_ id: String, _ label: String, _ status: MachineConnectionStatus, address: String = "") -> SettingsMachineRecord {
    SettingsMachineRecord(id: id, label: label, hostAddress: address, status: status)
}

@MainActor
@Suite("Settings machines pages")
struct SettingsMachinesPageTests {
    private func model(
        _ machines: [SettingsMachineRecord],
        routing: (any SettingsPullRequestRoutingServing)? = nil,
        execution: (any SettingsHostExecutionMachineServing)? = nil,
        opened: OpenedHostRoutes = OpenedHostRoutes()
    ) -> (SettingsMachinesViewModel, FakeMachines, OpenedHostRoutes) {
        let client = FakeMachines(machines)
        let view = SettingsMachinesViewModel(
            client: client,
            hostExecution: execution,
            pullRequestRouting: routing,
            onOpen: { opened.requests.append($0) },
            onOpenFleet: { opened.fleet += 1 }
        )
        return (view, client, opened)
    }
    /// Remove is only in the detail page (SettingsEnvironmentDetailRouteScreen.tsx:290-296), with RN's confirm.
    @Test func removeConfirmsBeforeTheClientCall() async {
        let client = FakeMachines([machine("studio", "Mac Studio", .online)])
        let view = SettingsMachineDetailViewModel(environmentID: "studio", client: client)
        await view.load()
        view.toggleConnection()
        view.requestRemove()
        #expect(client.removed.isEmpty)
        #expect(view.removePrompt?.title == "Remove from this device?")
        #expect(view.removePrompt?.message == "Forget Mac Studio and its cached threads on this device. Switch it off instead to keep it saved.")
        #expect(view.removePrompt?.cancelTitle == "Cancel")
        #expect(view.removePrompt?.confirmTitle == "Remove")
        view.cancelRemove()
        #expect(view.removePrompt == nil)
        #expect(client.removed.isEmpty)
        view.requestRemove()
        await view.confirmRemove()
        #expect(client.removed == ["studio"])
    }
    @Test func tryAgainReconnectsAnExpiredMachine() async {
        let (view, client, _) = model([machine("studio", "Mac Studio", .authExpired)])
        await view.load()
        #expect(view.rows[0].statusText == "Connection failed")
        #expect(view.retryMachineID == "studio")
        #expect(view.retryTitle == "Try again")
        await view.reconnectRetry()
        #expect(client.reconnected == ["studio"])
        #expect(view.rows[0].statusText == "Connected")
        #expect(view.retryMachineID == nil)
    }
}

private struct EmptyAccountError: Error {}
@MainActor
private final class FakeAccount: SettingsAccountServing {
    var status: SettingsAccountStatus
    var logoutCalls = 0
    var deleteCalls: [(String, String?)] = []
    var failLoad = false
    var door: Door?
    init(_ status: SettingsAccountStatus) { self.status = status }
    func loadStatus(machineID: String) async throws -> SettingsAccountStatus {
        await door?.block()
        if failLoad { throw EmptyAccountError() }
        return status
    }
    func logout(machineID: String) async throws -> SettingsAccountStatus {
        logoutCalls += 1
        status = .signedOut(meshBound: status.meshBound)
        return status
    }
    func unbind(machineID: String) async throws -> SettingsAccountStatus {
        status = .signedOut(meshBound: false)
        return status
    }
    func deleteAccount(machineID: String, phrase: String, email: String?) async throws -> SettingsAccountDeleteOutcome {
        deleteCalls.append((phrase, email))
        return SettingsAccountDeleteOutcome(
            deleted: true, inFlight: false, message: nil, steps: [], partialWarnings: [], status: .signedOut(meshBound: false)
        )
    }
    func loadWebSessions(machineID: String) async throws -> SettingsWebSessionsState {
        SettingsWebSessionsState(sessions: [], pendingRevoke: false)
    }
    func revokeWebSession(machineID: String, sessionID: String) async throws -> SettingsWebSessionRevokeResult {
        SettingsWebSessionRevokeResult(pending: false)
    }
    func revokeAllWebSessions(machineID: String) async throws -> SettingsWebSessionRevokeResult {
        SettingsWebSessionRevokeResult(pending: false)
    }
    func loadMeshDevices(machineID: String) async throws -> [SettingsMeshDevice] { [] }
    func revokeMeshDevice(machineID: String, deviceID: String) async throws {}
}

private extension SettingsAccountStatus {
    static func signedIn(meshBound: Bool = true) -> SettingsAccountStatus {
        SettingsAccountStatus(
            authenticated: true,
            account: SettingsAccountIdentity(
                accountID: "acct_1234567890", email: "ada@trygoat.ai", displayName: "Ada", provider: "github"
            ),
            earlyAccessTier: "pro",
            meshBound: meshBound,
            deletionPending: false,
            pendingDeletionEmail: nil,
            pendingDeletionAccountID: nil,
            deletionHold: false,
            activeRunsCount: 0
        )
    }
    static func signedOut(meshBound: Bool) -> SettingsAccountStatus {
        SettingsAccountStatus(
            authenticated: false,
            account: nil,
            earlyAccessTier: nil,
            meshBound: meshBound,
            deletionPending: false,
            pendingDeletionEmail: nil,
            pendingDeletionAccountID: nil,
            deletionHold: false,
            activeRunsCount: nil
        )
    }
}

@MainActor
private final class Copier: SettingsTextCopying {
    var values: [String] = []
    func copy(_ value: String) { values.append(value) }
}

@MainActor
@Suite("Settings account pages")
struct SettingsAccountPageTests {
    private func account(
        machine: SettingsMachineRecord?,
        service: (any SettingsAccountServing)?,
        opened: OpenedHostRoutes = OpenedHostRoutes()
    ) -> (SettingsAccountViewModel, Copier, OpenedHostRoutes) {
        let copier = Copier()
        let view = SettingsAccountViewModel(
            machine: machine, service: service, copier: copier, onOpen: { opened.requests.append($0) }
        )
        return (view, copier, opened)
    }
    @Test func signOutConfirmsWithTheAccountAndMachineThenLogsOut() async {
        let service = FakeAccount(.signedIn())
        let (view, _, _) = account(machine: machine("studio", "Mac Studio", .online), service: service)
        await view.load()
        view.requestSignOut()
        #expect(service.logoutCalls == 0)
        #expect(view.signOutPrompt?.title == "Sign out")
        #expect(view.signOutPrompt?.message == "Sign out of Ada on Mac Studio? Local projects and thread history stay on that computer, while cloud relay and account sync disconnect.")
        #expect(view.signOutPrompt?.confirmTitle == "Sign out")
        #expect(view.signOutPrompt?.cancelTitle == "Cancel")
        #expect(view.signOutPrompt?.isDestructive == true)
        view.cancelSignOut()
        #expect(service.logoutCalls == 0)
        view.requestSignOut()
        await view.confirmSignOut()
        #expect(service.logoutCalls == 1)
        #expect(view.showsProfile == false)
        #expect(view.notSignedInTitle == "Not signed in")
    }
    @Test func deleteStaysClosedUntilAcknowledgementEmailAndPhraseMatch() async {
        let service = FakeAccount(.signedIn())
        let view = SettingsAccountDeleteViewModel(
            machine: machine("studio", "Mac Studio", .online), status: .signedIn(), service: service
        )
        #expect(view.title == "Delete account")
        #expect(!view.canSubmit)
        view.acknowledged = true
        view.typedPhrase = "DELETE ACCOUNT"
        #expect(!view.canSubmit)
        view.typedEmail = "Ada@Trygoat.ai"
        #expect(view.canSubmit)
        view.typedPhrase = "delete account"
        #expect(!view.canSubmit)
        view.typedPhrase = "DELETE ACCOUNT"
        await view.submit()
        #expect(service.deleteCalls.count == 1 && service.deleteCalls.first?.0 == "DELETE ACCOUNT" && service.deleteCalls.first?.1 == "Ada@Trygoat.ai")
        #expect(view.finishedNotice != nil)
    }
}

@MainActor
private final class FakeArchive: SettingsArchivedThreadsSourcing {
    var threads: [SettingsArchivedThread]
    var unarchived: [String] = []
    init(_ threads: [SettingsArchivedThread]) { self.threads = threads }
    func load(query: String, machineID: String?) async throws -> [SettingsArchivedThread] { threads }
    func unarchive(threadID: String) async throws {
        unarchived.append(threadID)
        threads.removeAll { $0.id == threadID }
    }
}

private func archived(_ id: String, _ title: String, machine: String, at seconds: TimeInterval, remote: String? = nil) -> SettingsArchivedThread {
    SettingsArchivedThread(
        id: id,
        title: title,
        projectTitle: "goat2",
        machineID: machine,
        machineLabel: machine == "studio" ? "Mac Studio" : "Mac mini",
        branch: "goat2",
        archivedAt: Date(timeIntervalSince1970: seconds),
        remoteMachineName: remote
    )
}

@MainActor
@Suite("Settings archived threads")
struct SettingsArchivedThreadsPageTests {
    @Test func unarchiveCallsTheSourceAndDropsTheRow() async {
        let source = FakeArchive([
            archived("a", "Newer", machine: "studio", at: 200),
            archived("b", "Older", machine: "mini", at: 100),
        ])
        let view = SettingsArchivedThreadsViewModel(source: source, machines: [
            machine("studio", "Mac Studio", .online),
            machine("mini", "Mac mini", .online),
        ])
        await view.load()
        #expect(view.rows.map(\.id) == ["a", "b"])
        #expect(view.offersDelete == false)
        #expect(view.swipeTitles(for: "a") == ["Unarchive"])
        await view.unarchive("a")
        #expect(source.unarchived == ["a"])
        #expect(view.rows.map(\.id) == ["b"])
    }
}
