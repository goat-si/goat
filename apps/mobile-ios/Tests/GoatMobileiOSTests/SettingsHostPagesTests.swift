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

@MainActor
private final class FakeRouting: SettingsPullRequestRoutingServing {
    var entries: [SettingsPullRequestRoutingMachine]
    var fail = false
    var saved: [(String, SettingsPullRequestRoutingPermission)] = []
    init(_ entries: [SettingsPullRequestRoutingMachine]) { self.entries = entries }
    func load() async throws -> [SettingsPullRequestRoutingMachine] { entries }
    func save(environmentID: String, permission: SettingsPullRequestRoutingPermission) async throws {
        if fail { throw GoatCoreError.rpcFailure(message: "no") }
        saved.append((environmentID, permission))
        entries = entries.map { item in
            guard item.id == environmentID else { return item }
            return SettingsPullRequestRoutingMachine(
                id: item.id, label: item.label, subtitle: item.subtitle, permission: permission, canSave: item.canSave
            )
        }
    }
}

@MainActor
private final class FakeExecution: SettingsHostExecutionMachineServing {
    var snapshot: SettingsHostExecutionSnapshot?
    var saved: [String] = []
    var accept = true
    init(_ snapshot: SettingsHostExecutionSnapshot?) { self.snapshot = snapshot }
    func load() async throws -> SettingsHostExecutionSnapshot? { snapshot }
    func save(machineID: String) async throws -> Bool {
        saved.append(machineID)
        if accept, var next = snapshot {
            next.selectedID = machineID
            snapshot = next
        }
        return accept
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
    @Test func emptyCatalogOffersPairingAndNoHubCard() async {
        let (view, _, opened) = model([])
        await view.load()
        #expect(view.catalogReady)
        #expect(view.showsEmptyHeader)
        #expect(view.emptyTitle == "No machine paired")
        #expect(view.emptyDetail == "Pair this phone with a computer running GOAT to reach its bots, threads, and approvals here.")
        #expect(view.pairingLabel == "Pair a computer")
        #expect(view.pairingHubLabel == nil)
        #expect(!view.showsHubCard)
        #expect(!view.showsAdvanced)
        #expect(view.rows.isEmpty)
        view.openPairing()
        #expect(opened.requests == [SettingsRouteRequest(.settingsEnvironmentNew, params: ["intent": "hub"])])
    }
    @Test func oneMachineChangesTheHubAndOffersAnotherPairing() async {
        let (view, _, opened) = model([machine("studio", "Mac Studio", .online, address: "studio.local")])
        await view.load()
        #expect(view.pairingLabel == "Change machine")
        #expect(view.pairingHubLabel == "Mac Studio")
        #expect(!view.showsHubCard)
        #expect(view.showsAdvanced)
        #expect(view.rows.count == 1)
        #expect(view.rows[0].showsHubBadge == false)
        #expect(view.rows[0].statusText == "Connected")
        #expect(view.rows[0].address == "studio.local")
        #expect(view.rows[0].accessibilityLabel == "Manage Mac Studio")
        view.openPairing()
        view.openAddAnother()
        view.openDetail("studio")
        #expect(opened.requests == [
            SettingsRouteRequest(.settingsEnvironmentNew, params: ["intent": "change-hub", "replaceEnvironmentId": "studio"]),
            SettingsRouteRequest(.settingsEnvironmentNew, params: ["intent": "add-server"]),
            SettingsRouteRequest(.settingsEnvironmentDetail, params: ["environmentId": "studio"]),
        ])
    }
    @Test func twoMachinesShowTheHubCardFleetAndHubBadge() async {
        let (view, _, opened) = model([
            machine("studio", "Mac Studio", .online),
            machine("mini", "Mac mini", .offline),
        ])
        await view.load()
        #expect(view.showsHubCard)
        #expect(view.hubLabel == "Mac Studio")
        #expect(view.hubCopy == "Always-on primary machine that coordinates your fleet, mobile sync, and bots.")
        #expect(view.showsFleet)
        #expect(view.onlineSummary == "1/2 online")
        #expect(view.fleetAccessibilityLabel == "Mac Studio, 1 of 2 online")
        #expect(view.rows.map(\.showsHubBadge) == [true, false])
        view.openFleet()
        #expect(opened.fleet == 1)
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
    @Test func hostSectionsStayHiddenUntilAServiceAnswers() async {
        let (bare, _, _) = model([machine("studio", "Mac Studio", .online)])
        await bare.load()
        #expect(!bare.showsHostExecution)
        #expect(!bare.showsPullRequestRouting)
        let (hidden, _, _) = model(
            [machine("studio", "Mac Studio", .online)],
            execution: FakeExecution(nil)
        )
        await hidden.load()
        #expect(!hidden.showsHostExecution)
        let (emptyRouting, _, _) = model(
            [machine("studio", "Mac Studio", .online)],
            routing: FakeRouting([])
        )
        await emptyRouting.load()
        #expect(!emptyRouting.showsPullRequestRouting)
    }
    @Test func pullRequestRoutingSavesOnTapAndAlertsWhenTheSaveFails() async {
        let routing = FakeRouting([
            SettingsPullRequestRoutingMachine(
                id: "studio", label: "Mac Studio", subtitle: "studio.local", permission: .off, canSave: true
            ),
        ])
        routing.fail = true
        let (view, _, _) = model([machine("studio", "Mac Studio", .online)], routing: routing)
        await view.load()
        #expect(view.pullRequestRouting?.title == "Pull request routing")
        #expect(view.pullRequestRouting?.rows.first?.valueLabel == "Off")
        view.toggleRoutingExpanded("studio")
        await view.selectRouting(environmentID: "studio", permission: .read)
        #expect(routing.saved.isEmpty)
        #expect(view.routingSaveAlert == SettingsNotice(
            title: "Could not save pull request routing permission",
            message: "Try again before leaving this screen."
        ))
        routing.fail = false
        await view.selectRouting(environmentID: "studio", permission: .readWrite)
        #expect(routing.saved.count == 1 && routing.saved.first?.0 == "studio" && routing.saved.first?.1 == .readWrite)
        #expect(view.routingSaveAlert == nil)
        #expect(view.pullRequestRouting?.rows.first?.valueLabel == "Read and act")
    }
    @Test func executionMachineSavesOnTap() async {
        let execution = FakeExecution(SettingsHostExecutionSnapshot(
            localName: "Mac Studio",
            canWrite: true,
            supportsChoice: true,
            selectedID: "last",
            choices: [
                SettingsHostExecutionChoice(id: "last", label: "Last used"),
                SettingsHostExecutionChoice(id: "mini", label: "Mac mini"),
            ]
        ))
        let (view, _, _) = model([machine("studio", "Mac Studio", .online)], execution: execution)
        await view.load()
        #expect(view.hostExecution?.title == "Default computer")
        #expect(view.hostExecution?.showsReset == false)
        await view.selectExecution("mini")
        #expect(execution.saved == ["mini"])
        #expect(view.hostExecution?.showsReset == true)
        #expect(view.hostExecution?.resetTitle == "Reset to Last used")
        execution.accept = false
        await view.resetExecutionToLastUsed()
        #expect(view.hostExecution?.failureMessage == "The computer did not save the setting.")
        #expect(view.hostExecution?.selectedID == "mini")
    }
}

@MainActor
@Suite("Settings machine detail")
struct SettingsMachineDetailPageTests {
    @Test func unknownMachineSaysItIsGone() async {
        let view = SettingsMachineDetailViewModel(environmentID: "missing", client: FakeMachines([]))
        await view.load()
        #expect(view.isMissing)
        #expect(view.missingCopy == "This environment is no longer saved on this device.")
        #expect(view.hubRole == nil)
        #expect(!view.showsGoatVersion)
        #expect(!view.showsProviders)
        #expect(!view.showsComputerUse)
        #expect(!view.showsRoutes)
    }
    @Test func knownMachineShowsConnectionAndHubRoleWithoutHostSections() async {
        let client = FakeMachines([
            machine("studio", "Mac Studio", .online, address: "studio.local"),
            machine("book", "Jun's MacBook", .offline),
        ])
        let view = SettingsMachineDetailViewModel(environmentID: "book", client: client)
        await view.load()
        #expect(!view.isMissing)
        #expect(view.title == "Jun's MacBook")
        #expect(view.connection?.statusText == "Offline")
        #expect(view.connection?.showsHubBadge == false)
        #expect(view.hubRole?.heading == "Secondary machine")
        #expect(view.hubRole?.showsSetAsHubButton == false)
        #expect(view.hubRole?.disabledReason == "Connect this machine before setting it as Hub.")
        #expect(view.manageNote == "Connect this environment to manage it.")
        // Routes shows for a saved machine (EnvironmentRoutesSection.tsx:90-91; pass 7 P7T1a-11).
        #expect(!view.showsGoatVersion && !view.showsProviders && !view.showsComputerUse && !view.showsDirectConnection && view.showsRoutes)
        view.toggleConnection()
        #expect(view.connectionExpanded)
        #expect(view.showsReconnect && view.showsRemove)
        view.requestRemove()
        #expect(client.removed.isEmpty)
        await view.confirmRemove()
        #expect(client.removed == ["book"])
    }
    @Test func currentHubHidesTheSecondaryReason() async {
        let client = FakeMachines([
            machine("studio", "Mac Studio", .online),
            machine("mini", "Mac mini", .online),
        ])
        let view = SettingsMachineDetailViewModel(environmentID: "studio", client: client)
        await view.load()
        #expect(view.hubRole?.heading == "Current Hub")
        #expect(view.hubRole?.showsBadge == true)
        #expect(view.hubRole?.disabledReason == nil)
        #expect(view.manageNote == nil)
        await view.reconnect()
        #expect(client.reconnected == ["studio"])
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
    @Test func noMachineOffersPairing() async {
        let (view, _, opened) = account(machine: nil, service: FakeAccount(.signedIn()))
        await view.load()
        #expect(view.phase == .noMachine)
        #expect(view.emptyTitle == "No paired machine connected")
        #expect(view.emptyDetail == "Pair a GOAT 2 computer first to view your account, manage mesh binding, or delete your account.")
        #expect(view.emptyAction == "Pair a computer")
        view.openPairing()
        #expect(opened.requests == [SettingsRouteRequest(.settingsEnvironments)])
    }
    @Test func loadErrorOffersRetry() async {
        let service = FakeAccount(.signedIn())
        service.failLoad = true
        let (view, _, _) = account(machine: machine("studio", "Mac Studio", .online), service: service)
        await view.load()
        #expect(view.phase == .failed("Could not load account status."))
        #expect(view.retryTitle == "Retry")
        service.failLoad = false
        await view.retry()
        #expect(view.showsProfile)
    }
    @Test func loadingLabelThenProfile() async {
        let service = FakeAccount(.signedIn())
        let door = Door()
        service.door = door
        let (view, copier, opened) = account(machine: machine("studio", "Mac Studio", .online), service: service)
        let task = Task { await view.load() }
        await door.entered()
        #expect(view.phase == .checking)
        #expect(view.statusLabel == "Checking account status…")
        #expect(view.refreshDisabled)
        door.unlock()
        await task.value
        #expect(view.showsProfile)
        #expect(view.profileName == "Ada")
        #expect(view.displayedAccountID == "acct_••••7890")
        view.toggleAccountID()
        #expect(view.displayedAccountID == "acct_1234567890")
        #expect(view.accountIDToggleLabel == "Hide account ID")
        view.copyAccountID()
        #expect(copier.values == ["acct_1234567890"])
        #expect(view.providerLabel == "GitHub")
        #expect(view.tierLabel == "Pro")
        #expect(view.meshBindingLabel == "Bound to account")
        view.openDelete()
        #expect(opened.requests == [SettingsRouteRequest(.settingsAccountDelete)])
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
    @Test func refreshStaysDisabledWhileBusy() async {
        let service = FakeAccount(.signedIn())
        let (view, _, _) = account(machine: machine("studio", "Mac Studio", .online), service: service)
        await view.load()
        #expect(!view.refreshDisabled)
        let door = Door()
        service.door = door
        let task = Task { await view.refresh() }
        await door.entered()
        #expect(view.refreshDisabled)
        #expect(view.sessionSignOutLabel == "Sign out")
        door.unlock()
        await task.value
        #expect(!view.refreshDisabled)
    }
    @Test func nilServiceHidesAccountSections() async {
        let (view, _, _) = account(machine: machine("studio", "Mac Studio", .online), service: nil)
        await view.load()
        #expect(view.phase == .unavailable)
        #expect(!view.showsProfile)
        #expect(!view.showsDanger)
        #expect(view.webSessions == nil)
        #expect(view.meshDevices == nil)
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
    @Test func clientSourceStaysEmptyBecauseSearchCannotFilterArchivedOnly() async throws {
        let source = GoatClientArchivedThreadsSource(client: TestGoatCoreClient())
        let rows = try await source.load(query: "archive", machineID: "studio")
        #expect(rows.isEmpty)
        #expect(SettingsArchivedThreadFilter.clientCanQueryArchivedOnly == false)
    }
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
    @Test func searchEnvironmentAndSortChangeTheRows() async {
        let source = FakeArchive([
            archived("a", "Newer", machine: "studio", at: 200),
            archived("b", "Older", machine: "mini", at: 100, remote: "Mac mini"),
        ])
        let view = SettingsArchivedThreadsViewModel(source: source, machines: [
            machine("studio", "Mac Studio", .online),
            machine("mini", "Mac mini", .online),
        ])
        await view.load()
        view.sortNewestFirst = false
        #expect(view.rows.map(\.id) == ["b", "a"])
        view.searchQuery = "zzz"
        #expect(view.emptyTitle == "No matching threads")
        #expect(view.emptyDetail == "Try another search or environment.")
        #expect(view.rows.isEmpty)
        view.searchQuery = "newer"
        #expect(view.rows.map(\.id) == ["a"])
        view.searchQuery = ""
        view.selectedMachineID = "mini"
        #expect(view.rows.map(\.id) == ["b"])
        #expect(view.rows[0].remoteNote == "Manage this thread on Mac mini.")
        #expect(view.swipeTitles(for: "b").isEmpty)
        view.selectedMachineID = nil
        source.threads = []
        await view.refresh()
        #expect(view.emptyTitle == "No archived threads")
        #expect(view.emptyDetail == "Threads you archive will appear here.")
        #expect(view.menuTitles.contains("Refresh archived threads"))
        #expect(view.environmentTitles == ["All environments", "Mac Studio", "Mac mini"])
    }
}
