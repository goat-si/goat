import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Build 26, lane 7: what a bot chat asks, edits, links to and shows on a slow connection. Its connectors, channels, tools
/// and Home have test files of their own.
@MainActor
final class Build26BotsConnectorsTests: XCTestCase {
    // MARK: - A queued message is changed where it waits (D2-NEW-01)

    private func queuedRow(files: Int = 1) -> GoatBotChatRow {
        GoatBotChatRow(
            id: "in-1", kind: .user, text: "Look at this", createdAt: Date(timeIntervalSince1970: 0), delivery: .queued,
            attachments: (0..<files).map { ThreadMessageAttachment(id: "a\($0)", kind: .image, name: "photo\($0).jpg", mimeType: "image/jpeg", sizeBytes: 1) }
        )
    }

    func testEditingAQueuedMessageKeepsItsFilesAndItsPlace() async {
        let calls = Build26ChatCalls(), model = model(calls)
        model.replaceRows([queuedRow()])
        await model.editMessageAction(rowID: "in-1")
        XCTAssertEqual(model.composerText, "Look at this")
        XCTAssertEqual(model.rows.map(\.id), ["in-1"], "It still waits on the computer")

        model.composerText = "Look at that"
        model.sendWithComposerTriggers()
        await settle { model.queuedEdit == nil }
        let log = await calls.log
        XCTAssertEqual(log, ["edit in-1 Look at that"], "Nothing is cancelled and nothing is sent again")
        XCTAssertEqual(model.rows.map(\.text), ["Look at that"])
        XCTAssertEqual(model.rows.first?.attachments.map(\.name), ["photo0.jpg"])
        XCTAssertEqual(model.composerText, "")
    }

    func testAKeyTypedIntoAQueuedMessageAsksFirst() async {
        let key = "sk-" + ["Ab3De5Gh", "7Jk9Mn2P", "q4Rs6Tu8"].joined()
        let calls = Build26ChatCalls(), model = model(calls), state = ComposerSecretState.shared
        defer { state.dismissWarning(model.secretScope) }
        model.replaceRows([queuedRow()])
        await model.editMessageAction(rowID: "in-1")
        model.composerText = "Use \(key)"
        await model.submitQueuedEdit()
        XCTAssertEqual(state.warning(in: model.secretScope), .found)
        XCTAssertNotNil(model.queuedEdit, "The edit waits for the person")
        var log = await calls.log
        XCTAssertEqual(log, [])

        state.approve(model.composerText, in: model.secretScope)
        model.sendAfterKeyWarning()
        await settle { model.queuedEdit == nil }
        log = await calls.log
        XCTAssertEqual(log, ["edit in-1 Use \(key)"], "Only after the person agreed to this text")
    }

    func testAnEditWhileOfflineOrAfterAnotherDevicesEditSaysSo() async {
        let calls = Build26ChatCalls(), model = model(calls)
        model.replaceRows([queuedRow()])
        await model.editMessageAction(rowID: "in-1")
        model.composerText = "Mine"
        model.bot?.isConnected = false
        await model.submitQueuedEdit()
        XCTAssertEqual(model.banner, BotL10n.computerOffline("Studio", GoatL10n.activeLocale))
        XCTAssertEqual(model.composerText, "Mine")

        model.bot?.isConnected = true
        var theirs = queuedRow()
        theirs.text = "Theirs"
        model.replaceRows([theirs])
        await model.submitQueuedEdit()
        XCTAssertEqual(model.banner, BotL10n.queuedEditConflict(GoatL10n.activeLocale))
        var log = await calls.log
        XCTAssertEqual(log, [])
        await model.submitQueuedEdit()
        log = await calls.log
        XCTAssertEqual(log, ["edit in-1 Mine"], "Sending again replaces it knowingly")
    }

    func testAnEditKeepsTheComputerOfAThreadLink() async {
        let calls = Build26ChatCalls(), model = model(calls)
        var row = queuedRow()
        row.text = "Read [Thread: Far](thread:env-2:thr_9)"
        model.replaceRows([row])
        await model.editMessageAction(rowID: "in-1")
        XCTAssertEqual(model.shownComposerText, "Read @Far")
        // What the host gets is in Build26AppClientTests.
        XCTAssertEqual(model.composerText, "Read [Far](goat-thread://v1/env-2::thr_9)")
    }

    func testLeavingAnEditChangesNothing() async {
        let calls = Build26ChatCalls(), model = model(calls)
        model.replaceRows([queuedRow()])
        await model.editMessageAction(rowID: "in-1")
        model.cancelQueuedEdit()
        XCTAssertEqual(model.composerText, "")
        XCTAssertEqual(model.rows.map(\.text), ["Look at this"])
        let log = await calls.log
        XCTAssertEqual(log, [])
    }

    func testARefusedEditKeepsTheWords() async {
        let calls = Build26ChatCalls(failure: .rpcFailure(message: "Not queued any more")), model = model(calls)
        model.replaceRows([queuedRow()])
        await model.editMessageAction(rowID: "in-1")
        model.composerText = "New words"
        await model.submitQueuedEdit()
        XCTAssertEqual(model.composerText, "New words")
        XCTAssertNotNil(model.banner)
        XCTAssertNotNil(model.queuedEdit)
    }

    func testWordsForAMessageTheBotAlreadyTookBecomeANewMessage() async {
        let calls = Build26ChatCalls(), model = model(calls)
        model.replaceRows([queuedRow()])
        await model.editMessageAction(rowID: "in-1")
        var started = queuedRow()
        started.delivery = .sent
        model.replaceRows([started])
        await model.submitQueuedEdit()
        XCTAssertNil(model.queuedEdit)
        XCTAssertEqual(model.composerText, "Look at this")
        XCTAssertEqual(model.banner, BotL10n.queuedEditTooLate(GoatL10n.activeLocale))
        let log = await calls.log
        XCTAssertEqual(log, [])
    }

    // MARK: - One card per kind of request (D2-NEW-02)

    private static let secret = #"{"requestId":"r-secret","kind":"secret","summary":"API key","secret":{"kind":"login","label":"GitHub login","reason":"To push"}}"#
    private static let handoff = #"{"requestId":"r-hand","kind":"handoff","summary":"Sign in","handoff":{"target":{"kind":"browser","tabId":"t"},"title":"Sign in to the bank","location":"Browser tab"}}"#
    private static let resend = #"{"requestId":"r-resend","kind":"resend","summary":"This message may not have arrived."}"#
    private static let approval = #"{"requestId":"r-ok","kind":"approval","summary":"Run make"}"#

    private func project(_ lines: [String], canOperate: Bool = true) -> GoatBotChatSnapshot {
        GoatBotPageProjection.project(
            pageJSON: #"{"lines":[\#(lines.joined(separator: ","))]}"#, activeMarkdownOverride: nil, botID: "b", chatID: "chat", canOperate: canOperate
        )
    }

    private func checkpoint(_ requests: [String]) -> String {
        #"{"seq":1,"type":"checkpoint","at":"2026-12-23T00:00:00Z","fold":{"openRequests":[\#(requests.joined(separator: ","))]}}"#
    }

    private func opened(_ requests: [String]) -> [String] {
        requests.enumerated().map { index, request in
            #"{"seq":\#(index + 2),"type":"request.opened","at":"2026-12-23T00:00:0\#(index)Z","# + request.dropFirst()
        }
    }

    func testEveryKindOfRequestHasItsOwnCardOnLoadAndLive() throws {
        let requests = [Self.secret, Self.handoff, Self.resend, Self.approval]
        let loaded = project([checkpoint(requests)]), live = project(opened(requests))
        XCTAssertEqual(loaded.approvals.map(\.requestID), ["r-ok"], "Only an approval has Allow and Decline")
        XCTAssertEqual(loaded.personRequests.map(\.id), ["r-secret", "r-hand", "r-resend"])
        XCTAssertEqual(loaded.personRequests, live.personRequests)
        XCTAssertEqual(live.approvals.map(\.requestID), ["r-ok"])
        guard loaded.personRequests.count == 3, case .secret(let secret) = loaded.personRequests[0],
              case .handoff(let handoff) = loaded.personRequests[1] else {
            return XCTFail("\(loaded.personRequests)")
        }
        XCTAssertEqual(secret.requestKind, .login)
        XCTAssertEqual(secret.label, "GitHub login")
        XCTAssertEqual(handoff.title, "Sign in to the bank")
        XCTAssertEqual(handoff.target, .browser)
    }

    func testAnAnsweredRequestLeavesAndAnUnknownOneCanOnlyBeDismissed() {
        let resolved = #"{"seq":9,"type":"request.resolved","at":"2026-12-23T00:01:00Z","requestId":"r-secret","outcome":"answered"}"#
        XCTAssertEqual(project([checkpoint([Self.secret, Self.resend]), resolved]).personRequests.map(\.id), ["r-resend"])
        let future = project([checkpoint([#"{"requestId":"r-new","kind":"hologram","summary":"Look here"}"#])])
        XCTAssertEqual(future.approvals, [])
        XCTAssertEqual(future.personRequests, [.unknown(requestID: "r-new", summary: "Look here", canRespond: true)])
        let readOnly = project([checkpoint([Self.resend])], canOperate: false)
        guard case .resend(let card)? = readOnly.personRequests.first else { return XCTFail("No card") }
        XCTAssertFalse(card.canRespond)
    }

    func testTheHostGetsTheAnswerItsKindTakes() async throws {
        let bridge = FakeNativeClientBridge(), pages = Build26Pages()
        let client = try await relayedClient(bridge, pages)
        let calls: any GoatBotClientCalls = client
        func send(_ answer: GoatBotPersonAnswer) async throws -> InboxHandoffHuman? {
            try await calls.goatBotAnswerPersonRequest(botID: "env-home::goat", chatID: "bot-chat", requestID: "r", answer: answer)
        }
        pages.results["handoff_take_over"] = #"{"handoffTakeOver":{"human":{"location":"Safari","userCode":"AB-12"}}}"#
        _ = try await send(.declineSecret(kind: .value))
        let human = try await send(.takeOver(fallbackLocation: "Browser tab"))
        for answer in [GoatBotPersonAnswer.complete, .cancel, .resend, .drop] { _ = try await send(answer) }
        XCTAssertEqual(human?.userCode, "AB-12")
        XCTAssertEqual(pages.sent.map(\.method), ["answer_secret_request", "handoff_take_over"] + Array(repeating: "resolve_request", count: 4))
        XCTAssertEqual(pages.sent[0].params["answer"] as? [String: String], ["type": "decline"])
        XCTAssertEqual(pages.sent.suffix(4).map { $0.params["outcome"] as? String }, ["accept", "cancel", "resend", "dropped"])
        for call in pages.sent {
            XCTAssertEqual(call.params["threadId"] as? String, "bot-chat")
            XCTAssertEqual((call.params["machine"] as? [String: Any])?["nodeId"] as? String, "env-home", "The bot lives behind the Hub")
        }
    }

    func testACardStaysUntilItsAnswerArrivesAndASecretNeverShowsInAnError() async throws {
        let calls = Build26ChatCalls(failure: .rpcFailure(message: "bad value hunter2")), model = model(calls)
        model.apply(snapshot: project([checkpoint([Self.secret, Self.handoff])]))
        let secret = try XCTUnwrap(model.personRequests.first)
        let accepted = await model.answer(secret, with: .declineSecret(kind: .value))
        XCTAssertFalse(accepted)
        XCTAssertEqual(model.personRequests.count, 2)
        XCTAssertEqual(model.requestState.errors["r-secret"], BotL10n.requestAnswerFailed(GoatL10n.activeLocale))

        await calls.recover()
        _ = await model.answer(secret, with: .declineSecret(kind: .value))
        XCTAssertEqual(model.personRequests.map(\.id), ["r-hand"])
        model.apply(snapshot: project([checkpoint([Self.secret, Self.handoff])]))
        XCTAssertEqual(model.personRequests.map(\.id), ["r-hand"], "A page read before the answer does not bring it back")

        _ = await model.answer(try XCTUnwrap(model.personRequests.first), with: .takeOver(fallbackLocation: "Browser"))
        guard case .handoff(let card)? = model.personRequests.first else { return XCTFail("No card") }
        XCTAssertEqual(card.state, .opened, "It can now be handed back")
    }

    // MARK: - One app for the whole conversation (GP-11)

    func testOnlyAccessToAnAppCanLastForTheConversation() throws {
        func decisions(_ extra: String) throws -> [GoatBotApprovalDecision] {
            let line = #"{"requestId":"cua_1","kind":"approval","summary":"GOAT wants to control Safari. Paused, you used the screen"\#(extra)}"#
            let approval = try XCTUnwrap(project([checkpoint([line])]).approvals.first)
            return goatBotApprovalPresentation(approval, locale: Locale(identifier: "en")).options.map(\.decision)
        }
        XCTAssertEqual(try decisions(#","computerUseApp":{"app":"Safari"}"#), [.accept, .acceptForSession, .decline])
        XCTAssertFalse(try decisions(#","computerUseApp":{"app":"Safari"},"codeCellApproval":{"cell":"1"}"#).contains(.acceptForSession))
        XCTAssertFalse(try decisions("").contains(.acceptForSession))
    }

    // MARK: - Links (owner request, CT-22, I-03 to I-11)

    private static let projects = [
        ForgeIssueProjectOption(environmentId: "env-2", projectId: "p2", title: "goat", workspaceRoot: "/b/goat", host: "github.com", repository: "goat-si/goat"),
        ForgeIssueProjectOption(environmentId: "env-1", projectId: "p1", title: "goat", workspaceRoot: "/a/goat", host: "github.com", repository: "Goat-SI/goat"),
        ForgeIssueProjectOption(environmentId: "env-1", projectId: "p3", title: "app", workspaceRoot: "/a/app", host: "gitlab.com", repository: "team/sub/app"),
    ]

    private func destination(_ link: String) throws -> GoatBotForgeDestination? {
        GoatBotForgeDestination.resolve(try XCTUnwrap(URL(string: link)), projects: Self.projects, preferring: "env-1")
    }

    func testPullRequestsAndIssuesOpenInTheProjectWithTheirRepository() throws {
        guard case .route(.pullRequest(let environment, let project, let repository, let number, _, _, _))? =
            try destination("https://github.com/goat-si/goat/pull/7084/files") else { return XCTFail("No pull request") }
        XCTAssertEqual([environment, project, repository, "\(number)"], ["env-1", "p1", "goat-si/goat", "7084"], "The bot's own computer comes first")
        guard case .route(.pullRequest(_, let merge, _, 12, _, _, _))? = try destination("https://gitlab.com/team/sub/app/-/merge_requests/12") else {
            return XCTFail("No merge request")
        }
        XCTAssertEqual(merge, "p3")
        for link in ["https://gitlab.com/team/sub/app/-/issues/5", "https://gitlab.com/team/sub/app/-/work_items/5"] {
            guard case .issue(let issue)? = try destination(link) else { return XCTFail(link) }
            XCTAssertEqual(issue.issue, ForgeIssueRef(host: "gitlab.com", repository: "team/sub/app", number: 5))
            XCTAssertEqual(issue.project.workspaceRoot, "/a/app")
        }
        guard case .issue(let issue)? = try destination("https://github.com/goat-si/goat/issues/9#issuecomment-1") else { return XCTFail("No issue") }
        XCTAssertEqual(issue.issue.number, 9)
    }

    func testOtherLinksGoToTheBrowser() throws {
        for link in [
            "https://github.com/someone/else/pull/3", "https://github.com/goat-si/goat/issues", "https://github.com/goat-si/goat/issues/new",
            "https://github.com/goat-si/goat", "https://example.com/goat-si/goat/pull/3", "https://me:pw@github.com/goat-si/goat/pull/3",
        ] { XCTAssertNil(try destination(link), link) }

        let model = model(Build26ChatCalls())
        var opened: [String] = []
        model.navigation.openURL = { opened.append("browser " + $0.absoluteString) }
        model.navigation.openThread = { opened.append("thread " + $0) }
        model.navigation.openForgeLink = { url in
            guard url.path.contains("/pull/") else { return false }
            opened.append("app " + url.lastPathComponent)
            return true
        }
        XCTAssertTrue(model.openChatLink(try XCTUnwrap(URL(string: "https://github.com/a/b/pull/3"))))
        XCTAssertTrue(model.openChatLink(try XCTUnwrap(URL(string: "https://example.com/x"))))
        XCTAssertTrue(model.openChatLink(try XCTUnwrap(URL(string: "goat-thread://v1/thr_1"))))
        XCTAssertFalse(model.openChatLink(try XCTUnwrap(URL(string: "javascript:alert(1)"))))
        XCTAssertEqual(opened, ["app 3", "browser https://example.com/x", "thread thr_1"])
    }

    func testAPersonsBubbleLinksAddressesAndThreadsButNotCode() {
        func links(_ text: String) -> [String] {
            GoatBotUserText.attributed(GoatBotChatRow(id: "m", kind: .user, text: text, createdAt: Date()).displayText).runs.compactMap(\.link).map(\.absoluteString)
        }
        XCTAssertEqual(links("See https://github.com/a/b/pull/3, thanks"), ["https://github.com/a/b/pull/3"])
        XCTAssertEqual(links("Run `curl https://example.com` now"), [])
        XCTAssertEqual(links("write to example.com or me@example.com"), [], "Only a full address")
        XCTAssertEqual(links("[Thread: Fix audio](thread:thr_1) and [Thread: Far](thread:env%2D2:thr_9)"), ["goat-thread://v1/thr_1", "goat-thread://v1/env-2::thr_9"])
        let row = GoatBotChatRow(id: "m", kind: .user, text: "[Thread: Fix audio](thread:thr_1) please", createdAt: Date())
        XCTAssertEqual(String(GoatBotUserText.attributed(row.displayText).characters), "Fix audio please")
        XCTAssertEqual(row.plainText, "@Fix audio please")
        XCTAssertEqual(row.draftText, "[Fix audio](goat-thread://v1/thr_1) please")
    }

    func testABotsThreadLinkOpensToo() throws {
        let text = "See [Thread: Fix audio](thread:env-2:thr_1)."
        let link = URL(string: "goat-thread://v1/env-2::thr_1")
        let document = GoatBotReplyDocument.document(text, isStreaming: false)
        XCTAssertTrue(String(describing: document).contains("goat-thread://v1/env-2::thr_1"), "\(document)")
        XCTAssertEqual(GoatBotTaskSummaryView.words(text, palette: .light).runs.compactMap(\.link), [try XCTUnwrap(link)])
        XCTAssertEqual(GoatBotThreadLinks.native("[any label](thread:thr_1)", namingMachine: true), "[any label](goat-thread://v1/thr_1)")
    }

    func testAThreadLinkOpensOnTheComputerThatHasIt() {
        func thread(_ id: String, _ machine: String) -> ThreadSummary {
            ThreadSummary(
                id: id, title: "T", projectName: "", machineName: machine, previewText: "", runState: .idle,
                unreadCount: 0, isPinned: false, machineID: machine
            )
        }
        let threads = [thread("env-1::a", "env-1"), thread("env-2::a", "env-2"), thread("env-2::b", "env-2")]
        func machine(_ id: String) -> String? { GoatBotThreadLinks.machineID(for: id, botMachineID: "env-1", threads: threads) }
        XCTAssertEqual(machine("a"), "env-1", "Both have it: the bot means its own")
        XCTAssertEqual(machine("b"), "env-2")
        XCTAssertEqual(machine("unknown"), "env-1")
        XCTAssertNil(machine("env-2::a"), "The link names its computer")
    }

    func testAHomeSummaryIsMarkdownWhoseLinksOpenAfterHomeCloses() throws {
        let words = GoatBotTaskSummaryView.words("**Done** in [#7](https://github.com/goat-si/goat/issues/7)\nSee `Foo.swift`", palette: .light)
        XCTAssertEqual(String(words.characters), "Done in #7\nSee Foo.swift")
        XCTAssertEqual(words.runs.compactMap(\.link).map(\.absoluteString), ["https://github.com/goat-si/goat/issues/7"])

        guard case .issue(let issue)? = try destination("https://github.com/goat-si/goat/issues/7") else { return XCTFail("No issue") }
        let state = GoatBotRouteState()
        state.isHomePresented = true
        state.open(issue)
        XCTAssertFalse(state.isHomePresented)
        XCTAssertNil(state.issue, "Two sheets cannot trade places at once")
        state.homeDismissed(navigator: nil)
        XCTAssertEqual(state.issue, issue)
    }

    func testFilesABotNamesOpenInItsOwnFolder() {
        let model = model(Build26ChatCalls())
        XCTAssertNil(model.feedFileOpener, "A chat without a file screen keeps the name as text")
        var opened: [String] = []
        model.navigation.fileOpener = { ref in { path, line in
            MainActor.assumeIsolated { opened.append("\(ref.environmentId) \(ref.threadId) \(path):\(line ?? 0)") }
        } }
        model.feedFileOpener?("Foo.swift", 42)
        XCTAssertEqual(opened, ["env-1 chat Foo.swift:42"])
    }

    // MARK: - Mentions in the message box (CT-04, CT-21)

    func testAPickedThreadReadsAsItsNameAndIsSentAsALink() async throws {
        let calls = Build26ChatCalls(), model = model(calls)
        model.triggerSources = GoatBotTriggerSources(machines: [], threads: [
            GoatBotTriggerThread(id: "env-1::thr_1", title: "Fix login", machine: nil, machineID: "env-1"),
        ])
        model.shownComposerText = "Read @Fix"
        model.pickSuggestion(try XCTUnwrap(model.composerSuggestions.first { $0.kind == .thread }))
        XCTAssertEqual(model.shownComposerText, "Read @Fix login ")
        XCTAssertEqual(model.composerText, "Read [Fix login](goat-thread://v1/thr_1) ", "The thread's own ID, without the app's computer prefix")
        XCTAssertTrue(model.composerSuggestions.isEmpty)

        // What the editor reports after more typing.
        model.shownComposerText = "Read @Fix login today @Fix"
        XCTAssertEqual(model.composerText, "Read [Fix login](goat-thread://v1/thr_1) today @Fix")
        let trigger = try XCTUnwrap(model.composerTrigger)
        XCTAssertEqual(trigger.rangeStart, 22, "Ranges are offsets in the shown text")
        model.pickSuggestion(try XCTUnwrap(model.composerSuggestions.first { $0.kind == .thread }))
        XCTAssertFalse(model.shownComposerText.contains("goat-thread"))
        XCTAssertEqual(model.composerText.components(separatedBy: "goat-thread://v1/thr_1").count, 3)

        model.shownComposerText = "Read @Fix log"
        XCTAssertEqual(model.composerText, "Read @Fix log", "A changed name is plain text")
        model.composerText = "Back to [Fix login](goat-thread://v1/thr_1)"
        XCTAssertEqual(model.shownComposerText, "Back to @Fix login", "A restored draft too")
    }

    // MARK: - Files on their way into the draft (D2-NEW-07)

    func testSendWaitsForAPhotoThatIsBeingMadeSmaller() async {
        let model = model(Build26ChatCalls())
        model.composerText = "Look"
        model.stageData(Data([1, 2, 3]), fileName: "small.png", mimeType: "image/png", failureTitle: "Failed")
        XCTAssertEqual(model.attachments.map(\.fileName), ["small.png"], "A photo that fits is there at once")
        XCTAssertTrue(model.canSubmit)
        // Too large, and not a picture that can be made smaller.
        model.stageData(Data(count: 11 * 1024 * 1024), fileName: "large.png", mimeType: "image/png", failureTitle: "Failed")
        XCTAssertFalse(model.canSubmit, "Sending now would leave the photo behind")
        await settle { model.attachmentsBeingFitted == 0 }
        XCTAssertTrue(model.canSubmit)
        XCTAssertEqual(model.attachments.count, 1)
        XCTAssertEqual(model.attachmentAlert?.message, BotL10n.chatImageTooLarge("large.png", GoatL10n.activeLocale))
    }

    // MARK: - A slow connection (D1-NEW-19)

    func testAChatReadsAShortPageBeforeItSubscribesAndThenTheRest() async throws {
        let bridge = FakeNativeClientBridge(), pages = Build26Pages()
        pages.hasMore = true
        pages.beforeRead = { bridge.subscribedTopics.filter { $0.topic == "subscribe_thread" }.count }
        let client = try await relayedClient(bridge, pages)
        let first = try await client.goatBotLoadChat(botID: "env-home::goat", chatID: "bot-chat")
        XCTAssertEqual(first.rows.map(\.text), ["Hello"])
        XCTAssertEqual(pages.reads.map(\.limit), [30])
        XCTAssertEqual(pages.reads.map(\.subscriptions), [0], "The page goes first")
        XCTAssertEqual(bridge.subscribedTopics.filter { $0.topic == "subscribe_thread" }.count, 1)

        let reader = Task { for try await _ in client.goatBotChatEvents(botID: "env-home::goat", chatID: "bot-chat") {} }
        await settle { pages.reads.count > 1 }
        reader.cancel()
        XCTAssertEqual(pages.reads.map(\.limit), [30, 100], "The messages before the short page follow by themselves")
    }

    func testSavedMessagesShowWhileTheComputerIsAway() async throws {
        let bridge = FakeNativeClientBridge(), pages = Build26Pages()
        let client = try await relayedClient(bridge, pages)
        let nothing = await client.goatBotSavedChat(botID: "env-home::goat", chatID: "bot-chat")
        XCTAssertNil(nothing)
        _ = try await client.goatBotLoadChat(botID: "env-home::goat", chatID: "bot-chat")
        client.lock.withLock { client.connectionStatusByEnv["env-hub"] = .offline }
        let saved = await client.goatBotSavedChat(botID: "env-home::goat", chatID: "bot-chat")
        XCTAssertEqual(saved?.rows.map(\.text), ["Hello"])
        let stranger = await client.goatBotSavedChat(botID: "env-gone::goat", chatID: "bot-chat")
        XCTAssertNil(stranger, "A removed computer's messages do not come back")
    }

    func testTheChatOpensWithSavedMessagesAndKeepsThemWhenTheLoadFails() async {
        let calls = Build26ChatCalls(saved: "Saved"), model = model(calls)
        model.replaceRows([])
        model.loadPhase = .loading
        await calls.failLoads(true)
        await model.loadChat(generation: model.generation)
        XCTAssertEqual(model.rows.map(\.text), ["Saved"])
        XCTAssertEqual(model.loadPhase, .loaded)
        XCTAssertTrue(model.isShowingSavedMessages)
        XCTAssertNotNil(model.banner)

        await calls.failLoads(false)
        await model.loadChat(generation: model.generation)
        XCTAssertFalse(model.isShowingSavedMessages)
        XCTAssertEqual(model.rows.map(\.text), ["Hello"])
        model.cancelAllTasks()
    }

    // MARK: - iOS 27.2 betas have no Date <= (D3-NEW-03)

    /// Foundation on some 27.2 betas does not export `Date <=` and `>=`, and a call jumps to address zero.
    func testNoBotCodeComparesDatesWithTheMissingOperators() throws {
        let sources = URL(filePath: #filePath).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent().appending(path: "Sources/Features")
        let dates = #"([A-Za-z_.$0-9?!]*([aA]t|Date|[dD]eadline|createdAt|WindowStart|now)|Date\([^)]*\))"#
        let pattern = try NSRegularExpression(pattern: "\\b\(dates)\\)?\\s(<=|>=)\\s\(dates)\\b(?!Ms|\\()")
        for folder in ["Bots", "Settings/Bot"] {
            let files = try XCTUnwrap(FileManager.default.enumerator(at: sources.appending(path: folder), includingPropertiesForKeys: nil))
            for case let file as URL in files where file.pathExtension == "swift" {
                for (index, line) in try String(contentsOf: file, encoding: .utf8).components(separatedBy: "\n").enumerated() {
                    // Seconds are plain numbers.
                    guard line.contains(" <= ") || line.contains(" >= "), !line.contains("timeIntervalSince") else { continue }
                    XCTAssertNil(pattern.firstMatch(in: line, range: NSRange(line.startIndex..., in: line)), "\(file.lastPathComponent):\(index + 1) \(line)")
                }
            }
        }
    }

    func testARowFromTheSameMomentAsTheNewPageStays() {
        let model = model(Build26ChatCalls())
        let moment = Date(timeIntervalSince1970: 1_000)
        func row(_ id: String, _ offset: TimeInterval) -> GoatBotChatRow {
            GoatBotChatRow(id: id, kind: .bot, text: id, createdAt: moment.addingTimeInterval(offset))
        }
        model.replaceRows([row("before", -1), row("same", 0), row("after", 1)])
        model.hasMoreHistory = true
        model.apply(snapshot: GoatBotChatSnapshot(botID: "b", chatID: "chat", rows: [row("new", 0)], hasMoreHistory: true, oldestSeq: 5))
        XCTAssertEqual(model.rows.map(\.id), ["before", "same", "new"])
    }

    // MARK: - Every language

    func testTheNewWordsAreTranslated() {
        func words(_ locale: Locale) -> [String] {
            [
                BotL10n.requestAnswerFailed(locale), BotL10n.requestNotSupported(locale), BotL10n.queuedEditTitle(locale),
                BotL10n.queuedEditKeepsFiles(2, locale), BotL10n.queuedEditTooLate(locale), BotL10n.savedMessages(locale),
            ]
        }
        let english = words(Locale(identifier: "en"))
        for language in GoatSupportedLocale.allCases where language != .en {
            for (word, original) in zip(words(Locale(identifier: language.rawValue)), english) { XCTAssertNotEqual(word, original, language.rawValue) }
        }
    }

    // MARK: - Fixtures

    func model(_ calls: any GoatBotClientCalls) -> GoatBotFullViewModel {
        let folder = URL.temporaryDirectory.appendingPathComponent("build26-\(UUID().uuidString)")
        let model = GoatBotFullViewModel(service: ClientGoatBotFullService(calls: calls), attachmentStagingDirectory: folder)
        model.outbox = GoatBotOutbox(folder: folder)
        model.bot = GoatBotFullBot(
            id: "env-1::helper", name: "Helper", machineName: "Studio", machineID: "env-1", isConnected: true,
            chats: [GoatBotChat(id: "chat", title: "Helper")], isMain: false
        )
        model.chats = model.bot?.chats ?? []
        model.chatID = "chat"
        return model
    }

    private func settle(_ condition: () -> Bool) async {
        let deadline = ContinuousClock.now.advanced(by: .seconds(10))
        // discipline-allow: test-fixed-sleep looks again until the condition holds, with a deadline
        while !condition(), ContinuousClock.now < deadline { try? await Task.sleep(for: .milliseconds(5)) }
    }

    /// A phone paired with a Hub that relays the bot's own computer.
    private func relayedClient(_ bridge: FakeNativeClientBridge, _ pages: Build26Pages) async throws -> LiveGoatCoreClient {
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        store.savePairedMachines([
            PersistedPairedMachineRecord(
                environmentID: "env-hub", nodeID: "node-hub", displayName: "Hub",
                remoteNoisePubB64: Data(repeating: 0x24, count: 32).base64EncodedString(), relays: ["https://relay.example.test"], direct: [],
                hostAddress: "", routeKindRaw: ConnectionRouteKind.penRelay.rawValue
            ),
        ])
        bridge.openSocketHandler = { environmentID, request, _ in
            NativeChangeBatch(
                changes: [.socketStateChanged(environmentID: environmentID, socketID: request.socketID, state: "connected", detail: nil)], hasMore: false
            )
        }
        bridge.rpcResponder = { method, params in pages.answer(method, params) }
        let client = LiveGoatCoreClient(
            bridge: bridge, identity: .preview, machineStore: store, reconnectBaseDelaySeconds: 60, reconnectMaxDelaySeconds: 60, enableNetworkMonitor: false
        )
        _ = try await client.loadWorkspaceSnapshot()
        await client.waitForDrainIdle()
        await client.waitForDrainIdle()
        let socket = try XCTUnwrap(client.lock.withLock { client.socketIDByEnv["env-hub"] })
        bridge.emitInboundFrame(
            environmentID: "env-hub", socketID: socket,
            rawJSON: #"{"type":"host_status","subId":"hs","poolOwner":{"v":1,"phase":"ready","clusterId":"cl-1","nodeId":"env-home","generation":"1","rosterRevision":"1","roster":{"main":"goat"}},"poolMain":{"nodeId":"env-home","botId":"goat"}}"#
        )
        await client.waitForDrainIdle()
        client.frames.botSettings.replaceRemoteHubBotProfiles(
            transportEnvironmentID: "env-hub", hubNodeID: "env-home",
            botObjects: [["botId": "goat", "name": "GOAT Bot", "role": "main", "sessionThreadId": "bot-chat"]]
        )
        return client
    }
}

/// A computer that answers a bot chat's calls and remembers them.
private final class Build26Pages: @unchecked Sendable {
    struct Call { let method: String; let params: [String: Any] }
    struct Read { let limit: Int; let subscriptions: Int }

    private let lock = NSLock()
    private var storedSent: [Call] = []
    private var storedReads: [Read] = []
    var hasMore = false
    var beforeRead: @Sendable () -> Int = { 0 }
    var results: [String: String] = [:]
    var sent: [Call] { lock.withLock { storedSent } }
    var reads: [Read] { lock.withLock { storedReads } }

    func answer(_ method: String, _ paramsJSON: String) -> (ok: Bool, resultJSON: String?, error: String?) {
        let params = LiveGoatCoreClientProjections.parseJSONObject(paramsJSON) ?? [:]
        if method == "read_page" {
            let subscriptions = beforeRead()
            lock.withLock { storedReads.append(Read(limit: (params["limit"] as? NSNumber)?.intValue ?? 0, subscriptions: subscriptions)) }
            return (true, #"{"hasMore":\#(hasMore),"lines":[{"seq":5,"type":"input.accepted","inputId":"in-1","at":"2026-12-22T12:00:00Z","from":{"kind":"user"},"text":"Hello"}]}"#, nil)
        }
        if ["resolve_request", "answer_secret_request", "handoff_take_over", "edit_queued"].contains(method) {
            lock.withLock { storedSent.append(Call(method: method, params: params)) }
        }
        return (true, results[method] ?? "{}", nil)
    }
}

/// The calls of an open chat.
private actor Build26ChatCalls: GoatBotClientCalls {
    private(set) var log: [String] = []
    private var failure: GoatCoreError?
    private var loadsFail = false
    private let saved: String?

    init(failure: GoatCoreError? = nil, saved: String? = nil) {
        self.failure = failure
        self.saved = saved
    }

    func recover() { failure = nil }
    func failLoads(_ fail: Bool) { loadsFail = fail }

    private func snapshot(_ text: String, _ botID: String, _ chatID: String) -> GoatBotChatSnapshot {
        GoatBotChatSnapshot(
            botID: botID, chatID: chatID, rows: [GoatBotChatRow(id: text, kind: .bot, text: text, createdAt: Date(timeIntervalSince1970: 0))]
        )
    }

    func goatBotSavedChat(botID: String, chatID: String) async -> GoatBotChatSnapshot? { saved.map { snapshot($0, botID, chatID) } }
    func goatBotLoadChat(botID: String, chatID: String) async throws -> GoatBotChatSnapshot {
        if loadsFail { throw GoatCoreError.environmentOffline(environmentID: "env-1") }
        return snapshot("Hello", botID, chatID)
    }
    nonisolated func goatBotChatEvents(botID: String, chatID: String) -> AsyncThrowingStream<GoatBotStreamEvent, any Error> {
        AsyncThrowingStream<GoatBotStreamEvent, any Error>.makeStream().stream
    }
    func goatBotEditQueued(botID: String, chatID: String, inputID: String, text: String) async throws {
        if let failure { throw failure }
        log.append("edit \(inputID) \(text)")
    }
    func goatBotCancelQueued(botID: String, chatID: String, inputID: String) async throws { log.append("cancel \(inputID)") }
    func goatBotSend(botID: String, chatID: String, text: String, attachments: [ComposerAttachmentItem], clientKey: String, mode: String?) async throws {
        log.append("send \(text)")
    }
    func goatBotAnswerPersonRequest(
        botID: String, chatID: String, requestID: String, answer: GoatBotPersonAnswer
    ) async throws -> InboxHandoffHuman? {
        if let failure { throw failure }
        log.append("answer \(requestID)")
        if case .takeOver(let location) = answer { return InboxHandoffHuman(location: location) }
        return nil
    }
}
