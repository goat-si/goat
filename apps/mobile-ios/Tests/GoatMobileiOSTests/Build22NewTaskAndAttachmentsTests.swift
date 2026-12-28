import Foundation
import Network
import SwiftUI
import WebKit
import XCTest
@testable import GoatMobileiOSCore

/// Build 22 lane I5: New Task pull requests, provider slash commands, image paste, PR checkout, shared files, and the
/// ZIP and document attachment viewers (audit P1-03, P1-04, P1-08, P1-20, P1-39, P1-40, P1-46).
@MainActor
final class Build22NewTaskAndAttachmentsTests: XCTestCase {
    private let directory = FileManager.default.temporaryDirectory
        .appendingPathComponent("b22-i5-\(UUID().uuidString)", isDirectory: true)

    override func setUpWithError() throws {
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
    }

    override func tearDownWithError() throws { try? FileManager.default.removeItem(at: directory) }

    private func makeStore() -> NewTaskDraftStore {
        NewTaskDraftStore(fileURL: directory.appendingPathComponent("drafts/drafts.json"), scheduler: { _, work in work() })
    }

    private func makeModels(_ client: any GoatCoreClientProtocol) async -> (NewTaskFlowStore, NewTaskDraftModelCache) {
        let flow = NewTaskFlowStore(client: client, store: makeStore())
        await flow.loadContext()
        return (flow, NewTaskDraftModelCache(flow: flow))
    }

    private func workOnPullRequest(_ number: Int = 42, id: String = "pr-draft") -> GoatThreadDraft {
        GoatThreadDraft(
            requestId: id, environmentId: "mac-studio", projectId: "proj-goat", defaultMachine: false,
            extras: ["prompt": "Review this change", "pullRequestNumber": "\(number)", "pullRequestRepository": "goat-si/goat"]
        )
    }

    private static func source(_ relativePath: String) throws -> String {
        let root = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
        return try String(contentsOf: root.appendingPathComponent("Sources/Features/" + relativePath), encoding: .utf8)
    }

    func testWorkOnPullRequestChecksOutTheHeadBeforeTheThreadStarts() async throws {
        let client = Build22PullRequestClient()
        let (flow, models) = await makeModels(client)
        let model = models.model(for: workOnPullRequest())
        guard await waitUntilPolled("the pull request branch is chosen", {
            flow.store.record(model.draftId)?.workspace.branch?.name == "feature/pr-42"
        }) else { return }
        XCTAssertEqual(flow.store.record(model.draftId)?.workspace.mode, .worktree)
        let ref = await model.send()
        XCTAssertNotNil(ref, model.alert?.message ?? "")
        XCTAssertEqual(client.events, ["detail", "prepare", "enqueue"])
        XCTAssertEqual(client.prepared.first?.reference, "https://github.com/goat-si/goat/pull/42")
        XCTAssertEqual(client.prepared.first?.cwd, "/Users/jun/Developer/goat")
        XCTAssertEqual(client.prepared.first?.mode, .worktree)
        let started = try XCTUnwrap(client.enqueued.first)
        XCTAssertEqual(started.workspace.worktreePath, "/wt/pr-42")
        XCTAssertEqual(started.workspace.branch?.name, "goat/pr-42")
        XCTAssertEqual(started.cwd, "/wt/pr-42")
        XCTAssertNil(started.currentCheckoutBranch)
    }

    func testPullRequestLinksMatchTheHostsCanonicalRepositoryKey() async {
        let client = PreviewGoatCoreClient()
        var context = client.newTaskContext
        for index in context.projects.indices where context.projects[index].repositoryIdentity == "goat-si/goat" {
            context.projects[index].repositoryIdentity = "github.com/goat-si/goat"
        }
        client.newTaskContext = context
        let (flow, _) = await makeModels(client)
        XCTAssertEqual(flow.linkedProject(for: PromptLinkRepository(owner: "goat-si", name: "goat"))?.id, "proj-goat")
        XCTAssertNil(flow.linkedProject(for: PromptLinkRepository(owner: "si", name: "goat")))
    }

    func testSharedFilesAndImagesArriveInTheNewTaskDraft() async throws {
        let file = directory.appendingPathComponent("report.txt")
        try Data("build logs".utf8).write(to: file)
        let png = Data([0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x01])
        let shareID = "share-\(UUID().uuidString)"
        let share = share(shareID, attachments: [
            IncomingShareAttachment(id: "\(shareID)-file-0", type: "file", name: "report.txt", mimeType: "text/plain", sizeBytes: 10, fileURI: file.absoluteString),
            IncomingShareAttachment(id: "\(shareID)-image-1", type: "image", name: "shot.png", mimeType: "image/png", sizeBytes: png.count, dataURL: "data:image/png;base64,\(png.base64EncodedString())"),
        ], text: "Check these")
        let (flow, models) = await makeModels(PreviewGoatCoreClient())
        let model = models.model(for: IncomingShareDraftRouter.makeThreadDraft(from: share))
        guard await waitUntilPolled("shared files are attached", { model.attachments.count == 2 }) else { return }
        XCTAssertEqual(model.text, "Check these")
        XCTAssertEqual(model.attachments.map(\.fileName), ["report.txt", "shot.png"])
        XCTAssertEqual(model.attachments.map(\.mimeType), ["text/plain", "image/png"])
        let urls = try model.attachments.map { try XCTUnwrap(URL(string: $0.localURI)) }
        XCTAssertEqual(try Data(contentsOf: urls[0]), Data("build logs".utf8))
        XCTAssertEqual(try Data(contentsOf: urls[1]), png)
        XCTAssertTrue(urls.allSatisfy { $0.path.contains("/drafts/attachments/") }, "the draft owns its copies")
        _ = models.model(for: IncomingShareDraftRouter.makeThreadDraft(from: share))
        await flow.finishAttaching(draftId: model.draftId)
        XCTAssertEqual(flow.store.record(model.draftId)?.attachments.count, 2, "opening the route again adds nothing")
    }

    func testComposerAndRoutesAreWired() throws {
        let composer = try Self.source("Threads/NewTask/NewTaskDraftComposer.swift")
        XCTAssertTrue(composer.contains("onPasteImages: { payloads in"))
        let menus = try Self.source("Threads/NewTask/NewTaskComposerTriggerMenus.swift")
        XCTAssertFalse(menus.contains("providerCommands: []"))
        XCTAssertFalse(menus.contains("found.kind != .pullRequest"))
        for path in ["Threads/Detail/SentAttachmentDestination.swift", "Threads/NewTask/NewTaskFilesRoutes.swift"] {
            let text = try Self.source(path)
            XCTAssertTrue(text.contains("ZipArchiveView("), path)
            XCTAssertTrue(text.contains("AttachmentDocumentViewer("), path)
        }
    }

    private var linksURL: URL { directory.appendingPathComponent("drafts/pull-requests.json") }

    private func makeFlow(
        _ client: any GoatCoreClientProtocol, store: NewTaskDraftStore? = nil, handoff: IncomingShareAttachmentHandoff = IncomingShareAttachmentHandoff(directory: nil)
    ) async -> NewTaskFlowStore {
        let flow = NewTaskFlowStore(client: client, store: store ?? makeStore(), pullRequestLinksURL: linksURL, shareHandoff: handoff)
        await flow.loadContext()
        return flow
    }

    private func readyPullRequestDraft(_ client: Build22PullRequestClient) async -> (NewTaskFlowStore, NewTaskDraftViewModel) {
        let flow = await makeFlow(client)
        let model = NewTaskDraftModelCache(flow: flow).model(for: workOnPullRequest())
        _ = await waitUntilPolled("lookup done", { flow.store.record(model.draftId)?.workspace.mode == .worktree })
        return (flow, model)
    }

    func testAPullRequestThatCannotBeLoadedSaysSoAndLeavesTheDefaultBranch() async {
        let client = Build22PullRequestClient()
        client.detailError = .rpcFailure(message: "404")
        let flow = await makeFlow(client)
        let model = NewTaskDraftModelCache(flow: flow).model(for: workOnPullRequest())
        guard await waitUntilPolled("notice", { model.draftNotice != nil }) else { return }
        XCTAssertEqual(model.draftNotice, "Pull request #42 could not be loaded, so this task starts from your default branch.")
        XCTAssertNil(flow.pullRequestLinks[model.draftId])
        XCTAssertEqual(flow.store.record(model.draftId)?.workspace.mode, .local)
    }

    func testTwoSendsDuringASlowLookupStartOneThreadOnTheHead() async {
        let client = Build22PullRequestClient()
        client.detailDelay = .milliseconds(200)
        let flow = await makeFlow(client)
        let model = NewTaskDraftModelCache(flow: flow).model(for: workOnPullRequest())
        async let first = model.send()
        async let second = model.send()
        let refs = await [first, second].compactMap { $0 }
        XCTAssertEqual(refs.count, 1, model.alert?.message ?? "")
        XCTAssertEqual(client.events, ["detail", "prepare", "enqueue"])
        XCTAssertFalse(model.isSubmitting)
    }

    func testARefusedCheckoutKeepsTheDraftAndStartsNothing() async {
        let cases: [(String, (Build22PullRequestClient) -> Void, String)] = [
            ("stale head", { $0.isOnHead = false }, "The PR worktree could not advance to the latest commit. Your message is still in this draft."),
            ("no worktree", { $0.preparedPath = nil }, "The PR worktree could not advance to the latest commit. Your message is still in this draft."),
            ("host error", { $0.prepareError = .rpcFailure(message: "dirty worktree") }, GoatCoreError.rpcFailure(message: "dirty worktree").localizedDescription),
        ]
        for (name, arrange, message) in cases {
            let client = Build22PullRequestClient()
            let (flow, model) = await readyPullRequestDraft(client)
            arrange(client)
            let ref = await model.send()
            XCTAssertNil(ref, name)
            XCTAssertEqual(model.alert, NewTaskDraftAlert(title: "Could not check out PR #42", message: message), name)
            XCTAssertTrue(client.enqueued.isEmpty, name)
            XCTAssertEqual(flow.store.record(model.draftId)?.text, "Review this change", name)
            XCTAssertNil(flow.store.record(model.draftId)?.pendingSubmission, name)
            XCTAssertFalse(model.isSubmitting, name)
            flow.store.remove(model.draftId)
            try? FileManager.default.removeItem(at: directory.appendingPathComponent("drafts"))
        }
    }

    func testAnOfflineMachineNeverQueuesAPullRequestDraft() async {
        let client = Build22PullRequestClient()
        let (flow, model) = await readyPullRequestDraft(client)
        client.base.newTaskContext.environments[0].phase = .offline
        await flow.loadContext()
        let ref = await model.send()
        XCTAssertNil(ref)
        XCTAssertEqual(model.alert?.title, "Could not check out PR #42")
        XCTAssertEqual(client.events, ["detail"])
    }

    func testARetryAfterALostAnswerRepeatsTheSameCheckoutEvenAfterARestart() async {
        let client = Build22PullRequestClient()
        let (flow, model) = await readyPullRequestDraft(client)
        client.enqueueError = .rpcFailure(message: "timed out")
        let lost = await model.send()
        XCTAssertNil(lost)
        flow.store.flush()
        client.enqueueError = nil
        client.preparedPath = "/wt/other"
        let restarted = await makeFlow(client)
        let again = NewTaskDraftModelCache(flow: restarted).model(for: workOnPullRequest())
        let ref = await again.send()
        XCTAssertNotNil(ref, again.alert?.message ?? "")
        XCTAssertEqual(client.events, ["detail", "prepare", "enqueue", "enqueue"])
        XCTAssertEqual(client.enqueued.map(\.workspace), [client.enqueued[0].workspace, client.enqueued[0].workspace])
        XCTAssertEqual(Set(client.enqueued.map(\.commandId)).count, 1)
    }

    func testARestartDuringTheLookupStillWaitsForThePullRequest() async {
        let client = Build22PullRequestClient()
        client.base.newTaskContext.environments[0].phase = .offline
        client.detailError = .environmentOffline(environmentID: "mac-studio")
        let flow = await makeFlow(client)
        let model = NewTaskDraftModelCache(flow: flow).model(for: workOnPullRequest())
        let offline = await model.send()
        XCTAssertNil(offline)
        XCTAssertTrue(flow.isPullRequestPending(model.draftId), "an unreachable machine keeps the pull request")
        flow.store.flush()
        client.detailError = nil
        client.base.newTaskContext.environments[0].phase = .connected
        let restarted = await makeFlow(client)
        let again = NewTaskDraftModelCache(flow: restarted).model(for: workOnPullRequest())
        let ref = await again.send()
        XCTAssertNotNil(ref, again.alert?.message ?? "")
        XCTAssertEqual(client.enqueued.first?.workspace.worktreePath, "/wt/pr-42")
    }

    func testChoosingABranchOrProjectReplacesThePullRequestAndLateAnswersChangeNothing() async {
        let client = Build22PullRequestClient()
        client.detailDelay = .milliseconds(200)
        let flow = await makeFlow(client)
        let model = NewTaskDraftModelCache(flow: flow).model(for: workOnPullRequest())
        flow.store.update(model.draftId) { $0.workspace.mode = .worktree }
        let lookup = flow.pullRequestLookups[model.draftId]
        let picked = await flow.selectBranch(NewTaskBranchRef(name: "release"), draftId: model.draftId)
        XCTAssertTrue(picked)
        _ = await lookup?.value
        XCTAssertEqual(flow.store.record(model.draftId)?.workspace.branch?.name, "release")
        _ = await model.send()
        XCTAssertTrue(client.prepared.isEmpty)
        XCTAssertEqual(client.enqueued.first?.workspace.branch?.name, "release")
        let other = NewTaskDraftModelCache(flow: flow).model(for: workOnPullRequest(7, id: "pr-7"))
        XCTAssertNil(flow.chooseProject(environmentId: "mac-studio", projectId: "proj-kim-wiki", retargeting: other.draftId))
        XCTAssertNil(flow.pullRequestLinks[other.draftId])
    }

    func testALookupThatEndsDuringALocalCheckoutLeavesThePickedBranch() async {
        let client = Build22PullRequestClient()
        (client.detailDelay, client.switchDelay) = (.milliseconds(50), .milliseconds(300))
        let flow = await makeFlow(client)
        let draftId = NewTaskDraftModelCache(flow: flow).model(for: workOnPullRequest()).draftId
        let lookup = flow.pullRequestLookups[draftId]
        let picked = await flow.selectBranch(NewTaskBranchRef(name: "topic"), draftId: draftId)
        XCTAssertTrue(picked, flow.checkoutErrors[draftId] ?? "")
        _ = await lookup?.value
        XCTAssertEqual(flow.store.record(draftId)?.workspace.mode, .local)
        XCTAssertEqual(flow.store.record(draftId)?.workspace.branch?.name, "topic")
    }

    func testSwitchingAPullRequestDraftToLocalStartsInTheFolderAsItIs() async {
        let client = Build22PullRequestClient()
        let (_, model) = await readyPullRequestDraft(client)
        model.toggleWorkspaceMode()
        _ = await model.send()
        XCTAssertTrue(client.prepared.isEmpty)
        XCTAssertEqual(client.enqueued.first?.workspace.mode, .local)
        XCTAssertNil(client.enqueued.first?.workspace.branch)
        XCTAssertNil(client.enqueued.first?.currentCheckoutBranch)
    }

    func testARelayedMachineIsNeverAskedForACheckout() async throws {
        let client = Build22PullRequestClient()
        let relayed = try XCTUnwrap(client.base.fleetTargetsByEnvironmentID.keys.sorted().first)
        let flow = await makeFlow(client)
        let model = NewTaskDraftModelCache(flow: flow).model(for: GoatThreadDraft(
            requestId: "relayed", environmentId: relayed, projectId: "p",
            extras: ["pullRequestNumber": "42", "pullRequestRepository": "goat-si/goat"]
        ))
        XCTAssertEqual(model.draftNotice, "Pull request #42 cannot be checked out on this machine, so this task starts from your default branch.")
        XCTAssertNil(flow.pullRequestLinks[model.draftId])
        XCTAssertTrue(client.events.isEmpty)
    }

    func testAPullRequestLinkOpensADraftOnItsHead() async {
        let client = Build22PullRequestClient()
        let flow = await makeFlow(client)
        flow.receivePromptLink(PromptLinksResolver.parseNewThreadLink(query: "pr=goat-si%2Fgoat%2342&prompt=Review"))
        guard let draftId = flow.activeDraftId else { return XCTFail("no draft opened") }
        guard await waitUntilPolled("head branch", { flow.store.record(draftId)?.workspace.branch?.name == "feature/pr-42" }) else { return }
        XCTAssertEqual(flow.store.record(draftId)?.text, "Review")
        XCTAssertEqual(flow.draftNotices[draftId], "This prompt came from a link. Read it before you send.")
    }

    private func share(_ id: String, attachments: [IncomingShareAttachment], text: String = "Look") -> IncomingShareDraft {
        // As in the app: the share extension never names a project.
        IncomingShareDraft(id: id, createdAtMs: 1, destination: nil, text: text, attachments: attachments)
    }

    private func textAttachment(_ id: String, _ contents: String) throws -> IncomingShareAttachment {
        let url = directory.appendingPathComponent("\(id).txt")
        try Data(contents.utf8).write(to: url)
        return IncomingShareAttachment(id: id, type: "file", name: "\(id).txt", mimeType: "text/plain", sizeBytes: contents.utf8.count, fileURI: url.absoluteString)
    }

    func testAShareSurvivesTheAppStoppingBeforeItsDraftOpens() async throws {
        let handoffs = directory.appendingPathComponent("handoff", isDirectory: true)
        let first = IncomingShareAttachmentHandoff(directory: handoffs)
        _ = IncomingShareDraftRouter.makeThreadDraft(from: share("share-kill", attachments: [try textAttachment("a", "one")]), handoff: first)
        await first.settle()
        // A new process: nothing in memory, the inbox entry is gone, only the handoff file is left.
        let flow = await makeFlow(PreviewGoatCoreClient(), handoff: IncomingShareAttachmentHandoff(directory: handoffs))
        await flow.finishAttaching(draftId: "share-kill")
        let row = try XCTUnwrap(NewTaskPendingDrafts.rows(from: flow.store.records).first { $0.draftId == "share-kill" }, "Unsent lists the draft")
        XCTAssertFalse(row.projectId.isEmpty)
        XCTAssertEqual(flow.store.record("share-kill")?.text, "Look")
        XCTAssertEqual(flow.store.record("share-kill")?.attachments.map(\.fileName), ["a.txt"])
        XCTAssertEqual(IncomingShareAttachmentHandoff(directory: handoffs).storedIDs(), [], "a saved share is not replayed again")
    }

    func testAShareOpenedWithoutAProjectGetsOneOnTheNextLaunch() async throws {
        let handoffs = directory.appendingPathComponent("handoff", isDirectory: true)
        let handoff = IncomingShareAttachmentHandoff(directory: handoffs)
        let flow = await makeFlow(PreviewGoatCoreClient(), handoff: handoff)
        let opened = IncomingShareDraftRouter.makeThreadDraft(from: share("share-open", attachments: [try textAttachment("a", "one")]), handoff: handoff)
        let model = NewTaskDraftModelCache(flow: flow).model(for: opened)
        await flow.finishAttaching(draftId: "share-open")
        await flow.loadContext()
        await flow.finishAttaching(draftId: "share-open")
        XCTAssertNil(flow.store.record("share-open")?.projectId, "the open draft is left to the person")
        model.removeAttachment(id: "a")
        flow.store.flush()
        XCTAssertEqual(handoff.storedIDs(), ["share-open"])
        let nextHandoff = IncomingShareAttachmentHandoff(directory: handoffs)
        let next = await makeFlow(PreviewGoatCoreClient(), handoff: nextHandoff)
        next.defaultProject = { NewTaskProjectRef(environmentId: "mac-studio", projectId: "proj-kim-wiki") }
        await next.finishAttaching(draftId: "share-open")
        XCTAssertEqual(next.store.record("share-open")?.projectId, "proj-kim-wiki")
        XCTAssertEqual(next.store.record("share-open")?.attachments, [], "a removed file stays removed")
        // Each handoff removes files on its own queue, which the first one does not wait for.
        await nextHandoff.settle()
        XCTAssertEqual(handoff.storedIDs(), [])
    }

    func testAShareWaitsForUnreadableDraftsAndNamesFilesItCannotRead() async throws {
        let handoffs = directory.appendingPathComponent("handoff", isDirectory: true)
        let handoff = IncomingShareAttachmentHandoff(directory: handoffs)
        let draftsURL = directory.appendingPathComponent("drafts/drafts.json")
        try FileManager.default.createDirectory(at: draftsURL.deletingLastPathComponent(), withIntermediateDirectories: true)
        try Data("not json".utf8).write(to: draftsURL)
        let flow = await makeFlow(PreviewGoatCoreClient(), handoff: handoff)
        XCTAssertTrue(flow.store.hydrationFailed)
        let broken = IncomingShareAttachment(id: "b", type: "image", name: "bad.png", mimeType: "image/png", sizeBytes: 3, dataURL: "data:image/png;base64,***")
        let model = NewTaskDraftModelCache(flow: flow).model(for: IncomingShareDraftRouter.makeThreadDraft(
            from: share("share-wait", attachments: [try textAttachment("a", "one"), broken]), handoff: handoff
        ))
        XCTAssertEqual(handoff.storedIDs(), ["share-wait"])
        try FileManager.default.removeItem(at: draftsURL)
        model.retryPersistence()
        guard await waitUntilPolled("replayed", { flow.store.record("share-wait")?.attachments.count == 1 }) else { return }
        await flow.finishAttaching(draftId: "share-wait")
        XCTAssertEqual(model.draftNotice, "Could not attach bad.png.")
        XCTAssertEqual(handoff.storedIDs(), [])
    }

    func testAFailedSaveKeepsTheShareForLater() async throws {
        let handoff = IncomingShareAttachmentHandoff(directory: directory.appendingPathComponent("handoff", isDirectory: true))
        // A file where the drafts folder should be: every write fails.
        try Data().write(to: directory.appendingPathComponent("blocked"))
        let store = NewTaskDraftStore(fileURL: directory.appendingPathComponent("blocked/drafts.json"), scheduler: { _, _ in })
        let flow = await makeFlow(PreviewGoatCoreClient(), store: store, handoff: handoff)
        let source = try textAttachment("a", "one")
        _ = NewTaskDraftModelCache(flow: flow).model(for: IncomingShareDraftRouter.makeThreadDraft(from: share("share-full", attachments: [source]), handoff: handoff))
        await flow.finishAttaching(draftId: "share-full")
        XCTAssertEqual(handoff.storedIDs(), ["share-full"])
        XCTAssertTrue(FileManager.default.fileExists(atPath: try XCTUnwrap(URL(string: source.fileURI ?? "")).path))
    }

    func testPastedImagesAttachWithinTheLimits() async throws {
        let flow = await makeFlow(PreviewGoatCoreClient())
        let model = NewTaskDraftModelCache(flow: flow).model(for: GoatThreadDraft(requestId: "paste", environmentId: "mac-studio", projectId: "proj-goat"))
        func image(_ byte: UInt8) -> ComposerPastedImagePayload {
            ComposerPastedImagePayload(data: Data([byte]), mimeType: "image/png", fileExtension: "PNG")
        }
        model.attachPastedImages([image(1), image(2)])
        guard await waitUntilPolled("two images", { model.attachments.count == 2 }) else { return }
        XCTAssertNil(model.alert)
        XCTAssertTrue(model.attachments.allSatisfy { $0.fileName.hasPrefix("pasted-image-") && $0.fileName.hasSuffix(".png") && $0.mimeType == "image/png" })
        XCTAssertEqual(try model.attachments.map { try Data(contentsOf: XCTUnwrap(URL(string: $0.localURI))) }, [Data([1]), Data([2])])
        model.attachPastedImages((0..<9).map { image($0) })
        guard await waitUntilPolled("eight more", { model.attachments.count == 10 }) else { return }
        XCTAssertEqual(model.alert?.message, "Only the first 8 pasted images were attached.")
        model.alert = nil
        model.attachPastedImages([image(9)])
        XCTAssertEqual(model.alert?.message, "Remove attachments until there are fewer than 10.")
        model.removeAttachment(id: model.attachments[0].id)
        model.attachPastedImages([ComposerPastedImagePayload(data: Data(), mimeType: "image/png", fileExtension: "png", wasOversized: true)])
        XCTAssertEqual(model.alert?.message, ComposerClipboardPastePolicy.oversizedErrorMessage(count: 1))
        XCTAssertEqual(model.attachments.count, 9)
    }

    func testASendRightAfterAPasteCarriesTheImage() async {
        let client = Build22PullRequestClient()
        let model = NewTaskDraftModelCache(flow: await makeFlow(client)).model(for: GoatThreadDraft(requestId: "p", environmentId: "mac-studio", projectId: "proj-goat"))
        model.text = "See this"
        model.attachPastedImages([ComposerPastedImagePayload(data: Data([1]), mimeType: "image/png", fileExtension: "png")])
        _ = await model.send()
        XCTAssertEqual(client.enqueued.map(\.attachments.count), [1])
    }

    func testPullRequestRowsMatchNumbersAndWordsAndInsertALink() throws {
        let entries = [
            Build22PullRequestClient.entry(42, title: "Fix login", updatedAtMs: 1),
            Build22PullRequestClient.entry(421, title: "Faster sync", updatedAtMs: 9),
            Build22PullRequestClient.entry(7, title: "Login copy", updatedAtMs: 5),
            Build22PullRequestClient.entry(43, title: "Other project", updatedAtMs: 20, projectId: "other"),
        ]
        func rows(_ text: String) throws -> [ComposerTriggerRow] {
            let trigger = try XCTUnwrap(detectComposerTrigger(text: text, cursorUTF16: text.utf16.count))
            return NewTaskComposerTriggerLogic.pullRequestRows(trigger: trigger, entries: entries, projectID: "proj-goat")
        }
        XCTAssertEqual(try rows("See #").map(\.title), ["#421", "#7", "#42"])
        XCTAssertEqual(try rows("#42").map(\.title), ["#421", "#42"])
        XCTAssertEqual(try rows("#login").map(\.title), ["#7", "#42"])
        let row = try XCTUnwrap(try rows("#7").first)
        XCTAssertEqual(row.subtitle, "Open · Login copy")
        XCTAssertEqual(row.action, .insert("[#7](https://github.com/goat-si/goat/pull/7)"))
        let sent = ComposerContextWireSerializer.plainTextForTitleSeed("Check [#7](https://github.com/goat-si/goat/pull/7)")
        XCTAssertTrue(sent.contains("#7"), "the link survives the wire serializer")
    }

    func testATypedNumberOutsideThePageIsLookedUpAndListErrorsShow() async throws {
        let client = Build22PullRequestClient()
        let project = try XCTUnwrap(client.base.newTaskContext.projects.first)
        client.page = PullRequestListPage(items: [Build22PullRequestClient.entry(7)])
        let found = try await NewTaskComposerTriggerLogic.loadPullRequests(client: client, project: project, query: "42", refresh: false)
        XCTAssertEqual(found.map(\.number), [7, 42])
        XCTAssertEqual(client.listRequests.first?.query, "")
        XCTAssertEqual(client.listRequests.first?.controls.projectId, "proj-goat")
        XCTAssertEqual(client.listRequests.first?.controls.state, .all)
        _ = try await NewTaskComposerTriggerLogic.loadPullRequests(client: client, project: project, query: "login", refresh: true)
        XCTAssertEqual(client.listRequests.last?.query, "login")
        XCTAssertEqual(client.listRequests.last?.refresh, true)
        client.page = PullRequestListPage(items: [], errors: ["gh is signed out"])
        do {
            _ = try await NewTaskComposerTriggerLogic.loadPullRequests(client: client, project: project, query: "", refresh: false)
            XCTFail("the host's error must show")
        } catch { XCTAssertTrue(error.localizedDescription.contains("gh is signed out")) }
        var live = project
        live.repositoryIdentity = "github.com/goat-si/goat"
        XCTAssertEqual(NewTaskComposerTriggerLogic.repositoryName(live), "goat-si/goat")
    }

    func testSlashListsTheSelectedProvidersCommands() throws {
        let client = Build22PullRequestClient()
        client.slashCommands = ["codex-1": [
            ComposerProviderSlashCommand(name: "review", description: "Review changes"), ComposerProviderSlashCommand(name: "compact", description: "Compact"),
            ComposerProviderSlashCommand(name: "feedback", description: "Send feedback"),
        ]]
        let models = [
            ComposerModelOption(id: "gpt", displayName: "GPT", providerLabel: "Codex", providerInstanceID: "codex-1"),
            ComposerModelOption(id: "opus", displayName: "Opus", providerLabel: "Claude", providerInstanceID: "claude-1"),
        ]
        func titles(_ modelID: String) throws -> [String] {
            let provider = NewTaskComposerTriggerLogic.providerCommands(
                client: client, environmentID: "relayed-node", configuration: ComposerConfiguration(modelID: modelID, modelLabel: modelID),
                models: models, cwd: "/repo"
            )
            let trigger = try XCTUnwrap(detectComposerTrigger(text: "/", cursorUTF16: 1))
            return NewTaskComposerTriggerLogic.slashRows(trigger: trigger, skills: [], providerCommands: provider.commands, providerDriver: provider.driver).map(\.title)
        }
        XCTAssertEqual(try titles("gpt"), ["/model", "/status", "/review"], "compact needs a conversation, codex feedback a thread")
        XCTAssertEqual(try titles("opus"), ["/model", "/status"], "never another provider's commands")
        XCTAssertEqual(client.slashLookups.first, "relayed-node|codex-1|/repo")
        XCTAssertTrue(NewTaskComposerTriggerLogic.providerCommands(
            client: client, environmentID: "e", configuration: ComposerConfiguration(modelID: "gone", modelLabel: "gone"), models: [], cwd: nil
        ).commands.isEmpty)
    }

    func testZipListsFiltersAndReadsStoredAndDeflatedFiles() throws {
        let long = Data(String(repeating: "goat ", count: 4000).utf8)
        let archive = try ZipArchive(data: Build22Zip.make([
            .init("src/app/main.swift", Data("print(1)".utf8)),
            .init("src/app/long.txt", long, deflate: true),
            .init("README.md", Data("# Hi".utf8)),
            .init("empty/", Data()),
            .init("보고서.txt", Data("안녕".utf8)),
        ]))
        XCTAssertEqual(archive.fileCount, 4)
        for entry in archive.entries where !entry.isDirectory {
            let expected = ["main.swift": Data("print(1)".utf8), "long.txt": long, "README.md": Data("# Hi".utf8), "보고서.txt": Data("안녕".utf8)][entry.name]
            XCTAssertEqual(try archive.contents(of: entry), expected, entry.path)
        }
        let tree = ZipTreeNode.build(archive.entries)
        let all = ZipTreeNode.rows(tree, collapsed: [], query: "")
        XCTAssertEqual(all.map(\.node.label), ["empty", "src/app", "long.txt", "main.swift", "README.md", "보고서.txt"])
        XCTAssertEqual(all.map(\.depth), [0, 0, 1, 1, 0, 0])
        XCTAssertEqual(ZipTreeNode.rows(tree, collapsed: ["src/app"], query: "").count, 4)
        XCTAssertEqual(ZipTreeNode.rows(tree, collapsed: ["src/app"], query: " APP/L ").map(\.node.label), ["src/app", "long.txt"])
        XCTAssertTrue(ZipTreeNode.rows(tree, collapsed: [], query: "nope").isEmpty)
        XCTAssertEqual(ZipTreeNode.folderLabel("a/b/c/d").prefix, "a/…/c/")
        XCTAssertEqual(ZipTreeNode.folderLabel("a/b").name, "b")
    }

    func testZipRefusesUnsafeAndDamagedArchives() throws {
        func reason(_ data: Data) -> String? {
            do { _ = try ZipArchive(data: data); return nil } catch { return error.localizedDescription }
        }
        for path in ["../evil.txt", "a/../../b", "/etc/passwd", "C:\\x", "a\\b", "a//b", "con.txt", "a/\u{202E}gpj.exe", ".. /x", "a:b", String(repeating: "a/", count: 33) + "x"] {
            XCTAssertNotNil(reason(Build22Zip.make([.init(path, Data("x".utf8))])), path)
        }
        XCTAssertNil(reason(Build22Zip.make([.init("a..b/.config/x", Data("x".utf8))])))
        XCTAssertEqual(reason(Build22Zip.make([.init("A.txt", Data("x".utf8)), .init("a.txt", Data("y".utf8))])), ZipArchiveError.collision.message)
        XCTAssertEqual(reason(Build22Zip.make([.init("a", Data("x".utf8)), .init("a/b", Data("y".utf8))])), ZipArchiveError.collision.message)
        XCTAssertNotNil(reason(Build22Zip.make([.init("link", Data("x".utf8), mode: 0o120777)])))
        XCTAssertEqual(reason(Build22Zip.make([.init("bomb", Data(count: 20 * 1024 * 1024), deflate: true)])), ZipArchiveError.expands.message)
        XCTAssertEqual(reason(Build22Zip.make([.init("lie", Data("x".utf8), declaredSize: 60 * 1024 * 1024)])), ZipArchiveError.damaged.message)
        XCTAssertEqual(reason(Data("not a zip, but long enough to look".utf8)), ZipArchiveError.unreadable.message)
        XCTAssertEqual(reason(Data()), ZipArchiveError.unreadable.message)
        let good = Build22Zip.make([.init("a.txt", Data("hello".utf8))])
        for cut in stride(from: 0, to: good.count, by: 3) { XCTAssertNotNil(reason(good.prefix(cut)), "truncated at \(cut)") }
        XCTAssertNil(reason(good.dropFirst(0)))
        XCTAssertNil(reason((Data([0]) + good).dropFirst()), "a slice with its own start index still reads")
    }

    func testZipEntriesThatCannotBeReadSayWhy() throws {
        let wide = try ZipArchive(data: Build22Zip.make([.init("a.txt", Data("hello".utf8))], zip64: true))
        XCTAssertEqual(try wide.contents(of: wide.entries[0]), Data("hello".utf8), "ZIP64 directory")
        func failure(_ item: Build22Zip.Item) throws -> String? {
            let archive = try ZipArchive(data: Build22Zip.make([item]))
            do { _ = try archive.contents(of: archive.entries[0]); return nil } catch { return error.localizedDescription }
        }
        XCTAssertEqual(try failure(.init("a", Data("x".utf8), flags: 1)), "This file is password protected.")
        XCTAssertEqual(try failure(.init("a", Data("x".utf8), crc: 1)), "This file is damaged inside the ZIP.")
        XCTAssertEqual(try failure(.init("a", Data(repeating: 7, count: 500), deflate: true, declaredSize: 400)), "This file is damaged inside the ZIP.")
        XCTAssertEqual(try failure(.init("a", Data("x".utf8), method: 14)), "This file uses a compression method that cannot be opened here.")
    }

    func testDocumentKindsAndModes() {
        func kind(_ name: String, _ mime: String = "") -> AttachmentDocument.Kind { AttachmentDocument(name: name, mimeType: mime).kind }
        let kinds: [(String, String, AttachmentDocument.Kind)] = [
            ("a.MD", "", .markdown), ("a", "text/markdown; charset=utf-8", .markdown), ("a.html", "text/plain", .html),
            ("a.pdf", "application/octet-stream", .pdf), ("a.zip", "application/octet-stream", .archive), ("a.mov", "", .video),
            ("a.mp3", "audio/mpeg", .audio), ("notes.txt", "text/plain", .text),
            ("report.docx", "application/vnd.openxmlformats-officedocument.wordprocessingml.document", .other),
        ]
        for (name, mime, expected) in kinds { XCTAssertEqual(kind(name, mime), expected, "\(name) \(mime)") }
        XCTAssertFalse(AttachmentDocument(name: "report.docx", mimeType: "").readsAsText(name: "report.docx"))
        XCTAssertTrue(AttachmentDocument(name: "Makefile", mimeType: "").readsAsText(name: "Makefile"))
        XCTAssertEqual(AttachmentDocument(name: "a.csv", mimeType: "text/csv").renderedMode, .table)
        XCTAssertEqual(AttachmentDocument(name: "a.md", mimeType: "").renderedMode, .markdown)
        XCTAssertNil(AttachmentDocument(name: "a.txt", mimeType: "text/plain").renderedMode)
        for name in ["a.docx", "a.xlsx", "a.pdf", "a.png", "a.epub", "a.usdz"] { XCTAssertTrue(AttachmentDocument.hasQuickLookContent(name: name), name) }
        for name in ["a.bin", "a.dmg", "a.tar", "a.7z", "noextension", "a.unknownext", "a.html", "a.xhtml", "a.webarchive"] {
            XCTAssertFalse(AttachmentDocument.hasQuickLookContent(name: name), name)
        }
    }

    func testTextIsCutOnACharacterAndBinaryIsNotText() throws {
        for (text, limit) in [("ab한글", 3), ("ab한글", 4), ("ab한글", 5), ("a😀", 2), ("a😀", 4), ("aé", 2)] {
            let decoded = try XCTUnwrap(AttachmentDocument.decodeText(Data(text.utf8), limit: limit), "\(text) at \(limit)")
            XCTAssertTrue(decoded.truncated)
            XCTAssertTrue(text.hasPrefix(decoded.text), "\(text) at \(limit)")
        }
        XCTAssertEqual(AttachmentDocument.decodeText(Data("한글".utf8))?.text, "한글")
        XCTAssertNil(AttachmentDocument.decodeText(Data([65, 0, 66])))
        XCTAssertNil(AttachmentDocument.decodeText(Data([0xFF, 0xFE, 0x41])))
    }

    func testAttachmentSourceReadsNoMoreThanAsked() async throws {
        let url = directory.appendingPathComponent("big.log")
        try Data(repeating: 65, count: 5000).write(to: url)
        let bounded = try await AttachmentDocumentSource.file(url).read(maxBytes: 100)
        let whole = try await AttachmentDocumentSource.file(url).read()
        XCTAssertEqual([bounded.count, whole.count], [100, 5000])
        let archive = try ZipArchive(data: Build22Zip.make([.init("a", Data("x".utf8), crc: 1)]))
        do {
            _ = try await AttachmentDocumentSource.zipEntry(archive, archive.entries[0]).read()
            XCTFail("the reason must reach the viewer")
        } catch { XCTAssertEqual(error as? ZipArchiveError, .damagedEntry) }
    }

    func testPasteInlineMovesTheTextOnceAndKeepsTheDraftWhenItDoesNotFit() async throws {
        let flow = await makeFlow(PreviewGoatCoreClient())
        let draftId = flow.activate(GoatThreadDraft(requestId: "inline", environmentId: "mac-studio", projectId: "proj-goat"))
        flow.store.update(draftId) { $0.text = "Before" }
        let added = await flow.addDraftFile(name: "pasted.txt", mimeType: "text/plain", data: Data("body".utf8))
        XCTAssertNil(added)
        let id = try XCTUnwrap(flow.store.record(draftId)?.attachments.first?.id)
        XCTAssertNotNil(flow.pasteAttachmentInline(id, text: String(repeating: "a", count: 25_001)))
        XCTAssertEqual(flow.store.record(draftId)?.attachments.count, 1)
        XCTAssertNil(flow.pasteAttachmentInline(id, text: "body"))
        XCTAssertEqual(flow.store.record(draftId)?.text, "Before\n\nbody")
        XCTAssertEqual(flow.store.record(draftId)?.attachments.count, 0)
        XCTAssertNotNil(flow.pasteAttachmentInline(id, text: "body"), "a second tap pastes nothing")
        XCTAssertEqual(AttachmentPasteInline.merge(current: String(repeating: "a", count: 119_999), paste: "bb"), .exceedsInputLimit)
        XCTAssertEqual(AttachmentPasteInline.merge(current: "a\n", paste: "b"), .text("a\nb"))
    }

    func testZipFilesAreAddedToTheDraftWithinItsLimits() async throws {
        let client = PreviewGoatCoreClient()
        client.newTaskContext.maxAttachments = 1
        let flow = await makeFlow(client)
        let draftId = flow.activate(GoatThreadDraft(requestId: "zip", environmentId: "mac-studio", projectId: "proj-goat"))
        let tooBig = await flow.addDraftFile(name: "big.png", mimeType: "image/png", data: Data(count: 10 * 1024 * 1024 + 1))
        XCTAssertNotNil(tooBig)
        let first = await flow.addDraftFile(name: "a.txt", mimeType: "text/plain", data: Data("a".utf8))
        XCTAssertNil(first)
        let full = await flow.addDraftFile(name: "b.txt", mimeType: "text/plain", data: Data("b".utf8))
        XCTAssertEqual(full, "This message already has as many attachments as it can hold.")
        let item = try XCTUnwrap(flow.store.record(draftId)?.attachmentItems.first)
        XCTAssertEqual(try Data(contentsOf: XCTUnwrap(URL(string: item.localURI))), Data("a".utf8), "the draft keeps its own copy")
    }

    func testSentZipFilesAreStagedInTheThreadComposer() async throws {
        let detail = ThreadDetailViewModel(threadID: "thr-1", machineID: "mac-studio", client: PreviewGoatCoreClient())
        let message = await SentAttachmentContent.add(try SentAttachmentFile(data: Data("hello".utf8), name: "notes.txt"), to: detail)
        XCTAssertNil(message)
        XCTAssertEqual(detail.stagedAttachments.map(\.fileName), ["notes.txt"])
        detail.removeStagedAttachment(id: detail.stagedAttachments[0].id)
        await detail.waitForPendingAttachmentCleanup()
    }

    func testHTMLPreviewConnectsToNothing() async throws {
        let blocked = try await Build22Listener(), control = try await Build22Listener()
        func page(_ port: UInt16) -> String {
            let base = "http://127.0.0.1:\(port)"
            return "<link rel=preconnect href='\(base)'><link rel=stylesheet href='\(base)/a.css'><img src='\(base)/a.png'><iframe src='\(base)/f'></iframe><p>Hi</p>"
        }
        let preview = AttachmentStaticHTMLView(html: page(blocked.port), rules: try await AttachmentStaticHTMLView.networkBlock())
        let coordinator = AttachmentStaticHTMLView.Coordinator(openURL: OpenURLAction { _ in .handled })
        let view = preview.makeWebView(coordinator)
        guard await waitUntilPolled("the preview loads", { !view.isLoading && view.url != nil }) else { return }
        // The same page without the block connects, and by then the preview has had at least as long.
        let open = WKWebView(frame: .zero, configuration: FileWebPreview.makeConfiguration())
        open.loadHTMLString(AttachmentStaticHTMLView.document(page(control.port)), baseURL: nil)
        guard await waitUntilPolled("the unblocked page connects", { control.connections > 0 }) else { return }
        XCTAssertEqual(blocked.connections, 0)
    }

    func testHTMLPreviewRunsNothingAndLoadsNothing() async throws {
        let page = AttachmentStaticHTMLView.document("<h1>Hi</h1>")
        XCTAssertTrue(page.contains("default-src 'none'"))
        XCTAssertTrue(page.hasSuffix("<h1>Hi</h1>"))
        let rules = try await AttachmentStaticHTMLView.networkBlock()
        XCTAssertFalse(AttachmentStaticHTMLView.makeConfiguration(rules: rules).defaultWebpagePreferences.allowsContentJavaScript)
        typealias Policy = AttachmentStaticHTMLView.Coordinator
        func verdict(_ url: String, tapped: Bool) -> [Bool] {
            let result = Policy.allows(URL(string: url), tapped: tapped)
            return [result.load, result.external]
        }
        for (url, tapped, expected) in [
            ("about:blank", false, [true, false]), ("about:blank#part", true, [true, false]), ("https://example.com", false, [false, false]),
            ("https://example.com", true, [false, true]), ("file:///etc/passwd", true, [false, false]), ("javascript:alert(1)", true, [false, false]),
        ] { XCTAssertEqual(verdict(url, tapped: tapped), expected, "\(url) tapped: \(tapped)") }
    }
}

/// Counts connections to a local port.
final class Build22Listener: @unchecked Sendable {
    private let listener: NWListener, lock = NSLock()
    private var count = 0
    var connections: Int { lock.withLock { count } }
    var port: UInt16 { listener.port?.rawValue ?? 0 }

    init() async throws {
        listener = try NWListener(using: .tcp, on: .any)
        listener.newConnectionHandler = { [weak self] connection in
            self?.lock.withLock { self?.count += 1 }
            connection.cancel()
        }
        listener.start(queue: .global())
        guard await waitUntilPolled("the listener is ready", { port != 0 }) else { throw CancellationError() }
    }

    deinit { listener.cancel() }
}

/// Writes small ZIP files, with overrides for the ways an archive can lie.
enum Build22Zip {
    struct Item {
        var path: String, data: Data, deflate: Bool, mode: UInt32, declaredSize: Int?, flags: UInt16, crc: UInt32?, method: UInt16?
        init(_ path: String, _ data: Data, deflate: Bool = false, mode: UInt32 = 0o100644, declaredSize: Int? = nil, flags: UInt16 = 0, crc: UInt32? = nil, method: UInt16? = nil) {
            self.path = path; self.data = data; self.deflate = deflate; self.mode = mode
            self.declaredSize = declaredSize; self.flags = flags; self.crc = crc; self.method = method
        }
    }

    private static func le<T: FixedWidthInteger>(_ value: T) -> Data { withUnsafeBytes(of: value.littleEndian) { Data($0) } }

    static func make(_ items: [Item], zip64: Bool = false) -> Data {
        var body = Data(), directory = Data()
        for item in items {
            let packed = item.deflate ? (try! (item.data as NSData).compressed(using: .zlib)) as Data : item.data
            let name = Data(item.path.utf8), method = item.method ?? (item.deflate ? 8 : 0)
            let shared = le(item.flags) + le(method) + le(UInt32(0)) + le(item.crc ?? ZipArchive.crc32(item.data))
                + le(UInt32(packed.count)) + le(UInt32(item.declaredSize ?? item.data.count)) + le(UInt16(name.count)) + le(UInt16(0))
            directory += le(UInt32(0x0201_4b50)) + le(UInt16(0x0314)) + le(UInt16(20)) + shared
                + le(UInt16(0)) + le(UInt16(0)) + le(UInt16(0)) + le(item.mode << 16) + le(UInt32(body.count)) + name
            body += le(UInt32(0x0403_4b50)) + le(UInt16(20)) + shared + name + packed
        }
        let count = le(UInt16(items.count))
        if zip64 {
            var out = body
            out.append(directory)
            let total = UInt64(items.count), record = UInt64(body.count + directory.count)
            for part in [le(UInt32(0x0606_4b50)), le(UInt64(44)), le(UInt16(45)), le(UInt16(45)), le(UInt64(0)), le(total), le(total)] { out.append(part) }
            for part in [le(UInt64(directory.count)), le(UInt64(body.count)), le(UInt32(0x0706_4b50)), le(UInt32(0)), le(record), le(UInt32(1))] { out.append(part) }
            for part in [le(UInt32(0x0605_4b50)), le(UInt32(0)), le(UInt64.max), le(UInt32.max), le(UInt16(0))] { out.append(part) }
            return out
        }
        return body + directory + le(UInt32(0x0605_4b50)) + le(UInt16(0)) + le(UInt16(0)) + count + count
            + le(UInt32(directory.count)) + le(UInt32(body.count)) + le(UInt16(0))
    }
}

/// Preview data plus recorded pull request lookups, checkouts and thread starts, in call order.
final class Build22PullRequestClient: GoatCoreClientForwarding, GoatGitAndWorkspaceOpsClientProtocol, GoatCoreComposerCatalogProviding, @unchecked Sendable {
    struct Prepared: Equatable { let environmentID: String?; let cwd: String; let reference: String; let mode: GitPreparePullRequestMode }

    let base = PreviewGoatCoreClient()
    private let lock = NSLock()
    private var _events: [String] = [], _slashLookups: [String] = []
    private var _prepared: [Prepared] = [], _enqueued: [NewTaskEnqueueRequest] = [], _listRequests: [PullRequestListRequest] = []
    var detailError: GoatCoreError?
    var detailDelay: Duration?, switchDelay: Duration?
    var prepareError: GoatCoreError?
    var isOnHead = true
    var preparedPath: String? = "/wt/pr-42"
    var enqueueError: GoatCoreError?
    var page = PullRequestListPage(items: [])
    var slashCommands: [String: [ComposerProviderSlashCommand]] = [:]
    var listRequests: [PullRequestListRequest] { lock.withLock { _listRequests } }
    var slashLookups: [String] { lock.withLock { _slashLookups } }
    var events: [String] { lock.withLock { _events } }
    var prepared: [Prepared] { lock.withLock { _prepared } }
    var enqueued: [NewTaskEnqueueRequest] { lock.withLock { _enqueued } }

    func forwardingTarget(operation: String) async throws -> any GoatCoreClientProtocol { base }
    var readyForwardingTarget: (any GoatCoreClientProtocol)? { base }

    static func entry(_ number: Int, title: String = "Fix login", updatedAtMs: UInt64 = 0, projectId: String = "proj-goat") -> PullRequestListEntry {
        PullRequestListEntry(
            environmentId: "mac-studio", projectId: projectId, repository: "goat-si/goat", number: number, title: title,
            url: "https://github.com/goat-si/goat/pull/\(number)", state: .open, headBranch: "feature/pr-\(number)",
            baseBranch: "main", headSha: "abc", updatedAtMs: updatedAtMs
        )
    }

    private static func answerLate(_ delay: Duration?) async {
        // discipline-allow: test-fixed-sleep the fake host's answer time; tests wait on the lookup, checkout or send itself
        if let delay { try? await Task.sleep(for: delay) }
    }

    func switchNewTaskBranch(environmentId: String, cwd: String, refName: String) async throws -> String? {
        await Self.answerLate(switchDelay)
        return refName
    }

    func loadPullRequestDetailV2(target: GoatPullRequestTarget) async throws -> PullRequestDetailRecord {
        lock.withLock { _events.append("detail") }
        await Self.answerLate(detailDelay)
        if let detailError { throw detailError }
        return PullRequestDetailRecord(entry: Self.entry(target.number), body: "")
    }

    func preparePullRequestThread(environmentID: String?, cwd: String, reference: String, mode: GitPreparePullRequestMode, threadID: String?) async throws -> GitPreparePullRequestThreadOutcome {
        let call = Prepared(environmentID: environmentID, cwd: cwd, reference: reference, mode: mode)
        lock.withLock { _events.append("prepare"); _prepared.append(call) }
        if let prepareError { throw prepareError }
        return GitPreparePullRequestThreadOutcome(
            pullRequest: GitResolvedPullRequestSummary(number: 42, title: "PR", url: reference, baseBranch: "main", headBranch: "feature/pr-42", state: "open"),
            branch: "goat/pr-42", worktreePath: preparedPath, isOnPullRequestHead: isOnHead
        )
    }

    func enqueueNewThread(_ request: NewTaskEnqueueRequest) async throws -> GoatThreadRef {
        lock.withLock { _events.append("enqueue"); _enqueued.append(request) }
        if let enqueueError { throw enqueueError }
        return try await base.enqueueNewThread(request)
    }

    func loadPullRequestList(request: PullRequestListRequest) async throws -> PullRequestListPage {
        lock.withLock { _listRequests.append(request) }
        return page
    }

    func cachedProviderSlashCommands(environmentID: String, providerInstanceID: String?, driver: String?, cwd: String?) -> [ComposerProviderSlashCommand] {
        lock.withLock { _slashLookups.append("\(environmentID)|\(providerInstanceID ?? "")|\(cwd ?? "")") }
        return slashCommands[providerInstanceID ?? ""] ?? []
    }

    func cachedProviderSkills(environmentID: String, providerInstanceID: String?, driver: String?, cwd: String?) -> [LiveProviderSkillRecord] { [] }
    func cachedProviderOffersPlan(environmentID: String, providerInstanceID: String?, driver: String?) -> Bool { false }
    func listDesktopAppsForComposer(environmentID: String, threadID: String?) async throws -> ComposerDesktopAppsResult { ComposerDesktopAppsResult(apps: []) }
    func fetchComputerUseAvailability(environmentID: String) async -> ComposerComputerUseAvailability { .available }

    // Unused parts of the workspace protocol.
    private struct Unused: Error {}
    func loadVcsCommits(threadID: String, runID: String?) async throws -> LocalGitCommitListSnapshot { throw Unused() }
    func writeWorkspaceFile(environmentID: String?, cwd: String, threadID: String, relativePath: String, contents: String, expectedVersion: String?, textFormat: WorkspaceFileTextFormat?) async throws -> WorkspaceFileWrittenResult { throw Unused() }
    func deleteGitBranch(environmentID: String?, cwd: String, branch: String, force: Bool?, threadID: String?) async throws -> GitDeleteBranchOutcome { throw Unused() }
    func loadPullRequestDiffFileContents(target: GoatPullRequestTarget, commit: String?, changeType: PullRequestDiffChangeType, oldPath: String, newPath: String) async throws -> PullRequestDiffFileContentsSnapshot { throw Unused() }
    func refreshVcsUpstream(environmentID: String?, cwd: String, threadID: String?, includePR: Bool?, includeBranchChanges: Bool?) async throws -> ThreadGitStatusSummary { throw Unused() }
    func loadWorkspaceGitStatus(environmentID: String?, cwd: String, threadID: String?) async throws -> WorkspaceGitStatusSnapshot { throw Unused() }
    func searchWorkspaceContents(environmentID: String?, cwd: String, query: String, limit: Int, caseSensitive: Bool, wholeWord: Bool, useRegex: Bool, threadID: String?) async throws -> WorkspaceSearchContentsSnapshot { throw Unused() }
}
