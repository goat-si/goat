import Observation
import SwiftUI
import XCTest
#if canImport(AppKit)
import AppKit
#endif
@testable import GoatMobileiOSCore

/// Build 24 lane L6: work the thread screen skips, the decision list without a dead request, remote SVGs without scripts,
/// and the words and sizes of thread rows.
@MainActor
final class Build24PerfSvgA11yTests: XCTestCase {
    private static let env = "env-b24"
    private static let peer = "node-peer-24"

    override func tearDown() async throws {
        GoatL10n.setActiveLocale(Locale(identifier: "en"))
        try await super.tearDown()
    }

    // MARK: - PERF-06 Another machine's update

    func testAnUnrelatedUpdateLeavesTheChildRequestsUntouched() async throws {
        let live = try await connectedClient()
        sendCard(live, id: "thr-parent", status: "running")
        sendCard(live, id: "thr-child", status: "needs_approval", parent: "thr-parent")
        let model = ThreadDetailViewModel(threadID: "\(Self.env)::thr-parent", machineID: Self.env, client: live.client)
        await model.load()
        let children = ThreadChildRequestsModel()
        await children.refresh(for: model)
        XCTAssertEqual(children.approvals.map(\.card.decisionID), ["appr-child"])
        let readsBefore = childReads(live.bridge)

        let changed = Flag()
        withObservationTracking {
            _ = children.approvals
            _ = children.questions
            _ = children.busyIDs
            _ = children.closedIDs
            _ = children.errorsByID
            _ = children.drafts
        } onChange: { changed.set() }
        sendCard(live, id: "thr-elsewhere", status: "running", machine: Self.peer)
        await children.refresh(for: model)

        XCTAssertFalse(changed.isSet, "the section redraws although none of its children changed")
        XCTAssertEqual(childReads(live.bridge), readsBefore)
        XCTAssertEqual(children.approvals.map(\.card.decisionID), ["appr-child"])
    }

    // MARK: - PERF-09 Decision list

    func testTheDecisionListSendsNothingToTheHost() async throws {
        let live = try await connectedClient()
        live.bridge.emitInboundFrame(environmentID: Self.env, socketID: live.socket, rawJSON: """
        {"type":"inbox","items":[{"id":"decision:thr-a:req-1","source":"decision","kind":"decision","status":"open",
        "title":"Pick a target","context":"Staging or production?","from":{"threadId":"thr-a"},"options":[{"id":"ok","label":"OK"}]}]}
        """)
        let rpcs = live.bridge.recordedRPCs.count
        let topics = live.bridge.subscribedTopics.count
        XCTAssertTrue(live.bridge.subscribedTopics.contains { $0.topic == "subscribe_inbox" }, "the connection already subscribed")

        for includeClosed in [false, true] {
            let page = try await live.client.listDecisionHistory(environmentID: Self.env, includeClosed: includeClosed, limit: 100)
            XCTAssertEqual(page.items.map(\.id), ["decision:thr-a:req-1"])
        }

        XCTAssertEqual(live.bridge.recordedRPCs.count, rpcs, "no host accepts decision.list")
        XCTAssertEqual(live.bridge.subscribedTopics.count, topics, "the inbox subscription is reused")
    }

    // MARK: - RM-22 Remote SVG

    func testARemoteSVGDrawsOnTheSafePageAndKeepsItsLink() throws {
        let url = try XCTUnwrap(URL(string: "https://x.dev/art/logo.SVG?v=2"))
        let linked = try XCTUnwrap(ThreadMediaItem.webPreview(for: url))
        let embedded = try XCTUnwrap(ThreadMediaItem.gallery(
            [ThreadMarkdownImage(alt: "logo", source: url.absoluteString)], canLoadWorkspace: false
        ).first)
        for item in [linked, embedded] {
            XCTAssertEqual(item.page, .svg)
            if case .web = item.source { XCTFail("a web view would load the URL itself") }
            XCTAssertEqual(item.reference(workspaceRoot: nil), .url(url.absoluteString))
            XCTAssertEqual(item.caption(workspaceRoot: nil), url.absoluteString)
            XCTAssertEqual(item.actions(workspaceRoot: nil, canOpenFile: true), [.copyURL(url.absoluteString), .saveOrShare])
            XCTAssertEqual(item.shareFileName, "logo.SVG")
        }
        XCTAssertEqual(
            ThreadMediaItem(id: 0, title: "", source: .web(url), kind: .image).page, .svg, "never the page that runs scripts"
        )
    }

    // MARK: - UX-06 Row status words

    func testTheRowStatusWordsFollowTheAppLanguage() {
        GoatL10n.setActiveLocale(Locale(identifier: "ko"))
        let korean: [(ThreadListStatus, String)] = [
            (.approval, "승인"), (.input, "입력"), (.request, "요청"), (.working, "작업 중"), (.waiting, "기다리는 중"),
            (.failed, "실패"), (.limited, "제한됨"),
        ]
        for (status, word) in korean {
            XCTAssertEqual(ThreadRowStatusPresentation.presentation(for: status)?.label, word, "\(status)")
        }
    }

    // MARK: - PERF-06 Reads, switches and the header

    func testTheLiveClientAnswersOnlyAfterACardChanged() async throws {
        let live = try await connectedClient()
        sendCard(live, id: "thr-child", status: "needs_approval", parent: "thr-parent")
        sendCard(live, id: "thr-far", status: "needs_approval", parent: "thr-parent", machine: Self.peer)
        let finder = try XCTUnwrap(live.client as Any as? any ThreadWaitingChildrenClient)
        let parent = "\(Self.env)::thr-parent"
        let first = try await finder.waitingChildren(of: parent, machines: [Self.env], since: nil)
        XCTAssertEqual(first?.threads.map(\.id), ["\(Self.env)::thr-child"], "another machine's child is not this thread's")
        let quiet = try await finder.waitingChildren(of: parent, machines: [Self.env], since: first?.cardsRevision)
        XCTAssertNil(quiet)
        let remote = "\(Self.env)::goat2-remote:\(Self.peer):thr-parent"
        let relayed = try await finder.waitingChildren(of: remote, machines: [Self.peer], since: nil)
        XCTAssertEqual(relayed?.threads.map(\.id), ["\(Self.peer)::thr-far"], "a relayed thread finds its own")
    }

    func testAFailedReadAndAThreadSwitchNeverHideAWaitingChild() async {
        let spy = FinderSpy()
        spy.waiting = [listed("mac::thr-child", machine: "mac", status: .approval)]
        let first = await loaded("thr-a", spy), second = await loaded("thr-b", spy)
        let children = ThreadChildRequestsModel()

        spy.failsReads = true
        await children.refresh(for: first)
        XCTAssertTrue(children.approvals.isEmpty)
        spy.failsReads = false
        await children.refresh(for: first)
        XCTAssertEqual(children.approvals.count, 1, "a failed read is tried again although no card changed")
        await children.refresh(for: first)
        XCTAssertEqual(spy.asked, [nil, nil, 7])

        spy.failsLists = true
        await children.refresh(for: second)
        XCTAssertTrue(children.approvals.isEmpty)
        spy.failsLists = false
        await children.refresh(for: first)
        XCTAssertEqual(children.approvals.count, 1, "coming back shows the child again")
        XCTAssertFalse(spy.wasAskedOnMain, "the cards are read off the main thread")
    }

    func testTheHeaderHearsOnlyOfItsOwnThread() async throws {
        let live = try await connectedClient()
        let chrome = ThreadChromeViewModel(threadID: "\(Self.env)::thr-parent", client: live.client)
        chrome.syncReadiness()
        let sync = ThreadChromeWorkspaceSync()
        let changed = Flag()
        withObservationTracking { _ = chrome.readiness } onChange: { changed.set() }
        sendCard(live, id: "thr-elsewhere", status: "running", machine: Self.peer)
        await sync.workspaceChanged(chrome: chrome, client: live.client)
        XCTAssertFalse(changed.isSet)

        sendCard(live, id: "thr-parent", status: "running", extra: ["workspace": ["root": "/repo", "branch": "main"]])
        await sync.workspaceChanged(chrome: chrome, client: live.client)
        XCTAssertTrue(changed.isSet)
        XCTAssertEqual(chrome.readiness.workspaceRoot, "/repo")
    }

    func testAFailedHeaderLoadIsRetriedOncePerIntervalAndNeverForgotten() async throws {
        let live = try await connectedClient()
        let chrome = ThreadChromeViewModel(threadID: "\(Self.env)::thr-parent", client: FailingChromeClient(live.client))
        chrome.syncReadiness()
        await chrome.load()
        XCTAssertNotNil(chrome.lastLoadError)
        let sync = ThreadChromeWorkspaceSync(retryInterval: .milliseconds(300))
        for _ in 0..<5 { await sync.workspaceChanged(chrome: chrome, client: live.client) }
        XCTAssertEqual(chrome.readiness.retry, 1)
        await waitUntil { chrome.readiness.retry == 2 }
        XCTAssertEqual(chrome.readiness.retry, 2, "the changes inside the interval still count")
    }

    func testAnotherThreadsEventNeverRetriesAFailedHeader() async throws {
        let live = try await connectedClient()
        let threadID = "\(Self.env)::thr-parent"
        let chrome = ThreadChromeViewModel(threadID: threadID, client: FailingChromeClient(live.client))
        let detail = ThreadDetailViewModel(threadID: threadID, client: live.client)
        chrome.syncReadiness()
        await chrome.load()
        let sync = ThreadChromeWorkspaceSync(retryInterval: .seconds(60))
        defer { sync.stop() }
        func event(_ raw: String) -> [AnyHashable: Any] {
            ["threadId": "\(Self.env)::\(raw)", "rawThreadId": raw, "environmentId": Self.env]
        }
        await sync.threadChanged(event("thr-elsewhere"), chrome: chrome, viewModel: detail)
        XCTAssertEqual(chrome.readiness.retry, 0)
        for _ in 0..<3 { await sync.threadChanged(event("thr-parent"), chrome: chrome, viewModel: detail) }
        XCTAssertEqual(chrome.readiness.retry, 1, "this thread's events share the retry limit")
    }

    // MARK: - PERF-09 A connection without a list

    func testAConnectionWithoutAListAsksForItInParts() async throws {
        let live = try await connectedClient()
        _ = try await live.client.listDecisionHistory(environmentID: Self.env, includeClosed: false, limit: 100)
        let frames = live.bridge.rawFramesSent.map(\.text).filter { $0.contains("subscribe_inbox") }
        XCTAssertEqual(frames.count, 1)
        XCTAssertTrue(frames.allSatisfy { $0.contains("acceptParts") && $0.contains("decisions-retry") }, "\(frames)")
        XCTAssertFalse(live.bridge.recordedRPCs.contains { $0.method == "decision.list" })
    }

    // MARK: - PERF-10 Data image identity

    func testADataImageIsHashedOnceHoweverOftenTheFeedRebuildsIt() throws {
        let source = "data:image/png;base64," + Data("b24 \(UUID().uuidString)".utf8).base64EncodedString()
        let before = ThreadDataImageDigests.shared.hashCount
        let markdown = "![a](\(source))\n![b](https://x.dev/b.png)\n![a](\(source))"
        var ids: Set<[String]> = []
        for _ in 0..<20 {
            let images = try XCTUnwrap(ThreadMarkdownImage.imagesOnly(in: markdown))
            ids.insert(ThreadMarkdownImage.rows(images).map(\.id))
            XCTAssertEqual(ThreadMediaItem.gallery(images, canLoadWorkspace: false).count, 3)
            XCTAssertEqual(ThreadMarkdownImage.all(in: markdown).count, 2)
        }
        XCTAssertEqual(ThreadDataImageDigests.shared.hashCount - before, 1)
        let rows = try XCTUnwrap(ids.first)
        XCTAssertEqual(ids.count, 1, "the rows keep their identity")
        XCTAssertEqual(Set(rows).count, 3, "the same picture twice still makes two rows")
        XCTAssertTrue(rows[0].hasPrefix("data:") && rows[0].count < 80, rows[0])
    }

    func testARefusedDataURLIsNeverHashed() {
        let before = ThreadDataImageDigests.shared.hashCount
        _ = ThreadMarkdownImage(alt: "", source: "data:image/png;base64," + String(repeating: "A", count: ThreadDataImage.maxSourceLength))
        _ = ThreadMarkdownImage(alt: "", source: "data:text/html;base64,PGI+")
        XCTAssertEqual(ThreadDataImageDigests.shared.hashCount, before)
    }

    // MARK: - PERF-11 Timers

    func testSecondsTickOnlyOnScreenInTheActiveApp() {
        typealias Ticker = ThreadSecondTicker<EmptyView>
        XCTAssertTrue(Ticker.shouldTick(isRunning: true, isOnScreen: true, scenePhase: .active))
        XCTAssertFalse(Ticker.shouldTick(isRunning: true, isOnScreen: false, scenePhase: .active))
        XCTAssertFalse(Ticker.shouldTick(isRunning: true, isOnScreen: true, scenePhase: .inactive))
        XCTAssertFalse(Ticker.shouldTick(isRunning: true, isOnScreen: true, scenePhase: .background))
        XCTAssertFalse(Ticker.shouldTick(isRunning: false, isOnScreen: true, scenePhase: .active))
        let start = Date(timeIntervalSince1970: 100)
        XCTAssertEqual(Array(ThreadSecondSchedule(isRunning: false).entries(from: start, mode: .normal)), [start])
        XCTAssertEqual(
            Array(ThreadSecondSchedule(isRunning: true).entries(from: start, mode: .normal).prefix(3)),
            [start, start.addingTimeInterval(1), start.addingTimeInterval(2)]
        )
    }

    #if canImport(AppKit)
    func testAHostedTickerStopsInTheBackgroundAndStartsAgain() async throws {
        let probe = TickProbe()
        let host = NSHostingView(rootView: TickProbeView(probe: probe))
        let window = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: 200, height: 60), styleMask: [.borderless], backing: .buffered, defer: false
        )
        window.isReleasedWhenClosed = false
        window.contentView = host
        window.orderFrontRegardless()
        defer { window.orderOut(nil) }
        await waitUntil { probe.dates.count >= 3 }
        XCTAssertGreaterThanOrEqual(probe.dates.count, 3, "it ticks while visible and active")

        probe.phase = .background
        try await Task.sleep(for: .milliseconds(300))  // discipline-allow: test-fixed-sleep lets the change reach the view
        let paused = probe.dates.count
        try await Task.sleep(for: .milliseconds(2500))  // discipline-allow: test-fixed-sleep a set time in which nothing may happen
        XCTAssertEqual(probe.dates.count, paused)

        probe.phase = .active
        await waitUntil { probe.dates.count >= paused + 2 }
        XCTAssertGreaterThanOrEqual(probe.dates.count, paused + 2, "it starts again")
    }
    #endif

    // MARK: - RM-22 Download bounds

    func testARemoteSVGDownloadIsBoundedAndChecked() async throws {
        let configuration = URLSessionConfiguration.ephemeral
        configuration.protocolClasses = [SVGServer.self]
        let session = URLSession(configuration: configuration)
        defer { session.invalidateAndCancel() }
        func get(_ path: String) async throws -> Data {
            let url = try XCTUnwrap(URL(string: "https://svg.test/\(path)"))
            return try await ThreadRemoteSVG.download(url, session: session, limit: 64)
        }
        let good = try await get("good.svg")
        XCTAssertEqual(String(decoding: good, as: UTF8.self), SVGServer.svg)
        for bad in ["missing.svg", "page.svg", "large.svg"] {
            do {
                _ = try await get(bad)
                XCTFail("\(bad) was accepted")
            } catch {}
        }
        XCTAssertFalse(ThreadRemoteSVG.matches(try XCTUnwrap(URL(string: "file:///tmp/a.svg"))))
        XCTAssertFalse(ThreadSafeSVG.makeConfiguration().defaultWebpagePreferences.allowsContentJavaScript)
    }

    // MARK: - UX-13, UX-14, UX-15

    func testTheSilentMarkerIsNotAPreview() {
        for marker in ["NO_REPLY", " `NO_REPLY` ", "[SILENT]"] {
            XCTAssertNil(ThreadRowView.previewLine(listed("env::t", machine: "m", preview: marker)), marker)
            XCTAssertNil(ThreadSubagentRowView.detail(marker), marker)
        }
        XCTAssertNil(ThreadRowView.previewLine(listed("env::t", machine: "m")))
        XCTAssertEqual(ThreadRowView.previewLine(listed("env::t", machine: "m", preview: "All tests pass")), "All tests pass")
        XCTAssertEqual(ThreadSubagentRowView.detail("All tests pass"), "All tests pass")
    }

    func testSpokenTextFollowsTheLanguage() {
        let ko = Locale(identifier: "ko"), en = Locale(identifier: "en")
        XCTAssertEqual(ThreadWorkLogCopy.disclosure(isExpanded: true, en), "Expanded")
        XCTAssertEqual(ThreadWorkLogCopy.disclosure(isExpanded: false, ko), "접힘")
        XCTAssertEqual(ThreadWorkLogCopy.toggleHint(isExpanded: false, count: 1, en), "Double tap to show 1 tool call.")
        XCTAssertEqual(ThreadWorkLogCopy.toggleHint(isExpanded: true, count: 3, en), "Double tap to hide 3 tool calls.")
        XCTAssertEqual(ThreadWorkLogCopy.working(for: "12s", en), "Working for 12s")
        XCTAssertEqual(ThreadWorkLogCopy.working(for: "12s", ko), "작업 중 12s")
        XCTAssertEqual(ThreadSubagentGroupView.statusSummary([.running, .completed, .completed], locale: en), "1 working · 2 done")
        XCTAssertEqual(ThreadSubagentGroupView.statusSummary([.running, .completed], locale: ko), "1개 작업 중 · 1개 완료")
        let settle = ThreadRowSwipeAction(
            action: .settle, label: "Settle", systemImage: "checkmark", destructive: false, accessibilityLabel: "Settle"
        )
        XCTAssertEqual(ThreadRowCopy.hint(swipeAction: settle, canSnooze: false, en), "Opens the thread. Swipe left to settle.")
        XCTAssertEqual(ThreadRowCopy.hint(swipeAction: settle, canSnooze: false, ko), "스레드를 엽니다. 왼쪽으로 밀면 정리 동작이 나옵니다.")
        XCTAssertEqual(ThreadRowCopy.hint(swipeAction: nil, canSnooze: false, ko), "스레드를 엽니다")
        XCTAssertEqual(ThreadMediaAction.copyImage.title, "Copy image")
        GoatL10n.setActiveLocale(ko)
        XCTAssertEqual(ThreadMediaAction.copyImage.title, "이미지 복사")
    }

    /// `.caption` is 11pt at the small text sizes; `goatFont` keeps 12. Symbols may be smaller.
    func testOwnedTextKeepsTheTwelvePointFloor() throws {
        for file in ["Detail/ThreadWorkLogHeaderViews", "Detail/ThreadPendingChildRequestsView", "Detail/ThreadMarkdownImageView",
                     "List/ThreadRowView", "Agents/ProviderSubagentBar"] {
            let lines = try Self.source("Features/Threads/\(file).swift").components(separatedBy: "\n")
            for (index, line) in lines.enumerated() where line.contains(".font(.caption") {
                let previous = lines[max(0, index - 1)...index].joined()
                XCTAssertTrue(previous.contains("Image(systemName:"), "\(file):\(index + 1) \(line)")
            }
        }
        XCTAssertGreaterThanOrEqual(GoatTypography.scaledPointSize(for: .workLog, dynamicTypeSize: .xSmall), 12)
    }

    func testChevronsAreSilentAndTheirButtonsSpeak() throws {
        let source = try Self.source("Features/Threads/Detail/ThreadWorkLogHeaderViews.swift")
        let lines = source.components(separatedBy: "\n")
        let chevrons = lines.indices.filter { lines[$0].contains("chevron.") }
        XCTAssertEqual(chevrons.count, 3)
        for index in chevrons {
            let modifiers = lines[index..<min(lines.count, index + 5)].joined()
            XCTAssertTrue(modifiers.contains(".accessibilityHidden(true)"), "line \(index + 1)")
        }
        XCTAssertEqual(ThreadSubagentGroupView.accessibilityLabel([], now: .now, locale: Locale(identifier: "en")), "0 subagents")
    }


    // MARK: - Live QA: thread cards and board names

    func testAReplyMountsOneStackOfThreadCards() throws {
        let source = try Self.source("Features/Threads/Detail/ThreadFeedRowView.swift")
        XCTAssertEqual(source.components(separatedBy: "TurnThreadCardsStackView(").count - 1, 1)
        XCTAssertFalse(source.contains("TurnThreadCardsView("), "the same threads would show twice")
    }

    /// The hub lists a thread of another machine once directly and once through its relay.
    func testACardFindsAThreadListedTwiceOnOneMachine() {
        // A launch names its machine by a Pen node id, which the thread list may not know.
        let card = ThreadFeedTurnThreadCard(
            threadID: "thr_dup", childKind: .subthread, via: .send, hostLabel: "Studio", nodeID: "device-9"
        )
        let copies = [listed("env-a::thr_dup", machine: "Studio"), listed("node-a::thr_dup", machine: "Studio")]
        XCTAssertEqual(TurnThreadCardsExtractor.matchLiveThread(for: card, in: copies)?.title, "Fix the build")
        let elsewhere = [listed("env-a::thr_dup", machine: "Studio"), listed("env-b::thr_dup", machine: "Mini")]
        let unnamed = ThreadFeedTurnThreadCard(threadID: "thr_dup", childKind: .subthread, via: .send, nodeID: "device-9")
        XCTAssertNil(TurnThreadCardsExtractor.matchLiveThread(for: unnamed, in: elsewhere), "two machines leave it open")
        let here = TurnThreadCardsContext(threadID: "env-c::thr_here", environmentID: "env-c")
        XCTAssertEqual(CrossThreadTitleIndex.listedTitle(for: card, in: copies, context: here), "Fix the build", "one machine, listed twice")
        XCTAssertEqual(CrossThreadTitleIndex.listedTitle(for: card, in: elsewhere, context: here), "Fix the build", "the card names Studio")
        XCTAssertNil(CrossThreadTitleIndex.listedTitle(for: unnamed, in: elsewhere, context: here), "nothing says which of the two it is")
    }

    func testCardsCoverEveryThreadOnceAndOpenOnTheRightMachine() {
        let own = ThreadFeedTurnThreadCard(threadID: "thr_a", title: "A", childKind: .subagent)
        let cards = TurnThreadCardsExtractor.cards([own], covering: [
            ThreadFeedTurnThreadTarget(threadID: "thr_a", title: "A again", via: .send),
            ThreadFeedTurnThreadTarget(threadID: "thr_b", title: "B", via: .send),
        ])
        XCTAssertEqual(cards.map(\.threadID), ["thr_a", "thr_b"])
        XCTAssertEqual(cards.map(\.title), ["A", "B"])
        // The open thread is relayed from node-peer, so a card without a machine runs there too.
        let relayed = TurnThreadCardsContext(
            threadID: "env-hub::goat2-remote:node-peer:thr_parent", environmentID: "env-hub", machineNodeID: "node-hub"
        )
        XCTAssertEqual(own.openThreadID(in: relayed), "goat2-remote:node-peer:thr_a")
        XCTAssertEqual(own.openThreadID(in: TurnThreadCardsContext(threadID: "env-hub::thr_parent", environmentID: "env-hub")), "thr_a")
        let found = own.enriched(with: listed("env-a::thr_a", machine: "Studio"))
        XCTAssertEqual(found.openThreadID(in: relayed), "env-a::thr_a", "a listed thread wins")
    }

    func testAKeptOutputPlacesACardFromTheWholeTurnItem() throws {
        for item in [
            #"{"turnItem":{"output":{"threadId":"thr_far","peerNodeId":"node-far","host":"Mini"}}}"#,
            #"{"value":{"item":{"body":{"output":"{\"threadId\":\"thr_far\",\"peerNodeId\":\"node-far\",\"host\":\"Mini\"}"}}}}"#,
        ] {
            let output = try XCTUnwrap(TurnThreadCardsExtractor.keptOutput(ofTurnItem: item))
            let place = TurnThreadCardsExtractor.keptResultPlace(threadID: "thr_far", keptOutputRaw: output)
            XCTAssertEqual(place?.nodeID, "node-far")
            XCTAssertEqual(place?.hostLabel, "Mini")
        }
        XCTAssertNil(TurnThreadCardsExtractor.keptOutput(ofTurnItem: #"{"turnItem":{"outputOmitted":true}}"#))
    }

    func testALiveMemberUpdateKeepsTheThreadTitle() throws {
        let known = ThreadBoardMember(id: Self.memberID, alias: "", threadTitle: "Live QA Lane", threadKey: Self.memberThread)
        let raw = #"{"type":"board_update","boardId":"brd_1","update":{"type":"member","membership":{"memberId":"\#(Self.memberID)","threadKey":"\#(Self.memberThread)","active":true,"status":"done"}}}"#
        let update = try XCTUnwrap(MobileWireBoardProjector.projectBoardUpdate(rawJSON: raw, membersByID: [known.id: known])).update
        guard case .member(let member) = update else { return XCTFail("\(update)") }
        XCTAssertEqual(member.displayName, "Live QA Lane")
        XCTAssertEqual(member.status, .done)
    }

    func testAChildCardNeverShowsTheSilentMarker() {
        let card = ThreadFeedTurnThreadCard(threadID: "thr_quiet", childKind: .subagent, excerpt: "Looking at the log")
        let live = listed("env-a::thr_quiet", machine: "Studio", preview: "NO_REPLY")
        XCTAssertEqual(card.enriched(with: live).excerpt, "Looking at the log")
    }

    private static let memberID = "bmb_ccb1b34300000000000000000000beef"
    private static let memberThread = "thr_04b140785ffd0b0d1d4732d02f274a64"

    func testABoardMemberWithoutAnAliasNeverShowsItsRawID() throws {
        let member = try XCTUnwrap(MobileWireBoardProjector.decodeMember([
            "memberId": Self.memberID, "threadKey": Self.memberThread, "active": true, "status": "working",
        ]))
        XCTAssertEqual(member.displayName, "thr_04b1…4a64")
    }

    func testTheBoardNamesMembersAndAuthorsByTheirThreads() async throws {
        let live = try await connectedClient()
        sendCard(live, id: Self.memberThread, status: "running", extra: ["title": "Live QA Lane"])
        answerBoardCalls(live)
        let board = try await LiveThreadBoardService(client: live.client).fetchBoard(threadID: "\(Self.env)::thr-parent")
        XCTAssertEqual(board.members.map(\.displayName), ["Live QA Lane"])
        XCTAssertEqual(board.posts.map(\.authorName), ["Live QA Lane"])
    }

    // MARK: - Fixtures

    private static func source(_ path: String) throws -> String {
        let root = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
        return try String(contentsOf: root.appendingPathComponent("Sources/" + path), encoding: .utf8)
    }

    private func waitUntil(_ condition: () -> Bool, seconds: Double = 10) async {
        let deadline = Date().addingTimeInterval(seconds)
        while !condition(), Date() < deadline {
            try? await Task.sleep(for: .milliseconds(20))  // discipline-allow: test-fixed-sleep bounded poll
        }
    }

    private func loaded(_ id: String, _ client: FinderSpy) async -> ThreadDetailViewModel {
        let model = ThreadDetailViewModel(threadID: id, machineID: "mac", client: client)
        await model.load()
        return model
    }

    private func listed(
        _ id: String, machine: String, preview: String = "", status: ThreadListStatus = .working
    ) -> ThreadSummary {
        ThreadSummary(
            id: id, title: "Fix the build", projectName: "goat", machineName: machine, previewText: preview, runState: status.runState,
            unreadCount: 0, isPinned: false, machineID: HostScopedThreadID.environmentID(from: id) ?? "", status: status
        )
    }

    private func answerBoardCalls(_ live: Live) {
        let member = #"{"memberId":"\#(Self.memberID)","threadKey":"\#(Self.memberThread)","active":true,"status":"working"}"#
        let event = #"{"eventId":"ev1","seq":1,"kind":"progress","text":"Tests pass","author":{"kind":"member","memberId":"\#(Self.memberID)"},"createdAt":"2026-12-22T03:00:00Z"}"#
        live.bridge.rpcResponder = { method, params in
            guard method == "board_action" else { return (true, "{}", nil) }
            let result = if params.contains("list_for_thread") {
                #"{"boards":[{"summary":{"boardId":"brd_thr-parent"}}]}"#
            } else if params.contains("plan_read") {
                #"{"plan":{"boardId":"brd_thr-parent","outcomes":[]}}"#
            } else if params.contains(#""members""#) {
                #"{"boardId":"brd_thr-parent","members":[\#(member)]}"#
            } else {
                #"{"boardId":"brd_thr-parent","epoch":"e1","highWater":1,"events":[\#(event)]}"#
            }
            return (true, #"{"boardAction":{"result":\#(result)}}"#, nil)
        }
    }

    private struct Live {
        let client: LiveGoatCoreClient
        let bridge: FakeNativeClientBridge
        let socket: String
    }

    private final class Flag: @unchecked Sendable {
        private let lock = NSLock()
        private var value = false
        var isSet: Bool { lock.withLock { value } }
        func set() { lock.withLock { value = true } }
    }

    private func childReads(_ bridge: FakeNativeClientBridge) -> Int {
        bridge.recordedRPCs.filter { $0.method == "read_page" && $0.paramsJSON.contains("thr-child") }.count
    }

    private func connectedClient() async throws -> Live {
        let bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { method, params in
            guard method == "read_page" else { return (true, "{}", nil) }
            guard params.contains("thr-child") else {
                return (true, #"{"type":"page","threadId":"thr-parent","hasMore":false,"lines":[]}"#, nil)
            }
            return (true, #"{"type":"page","threadId":"thr-child","hasMore":false,"lines":[{"type":"request.opened","seq":1,"requestId":"appr-child","kind":"approval","summary":"Run swift test"}]}"#, nil)
        }
        let store = NativePairedMachineStore(backend: InMemoryKeychainBackend())
        store.savePairedMachines([
            PersistedPairedMachineRecord(
                environmentID: Self.env, nodeID: "node-b24-123456789012345678", displayName: "Studio",
                remoteNoisePubB64: "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=", relays: ["wss://relay.invalid"],
                direct: [], hostAddress: "wss://relay.invalid", routeKindRaw: ConnectionRouteKind.penRelay.rawValue
            ),
        ])
        store.saveActiveMachineID(Self.env)
        let client = LiveGoatCoreClient(bridge: bridge, identity: .preview, machineStore: store, enableNetworkMonitor: false)
        _ = try await client.loadWorkspaceSnapshot()
        let socket = try XCTUnwrap(bridge.openedSockets.first?.socketID)
        bridge.triggerWake(with: NativeChangeBatch(
            changes: [.socketStateChanged(environmentID: Self.env, socketID: socket, state: "connected", detail: nil)], hasMore: false
        ))
        await client.waitForDrainIdle()
        return Live(client: client, bridge: bridge, socket: socket)
    }

    private func sendCard(
        _ live: Live, id: String, status: String, parent: String? = nil, machine: String? = nil,
        extra: [String: Any] = [:], updatedAt: String = "2026-12-22T01:00:05Z"
    ) {
        var card: [String: Any] = ["id": id, "title": "Title \(id)", "status": status, "updatedAt": updatedAt]
        if status == "needs_approval" {
            card["status"] = "running"
            card["openRequestKind"] = "approval"
            card["openAsks"] = 1
        }
        if let parent { card["parent"] = ["threadId": parent, "relationship": "subagent"] }
        if let machine { card["machine"] = ["nodeId": machine, "name": machine] }
        card.merge(extra) { _, new in new }
        live.bridge.emitInboundFrame(
            environmentID: Self.env, socketID: live.socket,
            rawJSON: LiveGoatCoreClientProjections.encodeJSON(["type": "card_changed", "card": card])
        )
    }
}

/// Answers with one waiting child until told to fail.
private final class FinderSpy: GoatCoreClientForwarding, ThreadChildRequestsClient, ThreadWaitingChildrenClient, @unchecked Sendable {
    let base = PreviewGoatCoreClient()
    var readyForwardingTarget: (any GoatCoreClientProtocol)? { base }
    func forwardingTarget(operation: String) async throws -> any GoatCoreClientProtocol { base }

    var waiting: [ThreadSummary] = []
    var failsReads = false
    var failsLists = false
    private(set) var asked: [UInt64?] = []
    private(set) var wasAskedOnMain = false

    func loadThreadDetail(threadID: String, machineID: String?) async throws -> ThreadDetailSnapshot {
        ThreadDetailSnapshot(
            summary: ThreadSummary(
                id: threadID, title: "Parent", projectName: "goat", machineName: "mac", previewText: "", runState: .idle,
                unreadCount: 0, isPinned: false, machineID: "mac"
            ),
            messages: [], activeModelLabel: "Codex"
        )
    }

    func waitingChildren(of parentThreadID: String, machines: Set<String>, since revision: UInt64?) async throws -> ThreadWaitingChildren? {
        if pthread_main_np() != 0 { wasAskedOnMain = true }
        asked.append(revision)
        if failsLists { throw GoatCoreError.rpcFailure(message: "offline") }
        return revision == 7 ? nil : ThreadWaitingChildren(threads: waiting, cardsRevision: 7)
    }

    func threadCards() async throws -> [ThreadSummary] { waiting }

    func childThreadMessages(threadID: String, machineID: String?) async throws -> [ThreadMessageItem] {
        if failsReads { throw GoatCoreError.rpcFailure(message: "offline") }
        return [ThreadMessageItem(
            id: "m", role: .assistant, authorLabel: "GOAT", body: "", timestampLabel: "", isStreaming: false,
            inlineApproval: ThreadInlineApprovalCard(
                decisionID: "appr", title: "Run a command", summary: "swift test", requiresBiometricApproval: false, canRespond: true
            )
        )]
    }
}

/// The live client with a header that never loads.
private final class FailingChromeClient: GoatCoreClientForwarding, @unchecked Sendable {
    let live: LiveGoatCoreClient
    init(_ live: LiveGoatCoreClient) { self.live = live }
    var readyForwardingTarget: (any GoatCoreClientProtocol)? { live }
    func forwardingTarget(operation: String) async throws -> any GoatCoreClientProtocol { live }
    func loadThreadChrome(threadID: String) async throws -> ThreadChromeSnapshot { throw GoatCoreError.rpcFailure(message: "offline") }
}

/// Serves an SVG, an HTML page, a missing file and a large SVG that declares no length.
private final class SVGServer: URLProtocol, @unchecked Sendable {
    static let svg = "<svg xmlns='http://www.w3.org/2000/svg'/>"
    override class func canInit(with request: URLRequest) -> Bool { request.url?.host == "svg.test" }
    override class func canonicalRequest(for request: URLRequest) -> URLRequest { request }
    override func stopLoading() {}
    override func startLoading() {
        guard let url = request.url else { return }
        let body = switch url.lastPathComponent {
        case "page.svg": "<html><script>alert(1)</script></html>"
        case "large.svg": Self.svg + String(repeating: " ", count: 4096)
        default: Self.svg
        }
        let status = url.lastPathComponent == "missing.svg" ? 404 : 200
        guard let response = HTTPURLResponse(url: url, statusCode: status, httpVersion: nil, headerFields: nil) else { return }
        client?.urlProtocol(self, didReceive: response, cacheStoragePolicy: .notAllowed)
        client?.urlProtocol(self, didLoad: Data(body.utf8))
        client?.urlProtocolDidFinishLoading(self)
    }
}

#if canImport(AppKit)
@Observable
@MainActor
private final class TickProbe {
    var phase = ScenePhase.active
    @ObservationIgnored var dates: Set<Date> = []
}

private struct TickProbeView: View {
    let probe: TickProbe

    var body: some View {
        ThreadSecondTicker(isRunning: true) { date in
            let _ = probe.dates.insert(date)
            Text(date.formatted(.iso8601))
        }
        .environment(\.scenePhase, probe.phase)
    }
}
#endif
