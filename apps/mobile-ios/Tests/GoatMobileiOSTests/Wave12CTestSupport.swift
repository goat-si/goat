import Synchronization
import XCTest
@testable import GoatMobileiOSCore

// Golden share ids from this machine:
// node -e "const c=require('crypto'); const cases=[[{shareType:'url',mimeType:null,value:'https://x.dev/a?b=1'}],[{shareType:'text',mimeType:null,value:'say \\"hi\\"\\nnext'}],[{shareType:'text',mimeType:null,value:'공유 텍스트'}],[{shareType:'text',mimeType:null,value:'hello'},{shareType:'image',mimeType:'image/png',value:'file://photos/a.png'}]]; for (const payloads of cases) { const s=JSON.stringify(payloads.map(p=>({shareType:p.shareType,mimeType:p.mimeType??null,value:p.value}))); console.log('share-'+c.createHash('sha256').update(s).digest('hex')); }"

final class Wave12CManualClock: Sendable {
    private let box: Mutex<Int64>
    init(_ now: Int64) { box = Mutex(now) }
    func set(_ now: Int64) { box.withLock { $0 = now } }
    func now() -> Int64 { box.withLock { $0 } }
}

actor ScriptAuthorizer: BiometricApprovalAuthorizer {
    var outcomes: [BiometricAuthorizationOutcome]
    private(set) var reasons: [String] = []
    init(_ outcomes: [BiometricAuthorizationOutcome]) { self.outcomes = outcomes }
    func authorizeApproval(reason: String) async -> BiometricAuthorizationOutcome {
        reasons.append(reason)
        if outcomes.isEmpty { return .cancelled }
        return outcomes.removeFirst()
    }
}

actor ScriptQrClient: QrApprovalClient {
    var approveCount = 0
    var codes: [String] = []
    var inspectCount = 0
    var bindingGens: [Int] = []
    var thrown: QrApprovalServerError?
    var bindingError: QrApprovalServerError?
    var bindingResult: QrApprovalKeyBindingResult = .pendingOwnerConfirmation
    var expiresAtMs: Int64 = 9_000_000_000_000
    private var release: CheckedContinuation<Void, Never>?
    private var waiter: CheckedContinuation<Void, Never>?
    private var entered = false
    private var callerReturned = false
    var suspendFirstApprove = false

    func setExpires(_ value: Int64) { expiresAtMs = value }
    func setThrown(_ error: QrApprovalServerError?) { thrown = error }
    func armSuspend() { suspendFirstApprove = true }
    func setBindingError(_ error: QrApprovalServerError?) { bindingError = error }


    func inspect(_ request: QrApprovalRequest, hostID: String?) async throws -> QrApprovalDetails {
        inspectCount += 1
        if request.kind == .tempWeb {
            return .tempWeb(QrTempWebDetails(origin: "https://app.trygoat.ai", browserLabel: "Safari", ipRegion: nil, expiresAtMs: expiresAtMs))
        }
        return .meshJoin(QrMeshJoinDetails(deviceName: "Mac Studio", os: "macOS", observedIp: "10.0.0.8", region: "Seoul", email: "jun@example.com", hostFingerprint: "fp", expiresAtMs: expiresAtMs))
    }

    func approve(_ request: QrApprovalRequest, hostID: String, verifyCode: String) async throws {
        approveCount += 1
        codes.append(verifyCode)
        if suspendFirstApprove && approveCount == 1 {
            await withCheckedContinuation { (cont: CheckedContinuation<Void, Never>) in
                release = cont
                entered = true
                waiter?.resume()
                waiter = nil
            }
        }
        if let thrown { throw thrown }
    }

    func requestKeyBinding(hostID: String, pairingGen: Int) async throws -> QrApprovalKeyBindingResult {
        bindingGens.append(pairingGen)
        if let bindingError {
            self.bindingError = nil
            throw bindingError
        }
        return bindingResult
    }

    func markCallerReturned() {
        callerReturned = true
        waiter?.resume()
        waiter = nil
    }

    func waitUntilEnteredOrReturned() async -> Bool {
        if entered || callerReturned { return entered }
        await withCheckedContinuation { (cont: CheckedContinuation<Void, Never>) in
            if entered || callerReturned {
                cont.resume()
            } else {
                waiter = cont
            }
        }
        return entered
    }

    func releaseApprove() {
        release?.resume()
        release = nil
    }
}

struct Boom: Error, LocalizedError, Equatable {
    var message: String
    var errorDescription: String? { message }
}

actor RecProjects: ProjectsManagerClient {
    var projects: [ManagedProjectGroup]
    var environments: [AddProjectEnvironment]
    var pinned: [(String, Bool)] = []
    var archived: [(String, Bool)] = []
    var removed: [String] = []
    var removedMembers: [[ManagedProjectMember]] = []
    var added: [String] = []
    var created: [String] = []
    var cloned: [String] = []
    var cloneDestinations: [String] = []
    var failUnarchive = false
    var arrives = true
    func setArrives(_ value: Bool) { arrives = value }
    func trackedCloneLog() -> [(String, String, String, String)] { trackedClones }
    func cloneLog() -> [String] { cloned }
    func addedLog() -> [String] { added }

    init(projects: [ManagedProjectGroup], environments: [AddProjectEnvironment] = []) {
        self.projects = projects
        self.environments = environments
    }

    func loadProjects() async throws -> [ManagedProjectGroup] { projects }
    func loadEnvironments() async throws -> [AddProjectEnvironment] { environments }
    func setPinned(groupID: String, pinned: Bool) async throws { self.pinned.append((groupID, pinned)) }
    func setArchived(groupID: String, archived: Bool) async throws {
        self.archived.append((groupID, archived))
        if failUnarchive { throw Boom(message: "offline") }
        if let index = projects.firstIndex(where: { $0.id == groupID }) {
            projects[index].isArchived = archived
        }
    }
    func rename(groupID: String, title: String) async throws {}
    func remove(groupID: String) async throws { removed.append(groupID) }
    func removeMembers(groupID: String, members: [ManagedProjectMember]) async throws { removedMembers.append(members) }
    func setThreadEnvMode(groupID: String, mode: ProjectThreadEnvMode) async throws {}
    func setSubmoduleMode(groupID: String, mode: ProjectWorktreeSubmoduleMode) async throws {}
    func addLocalProject(environmentID: String, path: String) async throws -> ManagedProjectGroup {
        added.append(path)
        return sampleGroup(id: "added", title: path, root: path, environmentID: environmentID)
    }
    func createNewProject(environmentID: String, name: String) async throws -> NewProjectCreation {
        created.append(name)
        return NewProjectCreation(projectID: "created", workspaceRoot: "/tmp/" + name)
    }
    func publishRepository(environmentID: String, cwd: String, providerID: String, repository: String) async throws {}
    var trackedClones: [(String, String, String, String)] = []
    func startProjectClone(environmentID: String, projectID: String, title: String, remoteURL: String, destinationPath: String) async throws -> String {
        trackedClones.append((projectID, title, remoteURL, destinationPath))
        return "tracked-1"
    }
    func waitForProject(environmentID: String, projectID: String, timeoutMs: Int) async -> ManagedProjectGroup? {
        guard arrives else { return nil }
        return sampleGroup(id: projectID, title: projectID, root: "/tmp/" + projectID, environmentID: environmentID)
    }
    func lookupRepository(environmentID: String, providerID: String, query: String) async throws -> AddProjectRepositoryRef {
        AddProjectRepositoryRef(title: query, remoteURL: "https://example.dev/" + query)
    }
    func cloneRepository(environmentID: String, remoteURL: String, destinationPath: String) async throws -> ManagedProjectGroup {
        cloneDestinations.append(destinationPath)
        cloned.append(remoteURL)
        return sampleGroup(id: "cloned", title: remoteURL, root: destinationPath, environmentID: environmentID)
    }
    func setOperate(_ id: String, _ value: Bool) {
        if let index = projects.firstIndex(where: { $0.id == id }) { projects[index].canOperate = value }
    }
    func failNextUnarchive() { failUnarchive = true }
    func insert(_ group: ManagedProjectGroup) { projects.append(group) }
}

func sampleGroup(id: String, title: String, root: String, environmentID: String, archived: Bool = false, online: Bool = true, canOrganize: Bool = true, canOperate: Bool = true, canonical: String? = nil) -> ManagedProjectGroup {
    ManagedProjectGroup(
        id: id,
        displayName: title,
        members: [
            ManagedProjectMember(projectId: id + "-p", environmentId: environmentID, environmentLabel: "Mac Studio", title: title, workspaceRoot: root, isOnline: online, repositoryCanonicalKey: canonical),
        ],
        groupMemberCount: 1,
        hasOtherMembers: false,
        isPinned: false,
        isArchived: archived,
        canOrganize: canOrganize,
        canOperate: canOperate
    )
}

func member(_ title: String, env: String = "e1", project: String = "p1", path: String, label: String? = "Mac Studio") -> ManagedProjectMember {
    ManagedProjectMember(projectId: project, environmentId: env, environmentLabel: label, title: title, workspaceRoot: path, isOnline: true)
}

actor GateShareStore: IncomingShareStore {
    var drafts: [IncomingShareDraft] = []
    var writeCount = 0
    var failWrite = false
    private var release: CheckedContinuation<Void, Never>?
    private var waiter: CheckedContinuation<Void, Never>?
    private var entered = false
    private var callerReturned = false

    func load() async throws -> [IncomingShareDraft] { drafts }
    func write(_ draft: IncomingShareDraft) async throws {
        writeCount += 1
        if failWrite {
            await withCheckedContinuation { (cont: CheckedContinuation<Void, Never>) in
                release = cont
                entered = true
                waiter?.resume()
                waiter = nil
            }
            throw Boom(message: "disk full")
        }
        if let index = drafts.firstIndex(where: { $0.id == draft.id }) {
            drafts[index] = draft
        } else {
            drafts.append(draft)
        }
    }
    func remove(id: String) async throws { drafts.removeAll { $0.id == id } }
    func markRefreshReturned() {
        callerReturned = true
        waiter?.resume()
        waiter = nil
    }
    func waitUntilWriteEnteredOrReturned() async -> Bool {
        if entered || callerReturned { return entered }
        await withCheckedContinuation { (cont: CheckedContinuation<Void, Never>) in
            if entered || callerReturned {
                cont.resume()
            } else {
                waiter = cont
            }
        }
        return entered
    }
    func releaseWrite() {
        release?.resume()
        release = nil
    }
    func seed(_ drafts: [IncomingShareDraft]) { self.drafts = drafts }
    func failNextWrite() { failWrite = true }
}

actor RecNative: IncomingShareNativeSource {
    var payloads: [IncomingSharePayload]
    var clearCount = 0
    init(_ payloads: [IncomingSharePayload] = []) { self.payloads = payloads }
    func pendingPayloads() async throws -> [IncomingSharePayload] { payloads }
    func clear() async { clearCount += 1; payloads = [] }
}

func cloudInput(
    id: String = "thr",
    provider: String? = "pt",
    driver: String = "cursorCloud",
    runs: [CloudRunRecord],
    task: CloudProviderTask? = nil,
    root: String? = nil,
    retry: Bool = true
) -> CloudRunProjectionInput {
    CloudRunProjectionInput(id: id, providerThreadID: provider, driver: driver, runs: runs, task: task, rootErrorMessage: root, retryAllowedByProvider: retry)
}

func runRecord(_ id: String, _ ordinal: Int, _ status: CloudRunAppStatus, requested: Int64, started: Int64? = nil, completed: Int64? = nil, text: String? = nil) -> CloudRunRecord {
    CloudRunRecord(id: id, ordinal: ordinal, status: status, requestedAtMs: requested, startedAtMs: started, completedAtMs: completed, userText: text)
}

actor ThrowingAccountClient: CloudAccountClient {
    func loadSnapshot() async throws -> CloudAccountSnapshot { .signedOut }
    func startGoogleSignIn() async throws -> CloudAccountSnapshot {
        throw CloudClientError(message: "Bearer super-secret-token eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiJqdW4ifQ.sig")
    }
    func continueBrowserSignIn() async throws -> CloudAccountSnapshot { .signedOut }
    func cancelBrowserSignIn() async throws -> CloudAccountSnapshot { .signedOut }
    func startAppleSignIn() async throws -> CloudAccountSnapshot { .signedOut }
    func requestMachineApproval(nodeId: String) async throws -> CloudAccountSnapshot { .signedOut }
    func completeApprovedMachineConnection(nodeId: String) async throws -> CloudAccountSnapshot? { nil }
    func signOut() async throws -> CloudAccountSnapshot { .signedOut }
}

actor RecRuns: CloudRunClient {
    var inputs: [CloudRunProjectionInput]
    var retries: [(String, String)] = []
    var openResult = true
    init(_ inputs: [CloudRunProjectionInput]) { self.inputs = inputs }
    func loadRuns() async throws -> [CloudRunProjectionInput] { inputs }
    func retry(threadId: String, runId: String) async throws -> CloudRunProjectionInput {
        retries.append((threadId, runId))
        guard let found = inputs.first(where: { $0.id == threadId }) else { throw Boom(message: "missing") }
        return found
    }
    func open(url: URL) async -> Bool { openResult }
    func setOpen(_ value: Bool) { openResult = value }
}

@MainActor
func makeWave12QR(
    clock: Wave12CManualClock,
    client: ScriptQrClient,
    authorizer: any BiometricApprovalAuthorizer,
    expires: Int64
) -> QrApprovalViewModel {
    QrApprovalViewModel(
        request: QrApprovalRequest(kind: .meshJoin, challengeID: "c1", approverNodeID: "host", payloadExpiresAtMs: expires),
        hosts: [QrApprovalHostOption(id: "host", label: "Mac Studio", connected: true)],
        client: client,
        authorizer: authorizer,
        now: { clock.now() }
    )
}
