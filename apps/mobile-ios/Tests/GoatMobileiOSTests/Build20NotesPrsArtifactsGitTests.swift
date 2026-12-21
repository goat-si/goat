import Foundation
import XCTest
@testable import GoatMobileiOSCore

@MainActor
final class Build20NotesPrsArtifactsGitTests: XCTestCase {
    private nonisolated static let hubEnvID = "env-b20d-hub"
    private nonisolated static let hubNodeID = "node-b20d-hub"
    private nonisolated static let samplePub = Data(repeating: 0x52, count: 32).base64EncodedString()

    // MARK: - Helpers

    private final class GatedNotesClient: GoatCoreClientForwarding, @unchecked Sendable {
        let base = PreviewGoatCoreClient()
        var readDelay: (@Sendable () async -> Void)?
        var writeDelay: (@Sendable () async -> Void)?
        var readCallCount = 0
        var writeCallCount = 0
        var nextReadDoc: GoatNoteDocument?
        var nextSavedDoc: GoatNoteDocument?
        var currentFeedNotes: [NotesListRow] = []

        func forwardingTarget(operation: String) async throws -> any GoatCoreClientProtocol { base }
        var readyForwardingTarget: (any GoatCoreClientProtocol)? { base }

        func loadNotesFeed(environmentID: String) async throws -> GoatNoteFeedSnapshot {
            GoatNoteFeedSnapshot(notes: currentFeedNotes, truncated: false, canEdit: true, canStartWork: true)
        }

        func readNote(environmentID: String, path: String) async throws -> GoatNoteDocument {
            readCallCount += 1
            if let readDelay { await readDelay() }
            if let nextReadDoc { return nextReadDoc }
            return try await base.readNote(environmentID: environmentID, path: path)
        }

        func writeNote(
            environmentID: String,
            path: String,
            body: String,
            status: GoatNoteStatus,
            baseRevision: String?
        ) async throws -> GoatNoteWriteOutcome {
            writeCallCount += 1
            if let writeDelay { await writeDelay() }
            if let nextSavedDoc { return .saved(nextSavedDoc) }
            return .saved(GoatNoteDocument(
                environmentID: environmentID,
                path: path,
                title: GoatNoteDocument.defaultTitle(forPath: path),
                body: body,
                status: status,
                pinned: false,
                revision: "rev-saved-\(writeCallCount)"
            ))
        }
    }

    private final class AsyncGate: @unchecked Sendable {
        private let lock = NSLock()
        private var enteredContinuation: CheckedContinuation<Void, Never>?
        private var releaseContinuation: CheckedContinuation<Void, Never>?
        private var hasEntered = false
        private var isReleased = false

        func enterAndWait() async {
            let entered: CheckedContinuation<Void, Never>? = lock.withLock {
                hasEntered = true
                let c = enteredContinuation
                enteredContinuation = nil
                return c
            }
            entered?.resume()
            await withCheckedContinuation { (cont: CheckedContinuation<Void, Never>) in
                let shouldResumeImmediately: Bool = lock.withLock {
                    if isReleased { return true }
                    releaseContinuation = cont
                    return false
                }
                if shouldResumeImmediately { cont.resume() }
            }
        }

        func waitUntilEntered() async {
            await withCheckedContinuation { (cont: CheckedContinuation<Void, Never>) in
                let alreadyEntered: Bool = lock.withLock {
                    if hasEntered { return true }
                    enteredContinuation = cont
                    return false
                }
                if alreadyEntered { cont.resume() }
            }
        }

        func release() {
            let cont: CheckedContinuation<Void, Never>? = lock.withLock {
                isReleased = true
                let c = releaseContinuation
                releaseContinuation = nil
                return c
            }
            cont?.resume()
        }
    }

    private final class PRRaceMockClient: GoatCoreClientForwarding, @unchecked Sendable {
        let base = PreviewGoatCoreClient()
        var setViewedHandler: (@Sendable ([String: Bool]) async throws -> Set<String>)?
        var loadViewedHandler: (@Sendable () async throws -> Set<String>)?
        var runActionCalls: [PullRequestMutationAction] = []

        func forwardingTarget(operation: String) async throws -> any GoatCoreClientProtocol { base }
        var readyForwardingTarget: (any GoatCoreClientProtocol)? { base }

        func loadPullRequestFilesViewed(target: GoatPullRequestTarget) async throws -> Set<String> {
            if let loadViewedHandler { return try await loadViewedHandler() }
            return []
        }

        func setPullRequestFilesViewed(
            target: GoatPullRequestTarget,
            updates: [String: Bool]
        ) async throws -> Set<String> {
            if let setViewedHandler { return try await setViewedHandler(updates) }
            return Set(updates.filter(\.value).keys)
        }

        func runPullRequestAction(
            target: GoatPullRequestTarget,
            action: PullRequestMutationAction
        ) async throws -> PullRequestDetailRecord {
            runActionCalls.append(action)
            if case .mergeStack = action {
                throw GoatCoreError.rpcFailure(message: "Stack merge is not supported over mobile WebSocket.")
            }
            return try await base.runPullRequestAction(target: target, action: action)
        }
    }

    private final class RaceArtifactsClient: GoatArtifactsClientProtocol, @unchecked Sendable {
        private let lock = NSLock()
        private var currentArtifact: ArtifactRecord
        private var currentVersions: [ArtifactVersionRecord]
        private var textByVersion: [Int: String]
        private var eventContinuation: AsyncStream<ArtifactChangeEvent>.Continuation?

        var renameGate: AsyncGate?
        var updateGate: AsyncGate?
        var getGate: AsyncGate?
        var pinGate: AsyncGate?
        var renameCallCount = 0
        var starCallCount = 0
        var updateCallCount = 0
        var getCallCount = 0
        var pinCallCount = 0

        init() {
            let now = Date()
            let art = ArtifactRecord(
                artifactId: "art_b20d",
                title: "Build 20 Plan",
                kind: "markdown",
                latestVersion: 1,
                latestVersionId: "ver-1",
                updatedAt: now,
                createdAt: now,
                starred: false,
                versionCount: 1,
                pinnedCount: 0
            )
            let v1 = ArtifactVersionRecord(
                artifactId: "art_b20d",
                version: 1,
                versionId: "ver-1",
                contentSha256: "sha-1",
                rawBytes: 12,
                pinned: false,
                change: "Initial",
                createdAt: now
            )
            self.currentArtifact = art
            self.currentVersions = [v1]
            self.textByVersion = [1: "# Initial v1"]
        }

        func emitLiveChange(artifact: ArtifactRecord, deleted: Bool = false) {
            _ = lock.withLock {
                eventContinuation?.yield(ArtifactChangeEvent(
                    machineID: "mac-studio",
                    artifact: artifact,
                    deleted: deleted,
                    cacheEpoch: UInt64(artifact.latestVersion)
                ))
            }
        }

        func listArtifacts(machineID: String) async throws -> [ArtifactRecord] {
            lock.withLock { [currentArtifact] }
        }

        func getArtifact(machineID: String, artifactID: String) async throws -> ArtifactDetail {
            lock.withLock { getCallCount += 1 }
            if let getGate { await getGate.enterAndWait() }
            return lock.withLock { ArtifactDetail(artifact: currentArtifact, versions: currentVersions) }
        }

        func readArtifactText(machineID: String, artifactID: String, version: Int) async throws -> ArtifactText {
            lock.withLock {
                let ver = currentVersions.first(where: { $0.version == version }) ?? currentVersions[0]
                return ArtifactText(artifact: currentArtifact, version: ver, text: textByVersion[version] ?? "")
            }
        }

        func setArtifactPinned(machineID: String, artifactID: String, version: Int, pinned: Bool) async throws -> ArtifactDetail {
            lock.withLock { pinCallCount += 1 }
            if let pinGate { await pinGate.enterAndWait() }
            return lock.withLock { ArtifactDetail(artifact: currentArtifact, versions: currentVersions) }
        }

        func renameArtifact(machineID: String, artifactID: String, title: String) async throws -> ArtifactDetail {
            lock.withLock { renameCallCount += 1 }
            if let renameGate { await renameGate.enterAndWait() }
            return lock.withLock {
                let updated = ArtifactRecord(
                    artifactId: currentArtifact.artifactId,
                    title: title,
                    kind: currentArtifact.kind,
                    latestVersion: currentArtifact.latestVersion,
                    latestVersionId: currentArtifact.latestVersionId,
                    updatedAt: Date(),
                    createdAt: currentArtifact.createdAt,
                    starred: currentArtifact.starred,
                    versionCount: currentArtifact.versionCount,
                    pinnedCount: currentArtifact.pinnedCount
                )
                currentArtifact = updated
                return ArtifactDetail(artifact: updated, versions: currentVersions)
            }
        }

        func setArtifactStarred(machineID: String, artifactID: String, starred: Bool) async throws -> ArtifactDetail {
            lock.withLock {
                starCallCount += 1
                let updated = ArtifactRecord(
                    artifactId: currentArtifact.artifactId,
                    title: currentArtifact.title,
                    kind: currentArtifact.kind,
                    latestVersion: currentArtifact.latestVersion,
                    latestVersionId: currentArtifact.latestVersionId,
                    updatedAt: Date(),
                    createdAt: currentArtifact.createdAt,
                    starred: starred,
                    versionCount: currentArtifact.versionCount,
                    pinnedCount: currentArtifact.pinnedCount
                )
                currentArtifact = updated
                return ArtifactDetail(artifact: updated, versions: currentVersions)
            }
        }

        func deleteArtifact(machineID: String, artifactID: String, expectedVersion: Int) async throws {}

        func restoreArtifact(machineID: String, artifactID: String, version: Int, expectedVersion: Int) async throws -> ArtifactWrite {
            lock.withLock {
                let nextVer = currentArtifact.latestVersion + 1
                let v = ArtifactVersionRecord(
                    artifactId: currentArtifact.artifactId,
                    version: nextVer,
                    versionId: "ver-\(nextVer)",
                    contentSha256: "sha-\(nextVer)",
                    rawBytes: 16,
                    pinned: false,
                    change: "Restored v\(version)",
                    createdAt: Date()
                )
                let updated = ArtifactRecord(
                    artifactId: currentArtifact.artifactId,
                    title: currentArtifact.title,
                    kind: currentArtifact.kind,
                    latestVersion: nextVer,
                    latestVersionId: v.versionId,
                    updatedAt: Date(),
                    createdAt: currentArtifact.createdAt,
                    starred: currentArtifact.starred,
                    versionCount: nextVer,
                    pinnedCount: currentArtifact.pinnedCount
                )
                currentArtifact = updated
                currentVersions.insert(v, at: 0)
                textByVersion[nextVer] = textByVersion[version] ?? ""
                return ArtifactWrite(artifact: updated, version: v)
            }
        }

        func updateArtifact(machineID: String, artifactID: String, expectedVersion: Int, text: String) async throws -> ArtifactWrite {
            lock.withLock { updateCallCount += 1 }
            if let updateGate { await updateGate.enterAndWait() }
            let result: ArtifactWrite = lock.withLock {
                let nextVer = currentArtifact.latestVersion + 1
                let v = ArtifactVersionRecord(
                    artifactId: currentArtifact.artifactId,
                    version: nextVer,
                    versionId: "ver-\(nextVer)",
                    contentSha256: "sha-\(nextVer)",
                    rawBytes: text.utf8.count,
                    pinned: false,
                    change: "Edited",
                    createdAt: Date()
                )
                let updated = ArtifactRecord(
                    artifactId: currentArtifact.artifactId,
                    title: currentArtifact.title,
                    kind: currentArtifact.kind,
                    latestVersion: nextVer,
                    latestVersionId: v.versionId,
                    updatedAt: Date(),
                    createdAt: currentArtifact.createdAt,
                    starred: currentArtifact.starred,
                    versionCount: nextVer,
                    pinnedCount: currentArtifact.pinnedCount
                )
                currentArtifact = updated
                currentVersions.insert(v, at: 0)
                textByVersion[nextVer] = text
                return ArtifactWrite(artifact: updated, version: v)
            }
            // Emit host self-echo immediately on write!
            emitLiveChange(artifact: result.artifact)
            return result
        }

        func subscribeArtifactChanges(machineID: String) -> AsyncStream<ArtifactChangeEvent> {
            AsyncStream { cont in
                self.lock.withLock { self.eventContinuation = cont }
            }
        }
    }

    private final class GitBranchOpsMockClient: GoatCoreClientForwarding, GoatGitAndWorkspaceOpsClientProtocol, @unchecked Sendable {
        let base = PreviewGoatCoreClient()
        var deletedBranches: [String] = []
        var checkoutBranchResult: ThreadGitStatusSnapshot?

        func forwardingTarget(operation: String) async throws -> any GoatCoreClientProtocol { base }
        var readyForwardingTarget: (any GoatCoreClientProtocol)? { base }

        func checkoutThreadGitBranch(thread: GoatThreadRef, branchName: String) async throws -> ThreadGitStatusSnapshot {
            if let checkoutBranchResult { return checkoutBranchResult }
            return ThreadGitStatusSnapshot(
                isRepo: true,
                refName: branchName,
                isDefaultRef: branchName == "main",
                hasPrimaryRemote: true,
                hasUpstream: false,
                hasWorkingTreeChanges: false,
                workingTreeFiles: [],
                aheadCount: 0,
                behindCount: 0,
                pr: nil,
                sourceControlProviderKind: .github,
                worktreePath: "/work/repo",
                capabilities: ThreadGitCapabilities(
                    canWriteSourceControl: true,
                    canChangeThreadBranch: true,
                    canManageBranchRefs: true,
                    canCreateWorktree: true,
                    gitPullSupported: true,
                    gitTextGenerationAvailable: true
                )
            )
        }

        func loadVcsCommits(threadID: String, runID: String?) async throws -> LocalGitCommitListSnapshot {
            LocalGitCommitListSnapshot(threadID: threadID, commits: [], truncated: false)
        }
        func writeWorkspaceFile(environmentID: String?, cwd: String, threadID: String, relativePath: String, contents: String, expectedVersion: String?, textFormat: WorkspaceFileTextFormat?) async throws -> WorkspaceFileWrittenResult {
            WorkspaceFileWrittenResult(relativePath: relativePath, version: "v1")
        }
        func deleteGitBranch(environmentID: String?, cwd: String, branch: String, force: Bool?, threadID: String?) async throws -> GitDeleteBranchOutcome {
            deletedBranches.append(branch)
            return GitDeleteBranchOutcome(branch: branch, forced: force ?? false, deletedSHA: "deadbeef")
        }
        func preparePullRequestThread(environmentID: String?, cwd: String, reference: String, mode: GitPreparePullRequestMode, threadID: String?) async throws -> GitPreparePullRequestThreadOutcome {
            GitPreparePullRequestThreadOutcome(
                pullRequest: GitResolvedPullRequestSummary(number: 1, title: "PR", url: "https://github.com/goat-si/goat/pull/1", baseBranch: "main", headBranch: "pr", state: "open"),
                branch: "pr",
                worktreePath: cwd,
                isOnPullRequestHead: true
            )
        }
        func loadPullRequestDiffFileContents(target: GoatPullRequestTarget, commit: String?, changeType: PullRequestDiffChangeType, oldPath: String, newPath: String) async throws -> PullRequestDiffFileContentsSnapshot {
            PullRequestDiffFileContentsSnapshot(oldContents: "", newContents: "")
        }
        func refreshVcsUpstream(environmentID: String?, cwd: String, threadID: String?, includePR: Bool?, includeBranchChanges: Bool?) async throws -> ThreadGitStatusSummary {
            ThreadGitStatusSummary(isRepo: true, refName: "main")
        }
        func loadWorkspaceGitStatus(environmentID: String?, cwd: String, threadID: String?) async throws -> WorkspaceGitStatusSnapshot {
            WorkspaceGitStatusSnapshot(entries: [], truncated: false)
        }
        func searchWorkspaceContents(environmentID: String?, cwd: String, query: String, limit: Int, caseSensitive: Bool, wholeWord: Bool, useRegex: Bool, threadID: String?) async throws -> WorkspaceSearchContentsSnapshot {
            WorkspaceSearchContentsSnapshot(matches: [], truncated: false)
        }
    }

    private func makeConnectedLiveHub(
        scopes: [String] = ["orchestration:read", "orchestration:operate", "settings:write"]
    ) async throws -> (LiveGoatCoreClient, FakeNativeClientBridge) {
        let fake = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        store.savePairedMachines([
            PersistedPairedMachineRecord(
                environmentID: Self.hubEnvID,
                nodeID: Self.hubNodeID,
                displayName: "jun's MacBook Pro",
                remoteNoisePubB64: Self.samplePub,
                relays: ["wss://relay.goat.si"],
                direct: [],
                hostAddress: "wss://relay.goat.si",
                routeKindRaw: ConnectionRouteKind.penRelay.rawValue
            ),
        ])
        let client = LiveGoatCoreClient(
            bridge: fake,
            identity: .preview,
            machineStore: store,
            enableNetworkMonitor: false
        )
        _ = try await client.loadWorkspaceSnapshot()
        let hubSocket = fake.openedSockets.first(where: { $0.nodeID == Self.hubNodeID })?.socketID
            ?? "sock-\(Self.hubEnvID)"
        fake.triggerWake(with: NativeChangeBatch(
            changes: [.socketStateChanged(environmentID: Self.hubEnvID, socketID: hubSocket, state: "connected", detail: nil)],
            hasMore: false
        ))
        await client.waitForDrainIdle()
        fake.emitInboundFrame(
            environmentID: Self.hubEnvID,
            socketID: hubSocket,
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "phone_hello",
                "host": ["id": Self.hubNodeID, "name": "jun's MacBook Pro"],
                "scopes": scopes,
            ])
        )
        await client.waitForDrainIdle()
        return (client, fake)
    }

    // MARK: - 1. S1-P0-6: Notes save() wipes in-flight typing & load() races isSaving

    func testS1P06SavePreservesInFlightTypingAndKeepsEditingOpen() async {
        let client = GatedNotesClient()
        let writeGate = AsyncGate()
        client.writeDelay = { await writeGate.enterAndWait() }
        client.nextSavedDoc = GoatNoteDocument(
            environmentID: "studio",
            path: "typing.md",
            title: "typing",
            body: "v1 sent",
            status: .doing,
            revision: "rev-2"
        )
        let outbox = GoatNotesOutboxStore(backend: nil)
        let vm = NoteDetailViewModel(environmentID: "studio", path: "typing.md", client: client, outbox: outbox, startEditing: true)
        vm.body = "v1 sent"
        vm.status = .doing

        let saveTask = Task { await vm.save() }
        await writeGate.waitUntilEntered()

        // User keeps typing while save() is awaiting network response!
        vm.body = "v1 sent + typed during save"
        vm.status = .done
        writeGate.release()

        let saved = await saveTask.value
        XCTAssertTrue(saved)
        XCTAssertEqual(vm.body, "v1 sent + typed during save", "S1-P0-6: save() must NEVER overwrite text typed while writeNote was in flight")
        XCTAssertEqual(vm.status, .done, "S1-P0-6: save() must preserve status changed while writeNote was in flight")
        XCTAssertTrue(vm.isEditing, "S1-P0-6: editor must stay open when newer unsaved typing exists")
        XCTAssertTrue(vm.isDirty, "S1-P0-6: newer typing must remain dirty so user can save again")
        XCTAssertEqual(vm.revision, "rev-2")
    }

    func testS1P06LoadFencesAgainstInFlightSaveAndStaleRead() async {
        let client = GatedNotesClient()
        let writeGate = AsyncGate()
        client.writeDelay = { await writeGate.enterAndWait() }
        let outbox = GoatNotesOutboxStore(backend: nil)
        let vm = NoteDetailViewModel(environmentID: "studio", path: "race.md", client: client, outbox: outbox, startEditing: true)
        vm.body = "fresh local body"
        vm.status = .doing

        let saveTask = Task { await vm.save() }
        await writeGate.waitUntilEntered()

        // Calling load() while isSaving == true must NOT issue readNote or overwrite state.
        await vm.load()
        XCTAssertEqual(client.readCallCount, 0, "S1-P0-6: load() must fence while isSaving is true")
        XCTAssertEqual(vm.body, "fresh local body")

        writeGate.release()
        _ = await saveTask.value

        // Now test stale load() starting BEFORE save() finishes.
        let readGate = AsyncGate()
        client.writeDelay = nil
        client.readDelay = { await readGate.enterAndWait() }
        client.nextReadDoc = GoatNoteDocument(
            environmentID: "studio",
            path: "race.md",
            title: "race",
            body: "stale hub body",
            status: .idea,
            revision: "rev-0"
        )
        let loadTask = Task { await vm.load() }
        await readGate.waitUntilEntered()

        vm.isEditing = true
        vm.body = "newer saved body"
        vm.status = .done
        _ = await vm.save()

        readGate.release()
        await loadTask.value

        XCTAssertEqual(vm.body, "newer saved body", "S1-P0-6: stale readNote returning after save() must NOT snap body back")
        XCTAssertEqual(vm.status, .done, "S1-P0-6: stale readNote returning after save() must NOT snap status back")
    }

    // MARK: - 2. Build 19 Live QA Notes Catch: Empty notes list omits/returns [] without false read-only banner

    func testBuild19LiveQAEmptyNotesListWithOmittedNotesArrayStillUnlocksEdit() async throws {
        let (client, fake) = try await makeConnectedLiveHub(
            scopes: ["orchestration:read", "orchestration:operate", "settings:write"]
        )
        fake.rpcResponder = { method, _ in
            if method == "notes.list" {
                // Server omits empty `notes` array (`skip_serializing_if`) or returns empty `truncated: false`.
                return (true, LiveGoatCoreClientProjections.encodeJSON(["truncated": false]), nil)
            }
            return (true, LiveGoatCoreClientProjections.encodeJSON(["workspaceListing": ["entries": [], "truncated": false]]), nil)
        }

        let feed = try await client.loadNotesFeed(environmentID: Self.hubEnvID)
        XCTAssertTrue(feed.notes.isEmpty)
        XCTAssertTrue(feed.canEdit, "Build 19 QA catch: canonical notes.list returning empty list (omitted notes key) must stay writable")
        XCTAssertTrue(client.canEditNotes(environmentID: Self.hubEnvID))
    }

    // MARK: - 3. S1-P1-9: PR toggleFileViewed cross-file rollback + loadAll snap-back + mergeStack confirmation

    func testS1P19ToggleFileViewedAvoidsCrossFileRollbackAndLoadAllSnapBack() async {
        let client = PRRaceMockClient()
        let gateA = AsyncGate()
        let gateB = AsyncGate()

        client.setViewedHandler = { updates in
            if updates["A.swift"] != nil {
                await gateA.enterAndWait()
                throw GoatCoreError.rpcFailure(message: "Transient failure on A")
            }
            if updates["B.swift"] != nil {
                await gateB.enterAndWait()
                return Set(["B.swift"])
            }
            return []
        }

        let target = GoatPullRequestTarget(
            environmentId: "studio",
            projectId: "p1",
            repository: "goat-si/goat",
            number: 42
        )
        let entry = PullRequestListEntry(
            environmentId: "studio",
            environmentLabel: "Studio",
            projectId: "p1",
            repository: "goat-si/goat",
            number: 42,
            title: "Test PR",
            url: "https://github.com/goat-si/goat/pull/42",
            state: .open,
            isDraft: false,
            headBranch: "feat/b20",
            baseBranch: "goat2",
            headSha: "abc123",
            canWrite: true
        )
        let detail = PullRequestDetailRecord(
            entry: entry,
            body: "body",
            checks: [],
            reviewers: [],
            capabilities: PullRequestCapabilities(
                canWrite: true,
                supportsStackActions: true,
                canToggleFilesViewed: true
            ),
            isConnected: true
        )
        let coordinator = PullRequestCoordinatorStore(client: client)
        let vm = PullRequestDetailViewModel(target: target, coordinator: coordinator, detail: detail)

        // Toggle A (will fail) and B (will succeed) concurrently.
        let taskA = Task { await vm.toggleFileViewed(path: "A.swift") }
        await gateA.waitUntilEntered()
        let taskB = Task { await vm.toggleFileViewed(path: "B.swift") }
        await gateB.waitUntilEntered()

        // B succeeds first -> viewedPaths should contain B (and optimistic A).
        gateB.release()
        await taskB.value
        XCTAssertTrue(vm.viewedPaths.contains("B.swift"))

        // Now A fails -> ONLY A should roll back; B MUST remain viewed!
        gateA.release()
        await taskA.value
        XCTAssertFalse(vm.viewedPaths.contains("A.swift"), "Failed toggle A must revert A")
        XCTAssertTrue(vm.viewedPaths.contains("B.swift"), "S1-P1-9: failed toggle A must NOT cross-rollback succeeded toggle B")

        // Now verify loadAll() while toggle C is in flight does NOT snap C back!
        let gateC = AsyncGate()
        client.setViewedHandler = { updates in
            if updates["C.swift"] != nil {
                await gateC.enterAndWait()
                return Set(["B.swift", "C.swift"])
            }
            return Set(["B.swift"])
        }
        client.loadViewedHandler = { Set(["B.swift"]) }

        let taskC = Task { await vm.toggleFileViewed(path: "C.swift") }
        await gateC.waitUntilEntered()
        XCTAssertTrue(vm.viewedPaths.contains("C.swift"))

        // Concurrent loadAll returns stale viewedPaths without C.
        await vm.loadAll()
        XCTAssertTrue(vm.viewedPaths.contains("C.swift"), "S1-P1-9: loadAll() must NOT snap back in-flight optimistic toggle C")

        gateC.release()
        await taskC.value
        XCTAssertTrue(vm.viewedPaths.contains("C.swift"))
    }

    func testS1P19MergeStackNeverConfirmsWhenUnsupported() async {
        let client = PRRaceMockClient()
        let target = GoatPullRequestTarget(environmentId: "studio", projectId: "p1", repository: "goat-si/goat", number: 77)
        let entry = PullRequestListEntry(
            environmentId: "studio",
            environmentLabel: "Studio",
            projectId: "p1",
            repository: "goat-si/goat",
            number: 77,
            title: "Stacked PR",
            url: "https://github.com/goat-si/goat/pull/77",
            state: .open,
            isDraft: false,
            headBranch: "stack-2",
            baseBranch: "stack-1",
            headSha: "sha-2",
            canWrite: true
        )
        let detail = PullRequestDetailRecord(
            entry: entry,
            body: "",
            checks: [],
            reviewers: [],
            capabilities: PullRequestCapabilities(canWrite: true, supportsStackActions: false),
            isConnected: true
        )
        let coordinator = PullRequestCoordinatorStore(client: client)
        let vm = PullRequestDetailViewModel(target: target, coordinator: coordinator, detail: detail)

        vm.requestConfirmation(for: .mergeStack(
            stackNumber: 1,
            method: .squash,
            expectedHeads: [PullRequestStackExpectedHead(number: 77, headSha: "sha-2")]
        ))
        XCTAssertNil(vm.pendingConfirmation, "S1-P1-9: mergeStack must NOT open a confirmation dialog when stack actions are unsupported")
        XCTAssertTrue(vm.feedbackIsError)
        XCTAssertNotNil(vm.feedbackMessage)
    }

    // MARK: - 4. S1-P1-10: Artifacts self-echo .loading wipe + missing actionBusy

    func testS1P110ArtifactSelfEchoDoesNotWipeAndMutationsGuardActionBusy() async {
        let client = RaceArtifactsClient()
        let route = ArtifactViewerRoute(machineID: "mac-studio", machineLabel: "mac-studio", artifactID: "art_b20d")
        let model = ArtifactViewerModel(route: route, client: client)
        await model.start(connected: true, connecting: false)
        guard case .ready(let initialText, .live) = model.text else {
            return XCTFail("Expected initial live text")
        }
        XCTAssertEqual(initialText, "# Initial v1")

        // 1. Concurrent mutation guard: while rename is in flight, concurrent star MUST be ignored (actionBusy).
        let renameGate = AsyncGate()
        client.renameGate = renameGate
        model.beginRename()
        model.editRename("Renamed v1")
        let renameTask = Task { await model.performRename() }
        await renameGate.waitUntilEntered()
        XCTAssertTrue(model.actionBusy)

        await model.performStar()
        XCTAssertEqual(client.starCallCount, 0, "S1-P1-10: performStar must be blocked while actionBusy is true")

        renameGate.release()
        await renameTask.value
        XCTAssertFalse(model.actionBusy)
        XCTAssertEqual(model.title, "Renamed v1")
        client.renameGate = nil

        // 2. Self-echo from performUpdate must NEVER wipe text back to .loading!
        let liveTask = Task { await model.observeLiveChanges(connected: true) }
        // Let subscription register.
        await Task.yield()

        let getGate = AsyncGate()
        client.getGate = getGate
        let updateTask = Task { await model.performUpdate(text: "# Updated v2") }
        await getGate.waitUntilEntered()

        // While follow-up getArtifact is suspended (and self-echo already arrived on the live stream),
        // model.text must NEVER have been wiped to .loading!
        await Task.yield()
        if case .loading = model.text {
            XCTFail("S1-P1-10: self-echo live event must NOT wipe text to .loading")
        }
        getGate.release()
        let updated = await updateTask.value
        XCTAssertTrue(updated)
        guard case .ready(let afterUpdate, .live) = model.text else {
            return XCTFail("Expected .ready after performUpdate, got \(model.text)")
        }
        XCTAssertEqual(afterUpdate, "# Updated v2")
        XCTAssertEqual(model.version, 2)
        liveTask.cancel()
    }

    // MARK: - 5. S1-P2-2: GitBranchesViewModel checkoutBranch reconciles branches list

    func testS1P22CheckoutBranchUpdatesBranchesCurrentFlagAndWorktreePath() async {
        let client = GitBranchOpsMockClient()
        let thread = GoatThreadRef(environmentId: "studio", threadId: "thr-git-b20")
        let initialStatus = ThreadGitStatusSnapshot(
            isRepo: true,
            refName: "main",
            isDefaultRef: true,
            hasPrimaryRemote: true,
            hasUpstream: true,
            hasWorkingTreeChanges: false,
            workingTreeFiles: [],
            aheadCount: 0,
            behindCount: 0,
            pr: nil,
            sourceControlProviderKind: .github,
            worktreePath: "/work/repo",
            capabilities: ThreadGitCapabilities(
                canWriteSourceControl: true,
                canChangeThreadBranch: true,
                canManageBranchRefs: true,
                canCreateWorktree: true,
                gitPullSupported: true,
                gitTextGenerationAvailable: true
            )
        )
        let mainBranch = ThreadGitBranchEntry(name: "main", current: true, isDefault: true, isRemote: false, worktreePath: "/work/repo")
        let featBranch = ThreadGitBranchEntry(name: "feature/b20", current: false, isDefault: false, isRemote: false, worktreePath: nil)
        let feedback = ThreadGitActionFeedbackStore(successAutoDismissDuration: .zero)
        let vm = GitBranchesViewModel(
            thread: thread,
            client: client,
            feedbackStore: feedback,
            initialStatus: initialStatus,
            initialBranches: [mainBranch, featBranch]
        )

        let ok = await vm.checkoutBranch(featBranch)
        XCTAssertTrue(ok)
        XCTAssertEqual(vm.status?.refName, "feature/b20")
        let updatedMain = vm.branches.first(where: { $0.name == "main" })
        let updatedFeat = vm.branches.first(where: { $0.name == "feature/b20" })
        XCTAssertEqual(updatedMain?.current, false, "S1-P2-2: old branch must clear current flag after checkout")
        XCTAssertNil(updatedMain?.worktreePath, "S1-P2-2: old branch must clear worktreePath after checkout")
        XCTAssertEqual(updatedFeat?.current, true, "S1-P2-2: checked-out branch must become current in branches list")
        XCTAssertEqual(updatedFeat?.worktreePath, "/work/repo", "S1-P2-2: checked-out branch must receive worktreePath")

        // canDeleteBranch & deleteBranch safety + removal
        let deletable = ThreadGitBranchEntry(name: "feature/stale", current: false, isDefault: false, isRemote: false, worktreePath: nil)
        let occupied = ThreadGitBranchEntry(name: "feature/other-wt", current: false, isDefault: false, isRemote: false, worktreePath: "/work/other-wt")
        let vm2 = GitBranchesViewModel(
            thread: thread,
            client: client,
            feedbackStore: feedback,
            initialStatus: initialStatus,
            initialBranches: [mainBranch, deletable, occupied]
        )
        XCTAssertFalse(vm2.canDeleteBranch(mainBranch), "Must never allow deleting current/default branch")
        XCTAssertFalse(vm2.canDeleteBranch(occupied), "Must never allow deleting branch occupied in another worktree")
        XCTAssertTrue(vm2.canDeleteBranch(deletable), "Non-current, non-default, local branch must be deletable")

        let blocked = await vm2.deleteBranch(mainBranch)
        XCTAssertNil(blocked)
        let outcome = await vm2.deleteBranch(deletable)
        XCTAssertEqual(outcome?.branch, "feature/stale")
        XCTAssertEqual(client.deletedBranches, ["feature/stale"])
        XCTAssertFalse(vm2.branches.contains(where: { $0.name == "feature/stale" }), "Deleted branch must be removed from branches list")
    }

    // MARK: - 6. S1-P0-6 List Reload on Return + Build 19 Live QA Access States

    func testS1P06RefreshOnReturnShowsCreatedNoteAndRemovesDeletedZombie() async {
        let client = GatedNotesClient()
        let outbox = GoatNotesOutboxStore(backend: nil)
        let hub = NotesHubOption(id: "studio", label: "Studio", isConnected: true, canEdit: true, accessState: .editable)
        let vm = NotesRouteViewModel(hubs: [hub])

        // Initial load has only old.md
        client.currentFeedNotes = [
            NotesListRow(path: "old.md", title: "old", status: "Idea", sync: .synced),
        ]
        await vm.loadSelectedHubNotes(client: client, outbox: outbox)
        XCTAssertEqual(vm.rows.map(\.path), ["old.md"])

        // User creates brand-new.md, navigates to detail, saves it (outbox cleared, hub now has both).
        vm.newNotePath = "brand-new.md"
        _ = vm.createNote()
        client.currentFeedNotes = [
            NotesListRow(path: "brand-new.md", title: "brand-new", status: "Idea", sync: .synced),
            NotesListRow(path: "old.md", title: "old", status: "Idea", sync: .synced),
        ]
        await vm.refreshOnReturn(client: client, outbox: outbox)
        XCTAssertEqual(Set(vm.rows.map(\.path)), Set(["brand-new.md", "old.md"]), "S1-P0-6: newly created note must appear on return")

        // User deletes old.md on detail and returns -> old.md must NOT remain as a zombie!
        client.currentFeedNotes = [
            NotesListRow(path: "brand-new.md", title: "brand-new", status: "Idea", sync: .synced),
        ]
        await vm.refreshOnReturn(client: client, outbox: outbox)
        XCTAssertEqual(vm.rows.map(\.path), ["brand-new.md"], "S1-P0-6: deleted note must disappear on return")
    }

    func testBuild19LiveQAAccessStatesPreventFalseReadOnlyBannerOnEmptyNotes() async throws {
        // Case A: Connected hub paired via create_phone_invite (orchestration:operate), notes.list returns [].
        let (writableClient, writableFake) = try await makeConnectedLiveHub(
            scopes: ["orchestration:read", "orchestration:operate", "settings:write"]
        )
        // Before loadNotesFeed probes, access state is .checking -> NO premature read-only banner!
        let initialHubs = NotesRouteScreen.makeHubs(
            from: [MachineSummary(id: Self.hubEnvID, name: "jun's MacBook Pro", transportLabel: "Pen", status: .online, activeThreadCount: 0)],
            client: writableClient
        )
        let routeVM = NotesRouteViewModel(hubs: initialHubs)
        XCTAssertEqual(initialHubs.first?.accessState, .checking)
        XCTAssertNil(routeVM.accessBanner(for: initialHubs[0]), "Build 19 QA catch: must NOT flash read-only banner while probing")

        writableFake.rpcResponder = { method, _ in
            if method == "notes.list" {
                return (true, LiveGoatCoreClientProjections.encodeJSON(["notes": [], "truncated": false]), nil)
            }
            return (false, nil, "unknown_method: \(method)")
        }
        await routeVM.loadSelectedHubNotes(client: writableClient)
        XCTAssertEqual(routeVM.selectedHub?.canEdit, true)
        XCTAssertEqual(routeVM.selectedHub?.accessState, .editable)
        XCTAssertNil(routeVM.accessBanner(for: try XCTUnwrap(routeVM.selectedHub)))

        // Case B: Connected GOAT 2 Rust host paired via create_phone_invite (orchestration:operate),
        // where notes.list is unsupported and falls back to empty `~/.goat/notes` workspace_list_entries.
        let (legacyHostClient, legacyFake) = try await makeConnectedLiveHub(
            scopes: ["orchestration:read", "orchestration:operate", "settings:write"]
        )
        legacyFake.rpcResponder = { method, _ in
            if method == "notes.list" {
                return (false, nil, "unknown variant `notes.list`")
            }
            if method == "workspace_list_entries" {
                return (true, LiveGoatCoreClientProjections.encodeJSON(["workspaceListing": ["entries": [], "truncated": false]]), nil)
            }
            return (false, nil, "unexpected \(method)")
        }
        let legacyFeed = try await legacyHostClient.loadNotesFeed(environmentID: Self.hubEnvID)
        XCTAssertTrue(legacyFeed.notes.isEmpty)
        XCTAssertFalse(legacyFeed.canEdit)
        XCTAssertTrue(legacyFeed.canStartWork)
        XCTAssertEqual(legacyFeed.accessState, .hostUnsupported)
        let legacyHub = NotesHubOption(id: Self.hubEnvID, label: "jun's MacBook Pro", isConnected: true, canEdit: false, accessState: legacyFeed.accessState)
        let legacyBanner = routeVM.accessBanner(for: legacyHub, locale: Locale(identifier: "en_US"))
        XCTAssertNotEqual(legacyBanner, "This connection has read-only access.", "Build 19 QA catch: full-scope connection on legacy host must NEVER claim connection is read-only")
        XCTAssertEqual(legacyBanner, "This hub supports viewing notes only.")

        // Case C: Genuine read-only connection (lacks orchestration:operate) DOES show read-only banner.
        let (readOnlyClient, readOnlyFake) = try await makeConnectedLiveHub(scopes: ["orchestration:read"])
        readOnlyFake.rpcResponder = { method, _ in
            if method == "notes.list" {
                return (true, LiveGoatCoreClientProjections.encodeJSON(["notes": [], "truncated": false]), nil)
            }
            return (false, nil, "unknown_method: \(method)")
        }
        let readOnlyFeed = try await readOnlyClient.loadNotesFeed(environmentID: Self.hubEnvID)
        XCTAssertFalse(readOnlyFeed.canEdit)
        XCTAssertEqual(readOnlyFeed.accessState, .connectionReadOnly)
        let readOnlyHub = NotesHubOption(id: Self.hubEnvID, label: "ReadOnly Mac", isConnected: true, canEdit: false, accessState: readOnlyFeed.accessState)
        XCTAssertEqual(routeVM.accessBanner(for: readOnlyHub, locale: Locale(identifier: "en_US")), "This connection has read-only access.")
        XCTAssertEqual(routeVM.accessBanner(for: readOnlyHub, locale: Locale(identifier: "ko_KR")), "이 연결은 읽기 전용이에요.")

        // Case D: Offline hub shows offline notice, NOT read-only connection banner.
        let offlineHub = NotesHubOption(id: "off", label: "Offline Mac", isConnected: false, canEdit: false)
        XCTAssertEqual(offlineHub.accessState, .offline)
        XCTAssertNil(routeVM.accessBanner(for: offlineHub))
    }

    // MARK: - 7. S1-P1-9 LiveGoatCoreClient Stack Merge Capability

    func testS1P19LiveClientReportsStackMergeUnsupportedAndBlocksConfirmation() async throws {
        let (liveClient, _) = try await makeConnectedLiveHub()
        XCTAssertFalse(liveClient.supportsPullRequestStackMerge)

        let target = GoatPullRequestTarget(environmentId: Self.hubEnvID, projectId: "p1", repository: "goat-si/goat", number: 99)
        let entry = PullRequestListEntry(
            environmentId: Self.hubEnvID,
            environmentLabel: "Hub",
            projectId: "p1",
            repository: "goat-si/goat",
            number: 99,
            title: "Stacked",
            url: "https://github.com/goat-si/goat/pull/99",
            state: .open,
            headBranch: "stack-2",
            baseBranch: "stack-1",
            headSha: "sha-99",
            canWrite: true
        )
        // Even if a detail record claims supportsStackActions = true, LiveGoatCoreClient capability gates it off!
        let detail = PullRequestDetailRecord(
            entry: entry,
            body: "",
            checks: [],
            reviewers: [],
            capabilities: PullRequestCapabilities(canWrite: true, supportsStackActions: true),
            isConnected: true
        )
        let coordinator = PullRequestCoordinatorStore(client: liveClient)
        let vm = PullRequestDetailViewModel(target: target, coordinator: coordinator, detail: detail)
        XCTAssertFalse(vm.supportsStackActions)

        vm.requestConfirmation(for: .mergeStack(
            stackNumber: 1,
            method: .squash,
            expectedHeads: [PullRequestStackExpectedHead(number: 99, headSha: "sha-99")]
        ))
        XCTAssertNil(vm.pendingConfirmation)
        XCTAssertTrue(vm.feedbackIsError)
    }

    // MARK: - 8. S2-P1-14 Git & Notes Korean Localization Parity

    func testS2P114GitAndNotesKoreanLocalizationParity() {
        let en = Locale(identifier: "en_US")
        let ko = Locale(identifier: "ko_KR")

        // Notes EN vs KO
        XCTAssertEqual(NotesL10n.title(locale: en), "Notes")
        XCTAssertEqual(NotesL10n.title(locale: ko), "노트")
        XCTAssertEqual(NotesL10n.createNote(locale: en), "Create note")
        XCTAssertEqual(NotesL10n.createNote(locale: ko), "노트 만들기")
        XCTAssertEqual(NotesL10n.emptyNotesTitle(locale: ko), "아직 노트가 없어요.")
        XCTAssertEqual(NotesL10n.compareVersions(locale: ko), "버전 비교")
        XCTAssertEqual(NotesL10n.startWork(locale: ko), "작업 시작")
        XCTAssertEqual(GoatNoteStatus.idea.localizedLabel(locale: ko), "아이디어")
        XCTAssertEqual(GoatNoteStatus.doing.localizedLabel(locale: ko), "진행 중")
        XCTAssertEqual(GoatNoteStatus.done.localizedLabel(locale: ko), "완료")
        XCTAssertEqual(NotesListRow.SyncState.pending.localizedLabel(locale: ko), "이 세션의 초안")
        XCTAssertEqual(NotesListRow.SyncState.conflict.localizedLabel(locale: ko), "충돌 확인 필요")
        XCTAssertEqual(NotesPathValidationError.invalidPath.localizedMessage(locale: ko), "숨김 폴더나 빈 경로 없이 note.md 또는 folder/note.md 형식으로 입력하세요.")

        // Git EN vs KO
        XCTAssertEqual(GitL10n.branchesAndWorktrees(locale: en), "Branches & worktrees")
        XCTAssertEqual(GitL10n.branchesAndWorktrees(locale: ko), "브랜치 및 워크트리")
        XCTAssertEqual(GitL10n.commitChanges(locale: en), "Commit changes")
        XCTAssertEqual(GitL10n.commitChanges(locale: ko), "변경 사항 커밋")
        XCTAssertEqual(GitL10n.deleteBranch(locale: ko), "브랜치 삭제")
        XCTAssertEqual(GitL10n.createWorktree(locale: ko), "워크트리 만들기")
        XCTAssertEqual(GitL10n.featureBranchAndContinue(locale: ko), "새 기능 브랜치에서 계속")

        let cleanStatus = ThreadGitStatusSnapshot(
            isRepo: true,
            refName: "main",
            isDefaultRef: true,
            hasPrimaryRemote: true,
            hasUpstream: true,
            hasWorkingTreeChanges: false,
            workingTreeFiles: [],
            aheadCount: 2,
            behindCount: 1,
            pr: nil,
            sourceControlProviderKind: .github,
            worktreePath: "/work/repo"
        )
        XCTAssertEqual(ThreadGitActionsLogic.statusSummary(cleanStatus, locale: en), "Clean · 2 ahead · 1 behind")
        XCTAssertEqual(ThreadGitActionsLogic.statusSummary(cleanStatus, locale: ko), "깨끗함 · 2개 앞섬 · 1개 뒤처짐")
        XCTAssertEqual(
            ThreadGitActionsLogic.pullLatestRow(behindCount: 3, canWriteSourceControl: true, busy: false, isRepo: true, gitPullSupported: true, locale: ko).description,
            "업스트림보다 커밋 3개 뒤처짐"
        )
        let confirmKO = ThreadGitActionsLogic.resolveDefaultBranchActionDialogCopy(action: .push, branchName: "main", locale: ko)
        XCTAssertEqual(confirmKO.title, "기본 브랜치에 푸시할까요?")
        XCTAssertEqual(confirmKO.continueLabel, "main에 푸시")
        XCTAssertEqual(ThreadGitActionFeedbackStore.runningLabel(for: .commit, locale: ko), "변경 사항 커밋 중")
        XCTAssertEqual(
            ThreadGitActionsLogic.buildSheetMenuRows(status: cleanStatus, isBusy: false, locale: ko).first?.disabledReason,
            "워크트리가 깨끗해요. 커밋하려면 먼저 변경 사항을 만드세요."
        )
    }

    // MARK: - 9. C-Gate R1 Regressions (P1 #1 Delayed phone_hello, P1 #2 Out-of-order PR viewed, P1 #3 PinBusy wedge)

    func testCGateR1P1DelayedPhoneHelloDoesNotPoisonNotesCapabilityAsReadOnly() async throws {
        let fake = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        store.savePairedMachines([
            PersistedPairedMachineRecord(
                environmentID: Self.hubEnvID,
                nodeID: Self.hubNodeID,
                displayName: "jun's MacBook Pro",
                remoteNoisePubB64: Self.samplePub,
                relays: ["wss://relay.goat.si"],
                direct: [],
                hostAddress: "wss://relay.goat.si",
                routeKindRaw: ConnectionRouteKind.penRelay.rawValue
            ),
        ])
        let client = LiveGoatCoreClient(
            bridge: fake,
            identity: .preview,
            machineStore: store,
            enableNetworkMonitor: false
        )
        _ = try await client.loadWorkspaceSnapshot()
        let hubSocket = fake.openedSockets.first(where: { $0.nodeID == Self.hubNodeID })?.socketID
            ?? "sock-\(Self.hubEnvID)"
        fake.triggerWake(with: NativeChangeBatch(
            changes: [.socketStateChanged(environmentID: Self.hubEnvID, socketID: hubSocket, state: "connected", detail: nil)],
            hasMore: false
        ))
        await client.waitForDrainIdle()
        // Notice: `phone_hello` has NOT arrived yet!
        fake.rpcResponder = { method, _ in
            if method == "notes.list" {
                return (true, LiveGoatCoreClientProjections.encodeJSON(["notes": [], "truncated": false]), nil)
            }
            return (false, nil, "unknown_method: \(method)")
        }

        let preHelloFeed = try await client.loadNotesFeed(environmentID: Self.hubEnvID)
        XCTAssertEqual(preHelloFeed.accessState, .checking, "Delayed phone_hello must stay .checking, NEVER .connectionReadOnly")
        XCTAssertFalse(preHelloFeed.canEdit)
        XCTAssertEqual(client.notesAccessState(environmentID: Self.hubEnvID), .checking)

        // Now `phone_hello` arrives with `orchestration:operate` -> immediately unlocks `.editable`!
        fake.emitInboundFrame(
            environmentID: Self.hubEnvID,
            socketID: hubSocket,
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "phone_hello",
                "host": ["id": Self.hubNodeID, "name": "jun's MacBook Pro"],
                "scopes": ["orchestration:read", "orchestration:operate", "settings:write"],
            ])
        )
        await client.waitForDrainIdle()
        XCTAssertEqual(client.notesAccessState(environmentID: Self.hubEnvID), .editable, "After phone_hello arrives, cached host support must immediately unlock .editable")
        XCTAssertTrue(client.canEditNotes(environmentID: Self.hubEnvID))
    }

    func testCGateR1P2ToggleFileViewedOutOfOrderAndDoubleToggleFailureAndFastToggleDuringLoadAll() async {
        let client = PRRaceMockClient()
        let target = GoatPullRequestTarget(environmentId: "studio", projectId: "p1", repository: "goat-si/goat", number: 55)
        let entry = PullRequestListEntry(
            environmentId: "studio", environmentLabel: "Studio", projectId: "p1",
            repository: "goat-si/goat", number: 55, title: "Out of order PR",
            url: "https://github.com/goat-si/goat/pull/55", state: .open,
            headBranch: "feat/r1", baseBranch: "goat2", headSha: "sha55", canWrite: true
        )
        let detail = PullRequestDetailRecord(
            entry: entry, body: "", checks: [], reviewers: [],
            capabilities: PullRequestCapabilities(canWrite: true, canToggleFilesViewed: true),
            isConnected: true
        )
        let coordinator = PullRequestCoordinatorStore(client: client)
        let vm = PullRequestDetailViewModel(target: target, coordinator: coordinator, detail: detail)

        // 1. Out-of-order across two files (A gen 1, B gen 2): B finishes first with {A, B}, A finishes second with stale {A}.
        let gateA = AsyncGate()
        let gateB = AsyncGate()
        client.setViewedHandler = { updates in
            if updates["A.swift"] != nil {
                await gateA.enterAndWait()
                return Set(["A.swift"])
            }
            if updates["B.swift"] != nil {
                await gateB.enterAndWait()
                return Set(["A.swift", "B.swift"])
            }
            return []
        }
        let tA = Task { await vm.toggleFileViewed(path: "A.swift") }
        await gateA.waitUntilEntered()
        let tB = Task { await vm.toggleFileViewed(path: "B.swift") }
        await gateB.waitUntilEntered()
        gateB.release()
        await tB.value
        gateA.release()
        await tA.value
        XCTAssertEqual(vm.viewedPaths, Set(["A.swift", "B.swift"]), "Stale older response for A must NOT wipe newer response for B")

        // 2. Rapid double-toggle on same file D where BOTH fail -> must revert to server-confirmed state (D unviewed), NOT optimistic intermediate!
        let gateD1 = AsyncGate()
        let gateD2 = AsyncGate()
        client.setViewedHandler = { updates in
            if updates["D.swift"] == true {
                await gateD1.enterAndWait()
                throw GoatCoreError.rpcFailure(message: "fail D1")
            }
            if updates["D.swift"] == false {
                await gateD2.enterAndWait()
                throw GoatCoreError.rpcFailure(message: "fail D2")
            }
            return []
        }
        let tD1 = Task { await vm.toggleFileViewed(path: "D.swift") }
        await gateD1.waitUntilEntered()
        let tD2 = Task { await vm.toggleFileViewed(path: "D.swift") }
        await gateD2.waitUntilEntered()
        gateD1.release()
        await tD1.value
        gateD2.release()
        await tD2.value
        XCTAssertFalse(vm.viewedPaths.contains("D.swift"), "Double-toggle failure must restore server-confirmed state, not optimistic intermediate")

        // 3. Fast toggle completing while loadAll() is in flight -> stale loadAll() must NOT snap it back!
        let loadGate = AsyncGate()
        client.loadViewedHandler = {
            await loadGate.enterAndWait()
            return Set(["A.swift", "B.swift"])
        }
        client.setViewedHandler = { _ in Set(["A.swift", "B.swift", "E.swift"]) }
        let loadTask = Task { await vm.loadAll() }
        await loadGate.waitUntilEntered()
        await vm.toggleFileViewed(path: "E.swift")
        XCTAssertTrue(vm.viewedPaths.contains("E.swift"))
        loadGate.release()
        await loadTask.value
        XCTAssertTrue(vm.viewedPaths.contains("E.swift"), "Stale loadAll() started before fast toggle E must NOT snap E back")
    }

    func testCGateR1P3TogglePinNeverWedgesPinBusyWhenLiveUpdateAdvancesOpenGeneration() async {
        let client = RaceArtifactsClient()
        let route = ArtifactViewerRoute(machineID: "mac-studio", machineLabel: "mac-studio", artifactID: "art_b20d")
        let model = ArtifactViewerModel(route: route, client: client)
        await model.start(connected: true, connecting: false)

        let liveTask = Task { await model.observeLiveChanges(connected: true) }
        await Task.yield()

        let pinGate = AsyncGate()
        client.pinGate = pinGate
        let pinTask = Task { await model.togglePin(version: 1, pinned: true) }
        await pinGate.waitUntilEntered()
        XCTAssertTrue(model.pinBusy)

        // While setArtifactPinned is in flight, a remote v2 update arrives and advances openGeneration via open(preserveCurrent: true).
        let now = Date()
        let v2Record = ArtifactRecord(
            artifactId: "art_b20d", title: "Build 20 Plan", kind: "markdown",
            latestVersion: 2, latestVersionId: "ver-2", updatedAt: now, createdAt: now,
            starred: false, versionCount: 2, pinnedCount: 0
        )
        client.emitLiveChange(artifact: v2Record)
        await Task.yield()

        pinGate.release()
        await pinTask.value
        XCTAssertFalse(model.pinBusy, "C-Gate R1 P1 #3: pinBusy must NEVER remain wedged true after concurrent openGeneration increment")
        liveTask.cancel()
    }

    // MARK: - 10. C-Gate R2 Regressions (KO detached HEAD worktreeBaseBranch, quick actions KO, discardEdits outbox cleanup)

    func testCGateR2WorktreeBaseBranchInKoreanDetachedHeadAndQuickActionKOAndNoteDiscardOutbox() async {
        let prevLocale = GoatL10n.activeLocale
        defer { GoatL10n.setActiveLocale(prevLocale) }
        GoatL10n.setActiveLocale(Locale(identifier: "ko_KR"))

        // 1. Detached HEAD in Korean locale must default `worktreeBaseBranch` to "main", never "분리된 HEAD".
        let client = GitBranchOpsMockClient()
        let thread = GoatThreadRef(environmentId: "studio", threadId: "thr-ko-detached")
        let detachedStatus = ThreadGitStatusSnapshot(
            isRepo: true, refName: nil, isDefaultRef: false, hasPrimaryRemote: true,
            hasUpstream: false, hasWorkingTreeChanges: false, workingTreeFiles: [],
            aheadCount: 0, behindCount: 0, pr: nil, sourceControlProviderKind: .github,
            worktreePath: "/work/repo",
            capabilities: ThreadGitCapabilities(canWriteSourceControl: true, canChangeThreadBranch: true, canManageBranchRefs: true, canCreateWorktree: true, gitPullSupported: true, gitTextGenerationAvailable: true)
        )
        let branchesVM = GitBranchesViewModel(thread: thread, client: client, initialStatus: detachedStatus)
        XCTAssertEqual(branchesVM.currentBranchLabel, "분리된 HEAD")
        XCTAssertEqual(branchesVM.worktreeBaseBranch, "main", "C-Gate R2 P1 #1: worktreeBaseBranch must never inherit localized Detached HEAD label")

        // 2. Quick action & Notes error KO localization.
        let quickAction = ThreadGitActionsLogic.resolveQuickAction(status: detachedStatus, isBusy: false, locale: Locale(identifier: "ko_KR"))
        XCTAssertEqual(quickAction.label, "커밋")
        XCTAssertEqual(quickAction.hint, "푸시하거나 PR을 열기 전에 브랜치를 만들고 체크아웃하세요.")
        XCTAssertEqual(NotesL10n.thisHubLabel("Studio", locale: Locale(identifier: "ko_KR")), "이 허브 (Studio)")
        XCTAssertEqual(NotesL10n.noteChangedOnHubError(locale: Locale(identifier: "ko_KR")), "허브에서 이 노트가 변경되었어요. 버전을 비교해 해결하세요.")

        // 3. NoteDetailViewModel.discardEdits removes non-conflict outbox draft.
        let notesClient = GatedNotesClient()
        let outbox = GoatNotesOutboxStore(backend: nil)
        _ = try? outbox.enqueue(environmentID: "studio", path: "discard.md", title: "discard", body: "draft", status: .idea, baseRevision: nil)
        let noteVM = NoteDetailViewModel(environmentID: "studio", path: "discard.md", client: notesClient, outbox: outbox, startEditing: true)
        noteVM.discardEdits()
        XCTAssertNil(outbox.entry(environmentID: "studio", path: "discard.md"), "C-Gate R2 P2 #5: discardEdits must clean up non-conflict outbox draft")
    }
}
