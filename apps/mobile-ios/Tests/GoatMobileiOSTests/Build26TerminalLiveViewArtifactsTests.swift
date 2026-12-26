import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Build 26 lane I3: terminal sizing, words and clipboard writes, live view keys and tabs, and saving, editing and drawing
/// artifacts. Full-screen MCP apps are in Build26McpAppFullscreenTests, and the real terminal surface in
/// Build26TerminalSurfaceTests (simulator only).
@MainActor
final class Build26TerminalLiveViewArtifactsTests: XCTestCase {

    // MARK: - D4-NEW-06 Selection

    /// Ghostty multiplies by the content scale itself, so one function passes every touch on, in points.
    func testEveryTouchReachesTheTerminalInPoints() throws {
        let source = try Self.source("Features/DevTools/Terminal/GoatTerminalCoreView.swift")
        XCTAssertEqual(source.components(separatedBy: "ghostty_surface_mouse_pos(").count - 1, 1)
        XCTAssertFalse(source.contains("* contentScaleFactor"))
    }

    // MARK: - D4-NEW-11 Fit

    func testANewGridIsSentOnceItSettles() async throws {
        let (model, client) = try await Self.terminal()
        let id = try XCTUnwrap(model.activeSession?.sessionID)
        model.measuredGrid(TerminalDimensions(cols: 60, rows: 40), forSessionID: id)
        model.measuredGrid(TerminalDimensions(cols: 52, rows: 30), forSessionID: id)
        model.measuredGrid(TerminalDimensions(cols: 48, rows: 22), forSessionID: id)
        XCTAssertFalse(model.showsFitButton, "the size is about to be sent, so the button would only flash")
        await model.fitTask?.value
        XCTAssertEqual(client.resizes, [TerminalDimensions(cols: 48, rows: 22)])
        XCTAssertEqual(model.activeSession?.dimensions, TerminalDimensions(cols: 48, rows: 22))
        XCTAssertFalse(model.showsFitButton)
    }

    func testAnotherDevicesSizeIsOfferedAndNeverFoughtOver() async throws {
        let (model, client) = try await Self.terminal()
        let id = try XCTUnwrap(model.activeSession?.sessionID)
        model.measuredGrid(TerminalDimensions(cols: 48, rows: 22), forSessionID: id)
        await model.fitTask?.value
        model.applyLiveLifecycleEvent(.resized(cols: 160, rows: 50, leads: nil), forSessionID: id)
        await model.fitTask?.value
        XCTAssertEqual(client.resizes.count, 1)
        XCTAssertTrue(model.showsFitButton)
        await model.fitTerminal(cols: 48, rows: 22)
        XCTAssertFalse(model.showsFitButton)
    }

    /// Clearing the scrollback or switching between Light and Dark makes the surface report the size it already had.
    func testTheSameSizeMeasuredAgainNeverTakesTheTerminalBack() async throws {
        let (model, client) = try await Self.terminal()
        let id = try XCTUnwrap(model.activeSession?.sessionID)
        let phone = TerminalDimensions(cols: 48, rows: 22)
        model.measuredGrid(phone, forSessionID: id)
        await model.fitTask?.value
        model.applyLiveLifecycleEvent(.resized(cols: 200, rows: 50, leads: nil), forSessionID: id)
        model.measuredGrid(phone, forSessionID: id)
        await model.fitTask?.value
        XCTAssertEqual(client.resizes, [phone])
        XCTAssertTrue(model.showsFitButton)
        model.measuredGrid(TerminalDimensions(cols: 90, rows: 18), forSessionID: id)
        await model.fitTask?.value
        XCTAssertEqual(client.resizes.count, 2, "a rotation is a new size")
        await model.openSession("term-9")
        let other = try XCTUnwrap(model.activeSession?.sessionID)
        XCTAssertNotEqual(other, id)
        model.measuredGrid(TerminalDimensions(cols: 90, rows: 18), forSessionID: other)
        await model.fitTask?.value
        XCTAssertEqual(client.resizes.count, 3, "another terminal has not been sized yet")
    }

    func testAGridMeasuredWhileReconnectingIsSentAfterwards() async throws {
        let (model, client) = try await Self.terminal()
        let id = try XCTUnwrap(model.activeSession?.sessionID)
        model.applyLiveLifecycleEvent(.transportDisconnected, forSessionID: id)
        model.measuredGrid(TerminalDimensions(cols: 48, rows: 22), forSessionID: id)
        await model.fitTask?.value
        XCTAssertEqual(client.resizes, [])
        XCTAssertFalse(model.canSendFit)
        model.applyLiveLifecycleEvent(.transportReconnected, forSessionID: id)
        XCTAssertTrue(model.canSendFit, "the screen sends the waiting size when this turns true")
        model.scheduleFit()
        await model.fitTask?.value
        XCTAssertEqual(client.resizes, [TerminalDimensions(cols: 48, rows: 22)])
    }

    func testAGridOfAnotherTerminalIsIgnored() async throws {
        let (model, client) = try await Self.terminal()
        model.measuredGrid(TerminalDimensions(cols: 48, rows: 22), forSessionID: "someone-else")
        await model.fitTask?.value
        XCTAssertNil(model.localGrid)
        XCTAssertEqual(client.resizes, [])
    }

    // MARK: - D4-NEW-22 Words

    /// Every key of this lane exists in all nine languages, and no language falls back to the key itself.
    func testEveryNewWordHasNineLanguages() throws {
        let data = try Data(contentsOf: Self.root.appendingPathComponent("Resources/Localizable.xcstrings"))
        let catalog = try XCTUnwrap(JSONSerialization.jsonObject(with: data) as? [String: Any])
        let strings = try XCTUnwrap(catalog["strings"] as? [String: Any])
        let keys = TerminalL10n.Key.allCases.map(\.rawValue) + RemoteBrowserL10n.Key.allCases.map(\.rawValue)
            + ArtifactL10n.Key.allCases.map(\.rawValue) + ["mcp_app_open_fullscreen"]
        for key in keys {
            let words = (strings[key] as? [String: Any])?["localizations"] as? [String: Any]
            XCTAssertEqual(Set((words ?? [:]).keys), Set(GoatSupportedLocale.allCases.map(\.rawValue)), key)
        }
    }

    func testTheTerminalSpeaksKorean() {
        let ko = Locale(identifier: "ko")
        XCTAssertEqual(terminalMenuStatus(.running, locale: ko), "준비됨")
        XCTAssertEqual(terminalCloseCopy(labels: ["zsh"], locale: ko).title, "\"zsh\" 터미널을 닫을까요?")
        XCTAssertEqual(terminalKeyTitle("paste", locale: ko), "붙여넣기")
        XCTAssertEqual(terminalKeyTitle("esc", locale: ko), "esc")
        XCTAssertEqual(TerminalL10n.format(.tapToFit, locale: ko, Int64(48), Int64(22)), "화면에 맞추기 (48×22)")
        XCTAssertEqual(TerminalL10n.format(.lineLabel, locale: ko, Int64(3), "ls"), "3번째 줄: ls")
        XCTAssertEqual(terminalCloseCopy(labels: ["zsh"], locale: Locale(identifier: "en")).title, "Close terminal \"zsh\"?")
    }

    func testTheTerminalScreensHoldNoEnglishOfTheirOwn() throws {
        let words = try NSRegularExpression(pattern: #"(Text|Button|alert|Section|navigationTitle|accessibilityLabel)\("[A-Z][a-z]"#)
        for file in ["TerminalView", "TerminalControls", "TerminalContextSheet", "NewTerminalSheetView", "NewTerminalSheetComponents"] {
            let source = try Self.source("Features/DevTools/Terminal/\(file).swift")
                // Drawn on a Mac only, where there is no terminal.
                .replacingOccurrences(of: "Text(\"Terminal rendering is available on iOS.\")", with: "")
            let found = words.matches(in: source, range: NSRange(source.startIndex..., in: source))
                .compactMap { Range($0.range, in: source).map { String(source[$0]) } }
            XCTAssertEqual(found, [], file)
        }
    }

    // MARK: - BT-14 Clipboard writes

    private func osc52(_ text: String, target: String = "c", end: String = "\u{07}") -> Data {
        Data("\u{1B}]52;\(target);\(Data(text.utf8).base64EncodedString())\(end)".utf8)
    }

    func testAProgramsCopyIsReadWholeOrInPieces() {
        var scanner = TerminalOSC52Scanner()
        XCTAssertEqual(scanner.scan(osc52("안녕하세요 🚀")), ["안녕하세요 🚀"])
        XCTAssertEqual(scanner.scan(osc52("st", target: "", end: "\u{1B}\\")), ["st"])
        XCTAssertEqual(scanner.scan(osc52("a") + Data("text".utf8) + osc52("b", target: "pc")), ["a", "b"])
        var collected: [String] = []
        for byte in Data("before".utf8) + osc52("split", end: "\u{1B}\\") + Data("after".utf8) { collected += scanner.scan(Data([byte])) }
        XCTAssertEqual(collected, ["split"])
    }

    func testReadsClearsAndBadPayloadsAreRefused() {
        var scanner = TerminalOSC52Scanner()
        for refused in ["52;c;?", "52;;?", "52;c;", "52;c;!", "52;c;YQ", "52;c;YR==", "52;x;YQ==", "52;c;/w==", "8;;https://a.b", "520;c;YQ=="] {
            XCTAssertEqual(scanner.scan(Data("\u{1B}]\(refused)\u{07}".utf8)), [], refused)
        }
        XCTAssertEqual(scanner.scan(Data("\u{1B}]52;c;YQ\u{18}==\u{07}".utf8)), [], "CAN ends the sequence")
        XCTAssertEqual(scanner.scan(osc52("ok")), ["ok"], "the scanner recovers")
    }

    func testTheCopyLimitIsTheWebs() {
        var scanner = TerminalOSC52Scanner()
        let largest = String(repeating: "a", count: 100 * 1024)
        XCTAssertEqual(scanner.scan(osc52(largest)), [largest])
        XCTAssertEqual(scanner.scan(osc52(largest + "a")), [])
        XCTAssertEqual(scanner.scan(osc52(String(repeating: "a", count: 300_000))), [])
        XCTAssertEqual(scanner.scan(osc52("after")), ["after"])
    }

    /// The last byte of these syllables is a C1 control in 8-bit terminals.
    func testKoreanTextNeverStartsOrEndsACopy() {
        var scanner = TerminalOSC52Scanner()
        XCTAssertEqual(scanner.scan(Data("핝52;c;YQ==\u{07}".utf8)), [])
        XCTAssertEqual(scanner.scan(Data("\u{1B}]52;c;YQ==한\u{07}".utf8)), [])
    }

    func testReplayedOrUnwatchedCopiesStayOffTheClipboard() {
        var clipboard = TerminalProgramClipboard()
        XCTAssertNil(clipboard.output(osc52("old"), isLive: false, isWatched: true))
        XCTAssertNil(clipboard.output(osc52("hidden"), isLive: true, isWatched: false))
        XCTAssertNil(clipboard.output(Data("\u{1B}]52;c;YQ".utf8), isLive: true, isWatched: true))
        XCTAssertNil(clipboard.output(Data(), isLive: false, isWatched: true), "a replay drops the half-read copy")
        XCTAssertNil(clipboard.output(Data("==\u{07}".utf8), isLive: true, isWatched: true))
        XCTAssertEqual(clipboard.output(osc52("one") + osc52("two"), isLive: true, isWatched: true), "two")
    }

    // MARK: - BT-07 Keys

    func testKeysMatchTheHostContract() {
        let down = LiveGoatCoreClient.encodeLiveViewInputEvent(.key(action: .down, key: .enter))
        XCTAssertEqual(down as NSDictionary, [
            "type": "key", "action": "down", "key": "Enter", "code": "Enter", "keyCode": 13, "text": "\r", "modifiers": 0,
        ] as NSDictionary)
        let up = LiveGoatCoreClient.encodeLiveViewInputEvent(.key(action: .up, key: .enter))
        XCTAssertNil(up["text"])
        let codes = Dictionary(uniqueKeysWithValues: RemoteBrowserKey.allCases.map { ($0.rawValue, $0.keyCode) })
        XCTAssertEqual(codes, [
            "Enter": 13, "Backspace": 8, "Tab": 9, "Escape": 27, "ArrowLeft": 37, "ArrowUp": 38, "ArrowRight": 39, "ArrowDown": 40,
        ])
        XCTAssertEqual(Set(RemoteBrowserKey.row), Set(RemoteBrowserKey.allCases))
        XCTAssertNil(LiveGoatCoreClient.encodeLiveViewInputEvent(.key(action: .down, key: .tab))["text"])
    }

    func testAKeyIsPressedAndReleasedOnlyInControl() async throws {
        let (model, service) = try await Self.browser()
        model.pressKey(.backspace)
        XCTAssertEqual(model.blockedActionCount, 1)
        _ = await model.takeControl()
        model.pressKey(.escape)
        await model.drainInputQueue()
        let events = await service.recordedInputs().map(\.event)
        XCTAssertEqual(events, [.key(action: .down, key: .escape), .key(action: .up, key: .escape)])
        XCTAssertFalse(model.diagnostics.contains { $0.contains("Escape") }, "diagnostics never name what was typed")
        model.teardown()
    }

    func testReturnSendsTheTextAndThenPressesEnter() async throws {
        let (model, service) = try await Self.browser()
        _ = await model.takeControl()
        model.textDraft = "goat"
        model.submitText()
        model.submitText()
        model.textDraft = "next"
        model.pressKey(.tab)
        await model.drainInputQueue()
        let events = await service.recordedInputs().map(\.event)
        XCTAssertEqual(events, [
            .text("goat"), .key(action: .down, key: .enter), .key(action: .up, key: .enter),
            .text("next"), .key(action: .down, key: .tab), .key(action: .up, key: .tab),
        ])
        model.teardown()
    }

    func testTheDesktopTakesKeysToo() async throws {
        let service = PreviewRemoteBrowserService()
        let model = RemoteBrowserViewModel(service: service, threadId: "thread", surface: .desktop)
        await model.load()
        await waitUntilPolled("frame") { model.frame != nil }
        _ = await model.takeControl()
        model.pressKey(.enter)
        await model.drainInputQueue()
        let count = await service.recordedInputs().count
        XCTAssertEqual(count, 2)
        XCTAssertFalse(model.canOpenPage)
        model.teardown()
    }

    // MARK: - BT-08 Tabs

    func testAThreadWithoutTabsOpensItsFirstPage() async throws {
        let service = PreviewRemoteBrowserService(tabs: [])
        let model = RemoteBrowserViewModel(service: service, threadId: "thread")
        await model.load()
        XCTAssertTrue(model.showsOpenPage)
        XCTAssertTrue(model.canEditAddress, "no lease is needed for a first page")
        model.addressDraft = "example.com"
        await model.submitAddress()
        let opened = await service.navigations()
        XCTAssertEqual(opened.map(\.openedNewTab), [true])
        XCTAssertNil(opened.first?.tabId)
        XCTAssertFalse(model.showsOpenPage)
        XCTAssertNotNil(model.activeTabId)
        await waitUntilPolled("the new tab's picture") { model.frame?.tabId == model.activeTabId }
        model.teardown()
    }

    func testNewTabOpensBesideTheOthersAndCanBeCancelled() async throws {
        let (model, service) = try await Self.browser()
        let before = model.activeTabId
        XCTAssertFalse(model.canEditAddress)
        model.requestNewTab()
        XCTAssertTrue(model.canEditAddress)
        model.cancelNewTab()
        XCTAssertFalse(model.canEditAddress)
        model.requestNewTab()
        model.addressDraft = "example.com"
        await model.submitAddress()
        let last = await service.lastOpenedTabId()
        XCTAssertEqual(model.activeTabId, last)
        XCTAssertNotEqual(model.activeTabId, before)
        XCTAssertFalse(model.newTabRequested)
        XCTAssertEqual(model.addressDraft, "")
        model.teardown()
    }

    func testAnOlderTabListDoesNotTakeTheNewTabAway() async throws {
        let (model, _) = try await Self.browser()
        let listed = model.tabs
        model.follow(openedTab: "tab-new")
        XCTAssertEqual(model.activeTabId, "tab-new")
        XCTAssertTrue(model.includingOpenedTab(listed).contains { $0.id == "tab-new" })
        let named = listed + [RemoteBrowserTab(id: "tab-new", owner: .person)]
        XCTAssertEqual(model.includingOpenedTab(named), named)
        XCTAssertEqual(model.includingOpenedTab(listed), listed, "once the list has named it, the list decides")
        model.teardown()
    }

    /// A reconnect loads the screen again while the host opens the page. Only a person's own choice of a tab keeps the new one away.
    func testANewTabIsShownAfterAReconnectButNotOverAnotherChoice() async throws {
        for chooses in [false, true] {
            let (model, service) = try await Self.browser()
            await service.setPausesNavigation(true, openInNewTab: false)
            model.requestNewTab()
            model.addressDraft = "example.com"
            let opening = Task { await model.submitAddress() }
            await waitUntilPolled("the host opens the page") { await service.pausedNavigationCount() == 1 }
            let choice = try XCTUnwrap(model.tabs.first { $0.id != model.activeTabId }?.id)
            if chooses {
                model.selectTab(choice)
            } else {
                await service.pushSessionState(.connected(generation: 9))
                await waitUntilPolled("the reload") { model.lastSessionGeneration == 9 && model.loadState == .live }
            }
            await service.resumeNavigations()
            await opening.value
            let opened = await service.lastOpenedTabId()
            XCTAssertEqual(model.activeTabId, chooses ? choice : opened)
            XCTAssertFalse(model.newTabRequested)
            model.teardown()
        }
    }

    /// The host's list can arrive while the first page opens. The tab it selects by itself is nobody's choice.
    func testTabsThatArriveLateDoNotHideTheOpenedPage() async throws {
        let service = PreviewRemoteBrowserService(tabs: [])
        await service.setPausesNavigation(true, openInNewTab: false)
        let model = RemoteBrowserViewModel(service: service, threadId: "thread", initialPage: "http://localhost:3000/")
        let loading = Task { await model.load() }
        await waitUntilPolled("the host opens the page") { await service.pausedNavigationCount() == 1 }
        await service.hostListsTabs(PreviewRemoteBrowserService.defaultTabs)
        await waitUntilPolled("the late tabs") { model.activeTabId != nil }
        await service.resumeNavigations()
        await loading.value
        let opened = await service.lastOpenedTabId()
        XCTAssertEqual(model.activeTabId, opened)
        model.teardown()
    }

    func testAPageAskedForWhileOfflineOpensOnceConnected() async throws {
        let service = PreviewRemoteBrowserService()
        await service.pushSessionState(.disconnected)
        let model = RemoteBrowserViewModel(service: service, threadId: "thread", initialPage: "http://localhost:3000/")
        await model.load()
        await waitUntilPolled("offline") { model.loadState == .live }
        await model.openInitialPage()
        XCTAssertNotNil(model.initialPage, "it waits for the connection")
        await service.pushSessionState(.connected(generation: 2))
        await waitUntilPolled("the page") { await service.navigations().count == 1 }
        model.teardown()
    }

    func testANewTabThatClosedUnseenIsNotKept() async throws {
        let (model, _) = try await Self.browser()
        let listed = model.tabs
        model.follow(openedTab: "tab-new")
        model.selectTab(try XCTUnwrap(listed.first?.id))
        XCTAssertEqual(model.includingOpenedTab(listed), listed)
        model.teardown()
    }

    func testABadAddressAndAnOldHostAreExplained() async throws {
        let (model, service) = try await Self.browser()
        model.requestNewTab()
        model.addressDraft = "javascript:alert(1)"
        await model.submitAddress()
        XCTAssertNotNil(model.addressError)
        let none = await service.navigations()
        XCTAssertEqual(none.count, 0)
        await service.setOffline(true)
        await waitUntilPolled("disconnect") { model.unavailableReason == .disconnected }
        XCTAssertFalse(model.canOpenPage)
        model.teardown()
    }

    func testViewOnlyPhonesCannotOpenPages() async throws {
        let service = PreviewRemoteBrowserService(tabs: [], liveAccess: .viewOnly)
        let model = RemoteBrowserViewModel(service: service, threadId: "thread")
        await model.load()
        XCTAssertFalse(model.showsOpenPage)
        XCTAssertFalse(model.opensNewTab)
        model.teardown()
    }

    func testTheLiveClientAsksForANewTab() async throws {
        let bridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        store.savePairedMachines([PersistedPairedMachineRecord(
            environmentID: "env-1", nodeID: "node-1", displayName: "Studio",
            remoteNoisePubB64: Data(repeating: 0x42, count: 32).base64EncodedString(),
            relays: [], direct: [], hostAddress: "", routeKindRaw: "tailscale_direct"
        )])
        let client = LiveGoatCoreClient(bridge: bridge, identity: .preview, machineStore: store, enableNetworkMonitor: false)
        _ = try await client.loadWorkspaceSnapshot()
        bridge.rpcResponder = { method, _ in
            method == "live_view_navigate"
                ? (true, #"{"threadId":"thr-1","surface":"browser","tabId":"tab-9","controller":"none","canOperate":true,"generation":1}"#, nil)
                : (true, "{}", nil)
        }
        let service = LiveRemoteBrowserService(client: client, environmentID: "env-1")
        let state = try await service.openTab(threadId: "thr-1", url: "https://example.com/")
        XCTAssertEqual(state?.tabId, "tab-9")
        let call = try XCTUnwrap(bridge.recordedRPCs.last { $0.method == "live_view_navigate" })
        let params = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(call.paramsJSON))
        XCTAssertEqual(params["openNewTab"] as? Bool, true)
        XCTAssertNil(params["tabId"])
        _ = try await service.navigate(threadId: "thr-1", tabId: "tab-9", url: "https://example.com/")
        let second = try XCTUnwrap(bridge.recordedRPCs.last { $0.method == "live_view_navigate" })
        XCTAssertEqual(LiveGoatCoreClientProjections.parseJSONObject(second.paramsJSON)?["openNewTab"] as? Bool, false)
    }

    // MARK: - RP-02 Save

    func testCodeKeepsItsOwnKindOrBecomesAFile() {
        XCTAssertEqual(ArtifactSaveContent(code: "x", language: "HTML").kind, "html")
        XCTAssertEqual(ArtifactSaveContent(code: "x", language: "md").kind, "markdown")
        let swift = ArtifactSaveContent(code: "let a = 1", language: "swift")
        XCTAssertEqual(swift.kind, "code")
        XCTAssertEqual(ArtifactsModel.language(kind: swift.kind, title: swift.title), "swift")
        XCTAssertEqual(ArtifactSaveContent(code: "x", language: nil).title, "snippet")
        XCTAssertEqual(ArtifactSaveContent(kind: "code", title: " \n ", text: "x").storedTitle(locale: Locale(identifier: "en")), "Untitled")
        XCTAssertTrue(ArtifactsModel.isValidTitle(ArtifactSaveContent(
            kind: "code", title: String(repeating: "a\t", count: 300), text: "x").storedTitle()))
    }

    func testVisualsAreSavedAsWhatTheyAre() {
        func content(_ visual: ArtifactSaveable.Visual, _ source: String) -> ArtifactSaveContent {
            ArtifactSaveable.content(visual, source: source, title: "Plan", palette: .light, colorScheme: .light)
        }
        XCTAssertEqual(content(.chart, "{}").kind, "chart_json")
        XCTAssertEqual(content(.chart, "{}").text, "{}")
        XCTAssertEqual(content(.mermaid, "graph TD").kind, "mermaid")
        let page = content(.liveHtml, "<p id=\"mine\">Hi</p>")
        XCTAssertEqual(page.kind, "html")
        XCTAssertEqual(page.source, "<p id=\"mine\">Hi</p>")
        XCTAssertTrue(page.text.lowercased().contains("<!doctype html>"), "a live visual is a fragment, and the artifact a page")
        XCTAssertTrue(page.text.contains("id=\"mine\""))
    }

    func testARetryAfterALostAnswerReusesItsRequest() async throws {
        let client = EditableArtifactsClient()
        let ledger = ArtifactSaveLedger()
        let target = ArtifactSaveTarget(client: client, machineID: "env-1", threadID: "thr-1")
        let content = ArtifactSaveContent(code: "let a = 1", language: "swift")
        let key = ArtifactSaveLedger.key(content, machineID: "env-1", threadID: "thr-1")
        client.failure = ArtifactsClientError.host(message: "timed out")
        let first = await ledger.save(content, to: target)
        XCTAssertNil(first)
        XCTAssertEqual(ledger.state(for: key), .failed("Couldn't save the artifact: timed out"))
        client.failure = nil
        let saved = await ledger.save(content, to: target)
        XCTAssertEqual(ledger.state(for: key), .saved(try XCTUnwrap(saved)))
        _ = await ledger.save(content, to: target)
        XCTAssertEqual(client.creates.count, 2, "a saved block is opened, never saved again")
        XCTAssertEqual(Set(client.creates.map(\.requestKey)).count, 1)
        XCTAssertEqual(client.creates.last?.threadID, "thr-1")
    }

    func testMoreThanAMegabyteIsNotSent() async {
        let client = EditableArtifactsClient()
        let ledger = ArtifactSaveLedger()
        let content = ArtifactSaveContent(kind: "code", title: "big", text: String(repeating: "a", count: 1_048_577))
        await ledger.save(content, to: ArtifactSaveTarget(client: client, machineID: "env-1", threadID: "thr-1"))
        XCTAssertEqual(client.creates.count, 0)
        guard case .failed = ledger.state(for: ArtifactSaveLedger.key(content, machineID: "env-1", threadID: "thr-1")) else {
            return XCTFail("the person hears why")
        }
    }

    func testOnlyAConversationWithArtifactsOffersSaving() {
        let client = PreviewGoatCoreClient()
        func target(_ thread: String, machine: String?) -> ArtifactSaveTarget? {
            ArtifactSaveTarget(context: ThreadMcpAppFeedContext(
                client: client, viewModel: ThreadDetailViewModel(threadID: thread, client: client), environmentID: machine))
        }
        XCTAssertNil(ArtifactSaveTarget(context: nil))
        XCTAssertNil(target("thr-1", machine: nil))
        XCTAssertNil(target("goat2-remote:node:thr-1", machine: "env-1"))
        XCTAssertNotNil(target("thr-1", machine: "env-1"))
    }

    // MARK: - RP-02 Edit

    private func editor() async -> (ArtifactViewerModel, EditableArtifactsClient) {
        let client = EditableArtifactsClient()
        let model = ArtifactViewerModel(
            route: ArtifactViewerRoute(machineID: "env-1", machineLabel: "Studio", artifactID: "art-1"), client: client)
        await model.start(connected: true, connecting: false)
        return (model, client)
    }

    func testAnEditIsSavedOverTheVersionItStartedFrom() async throws {
        let (model, client) = await editor()
        model.beginEditing()
        XCTAssertEqual(model.sheet, .edit)
        XCTAssertFalse(model.canSaveDraft, "nothing has changed yet")
        model.draft?.text = "mine"
        let saved = await model.saveDraft()
        XCTAssertTrue(saved)
        XCTAssertEqual(client.updates.map(\.expectedVersion), [1])
        XCTAssertNil(model.draft)
        XCTAssertNil(model.sheet)
        XCTAssertEqual(model.text, .ready(text: "mine", source: .live))
        XCTAssertEqual(model.version, 2)
    }

    /// Build 33: the editor stays open for text typed while the save runs. It was thrown away before.
    func testTypingDuringASaveStaysInTheEditor() async throws {
        let (model, client) = await editor()
        model.beginEditing()
        model.draft?.text = "mine"
        client.duringUpdate = { await MainActor.run { model.draft?.text = "mine and more" } }
        let saved = await model.saveDraft()
        XCTAssertTrue(saved)
        XCTAssertEqual(client.currentText, "mine")
        XCTAssertEqual(model.draft?.text, "mine and more")
        XCTAssertEqual(model.sheet, .edit)
        XCTAssertTrue(model.canSaveDraft)
        client.duringUpdate = nil
        let savedAgain = await model.saveDraft()
        XCTAssertTrue(savedAgain)
        XCTAssertEqual(client.currentText, "mine and more")
        XCTAssertEqual(client.updates.map(\.expectedVersion), [1, 2], "it goes on from the version just written")
        XCTAssertNil(model.draft)
        XCTAssertNil(model.sheet)
    }

    /// Before the fix a save always named the newest version it had heard of, so it could write over unseen work.
    func testAnEditNeverWritesOverUnseenWork() async throws {
        let (model, client) = await editor()
        model.beginEditing()
        model.draft?.text = "mine"
        client.saveElsewhere("theirs")
        await model.start(connected: true, connecting: false)
        XCTAssertEqual(model.newerVersionThanDraft, 2)
        let saved = await model.saveDraft()
        XCTAssertFalse(saved)
        XCTAssertEqual(client.updates.map(\.expectedVersion), [1])
        XCTAssertEqual(client.currentText, "theirs")
        XCTAssertEqual(model.draft?.text, "mine")
        XCTAssertEqual(model.draft?.hasConflict, true)
        XCTAssertFalse(model.canSaveDraft)

        await model.openLatest()
        XCTAssertEqual(model.draft?.latest, ArtifactDraft.Latest(version: 2, text: "theirs"))
        XCTAssertEqual(model.draft?.text, "mine", "both texts are there to compare")
        model.keepDraft()
        let kept = await model.saveDraft()
        XCTAssertTrue(kept)
        XCTAssertEqual(client.updates.map(\.expectedVersion), [1, 2])
        XCTAssertEqual(client.currentText, "mine")
    }

    func testTheLatestCanReplaceTheDraft() async throws {
        let (model, client) = await editor()
        model.beginEditing()
        model.draft?.text = "mine"
        client.saveElsewhere("theirs")
        _ = await model.saveDraft()
        await model.openLatest()
        model.useLatest()
        XCTAssertEqual(model.draft?.text, "theirs")
        XCTAssertEqual(model.draft?.base, 2)
        XCTAssertEqual(model.draft?.hasConflict, false)
    }

    func testAFailedSaveKeepsTheTextAndItsRequest() async throws {
        let (model, client) = await editor()
        model.beginEditing()
        model.draft?.text = "mine"
        client.failure = ArtifactsClientError.host(message: "timed out")
        _ = await model.saveDraft()
        XCTAssertEqual(model.draft?.errorMessage, "timed out")
        XCTAssertEqual(model.draft?.text, "mine")
        client.failure = nil
        let saved = await model.saveDraft()
        XCTAssertTrue(saved)
        XCTAssertEqual(client.updates.count, 2)
        XCTAssertEqual(Set(client.updates.map(\.requestKey)).count, 1)
    }

    func testAnOfflineArtifactCannotBeEdited() async {
        let (model, _) = await editor()
        await model.start(connected: false, connecting: false)
        XCTAssertFalse(model.canEditText)
        model.beginEditing()
        XCTAssertNil(model.draft)
    }

    // MARK: - BT-16 Mermaid

    func testADiagramArtifactIsDrawnWithItsSourceOneTapAway() throws {
        XCTAssertEqual(ArtifactsModel.viewerMode(for: "mermaid"), .mermaid)
        XCTAssertEqual(ArtifactsModel.viewerMode(for: "code"), .source)
        let sheets = try Self.source("Features/Artifacts/ArtifactViewerSheets.swift")
        XCTAssertTrue(sheets.contains("MermaidDiagramView(source: text"))
        XCTAssertTrue(sheets.contains("if model.showSource {"))
    }

    /// I-22: a link in an HTML or SVG artifact opens. Without a handler the web view dropped every tap.
    func testLinksInsideArtifactsOpen() throws {
        let link = try XCTUnwrap(URL(string: "https://example.com/docs"))
        for mode in [LiveHtmlRenderMode.liveHtml, .svg] {
            XCTAssertEqual(LiveHtmlSecurityPolicy.navigationDecision(
                for: link, isMainFrame: true, isUserLinkActivated: true, mode: mode), .openExternal(link))
        }
        XCTAssertTrue(try Self.source("Features/Artifacts/ArtifactViewerSheets.swift").contains("onOpenExternalURL: { openURL($0) }"))
    }

    // MARK: - I-18 and I-21 Terminal links

    private func destinations(_ link: String, _ context: TerminalLinkContext, except refused: Set<String> = []) throws -> [TerminalLinkDestination] {
        TerminalLinks.destinations(for: try XCTUnwrap(URL(string: link)), context: context) { destination in
            switch destination {
            case .pullRequest: !refused.contains("pr")
            case .issue: !refused.contains("issue")
            case .computerPage: !refused.contains("live")
            case .web, .unreachable: true
            }
        }
    }

    private var linkContext: TerminalLinkContext {
        TerminalLinkContext(thread: GoatThreadRef(environmentId: "env-1", threadId: "thr-1"), projectID: "prj", cwd: "/w", machineName: "Studio")
    }

    func testPullRequestAndIssueLinksOpenInTheApp() throws {
        let pull = "https://github.com/goat-si/goat/pull/42"
        guard case .pullRequest(.pullRequest(let environment, let project, let repository, _, _, let thread, _), let number)? =
            try destinations(pull, linkContext).first else { return XCTFail("a pull request opens in the app") }
        XCTAssertEqual([environment, project, repository, thread], ["env-1", "prj", "goat-si/goat", "thr-1"])
        XCTAssertEqual(number, 42)
        XCTAssertEqual(try destinations(pull, linkContext).last, .web(try XCTUnwrap(URL(string: pull))))
        XCTAssertEqual(try destinations(pull, linkContext, except: ["pr"]).count, 1)
        var unknown = linkContext
        unknown.projectID = nil
        XCTAssertEqual(try destinations(pull, unknown).count, 1, "without a project only the browser can show it")
        XCTAssertEqual(try destinations("https://github.com/goat-si/goat/issues/7", linkContext).first,
                       .issue(ForgeIssueRef(host: "github.com", repository: "goat-si/goat", number: 7), cwd: "/w"))
        XCTAssertEqual(try destinations("https://gitlab.com/a/b/c/-/issues/9", linkContext).first,
                       .issue(ForgeIssueRef(host: "gitlab.com", repository: "a/b/c", number: 9), cwd: "/w"))
        for plain in ["https://github.com/goat-si/goat/issues", "https://example.com/docs/a/b/issues/3", "https://example.com"] {
            XCTAssertEqual(try destinations(plain, linkContext), [.web(try XCTUnwrap(URL(string: plain)))], plain)
        }
    }

    func testLocalhostMeansTheThreadsComputer() throws {
        let link = "http://localhost:3000/app?x=1"
        let page = try XCTUnwrap(URL(string: link))
        XCTAssertEqual(try destinations(link, linkContext), [.computerPage(page)], "over a relay it opens there")
        var direct = linkContext
        direct.directHost = "100.64.1.2"
        XCTAssertEqual(try destinations(link, direct), [.computerPage(page), .web(try XCTUnwrap(URL(string: "http://100.64.1.2:3000/app?x=1")))])
        direct.directHost = "fd7a::1"
        XCTAssertEqual(try destinations(link, direct).last, .web(try XCTUnwrap(URL(string: "http://[fd7a::1]:3000/app?x=1"))))
        XCTAssertEqual(try destinations(link, linkContext, except: ["live"]), [.unreachable(address: "localhost:3000")])
        for loopback in ["http://127.0.0.1:5173", "http://0.0.0.0:80", "http://[::1]:8080", "http://app.localhost", "http://127.9.9.9"] {
            XCTAssertTrue(TerminalLinks.isLoopback(try XCTUnwrap(URL(string: loopback))), loopback)
        }
        for other in ["http://localhost.example.com", "http://192.168.0.2", "https://127.example.com"] {
            XCTAssertFalse(TerminalLinks.isLoopback(try XCTUnwrap(URL(string: other))), other)
        }
    }

    func testOnlyAPrivateAddressStandsInForLocalhost() {
        for (address, host) in [
            ("192.168.0.5:4477", "192.168.0.5"), ("100.101.2.3:443", "100.101.2.3"), ("[fd7a:115c::1]:443", "fd7a:115c::1"),
            ("studio.local", "studio.local"), ("studio.tail1.ts.net:443", "studio.tail1.ts.net"),
        ] { XCTAssertEqual(TerminalLinks.privateHost(ofAddress: address), host) }
        for address in ["", "Hub", "via Studio", "203.0.113.9:443", "relay.example.com", "100.200.1.1", "[2001:db8::1]:443"] {
            XCTAssertNil(TerminalLinks.privateHost(ofAddress: address), address)
        }
    }

    func testALocalhostLinkOpensATabInTheLiveView() async throws {
        let service = PreviewRemoteBrowserService()
        let model = RemoteBrowserViewModel(service: service, threadId: "thread", initialPage: "http://localhost:3000/")
        await model.load()
        let opened = await service.navigations()
        XCTAssertEqual(opened.map(\.url), ["http://localhost:3000/"])
        XCTAssertEqual(opened.first?.openedNewTab, true)
        let last = await service.lastOpenedTabId()
        XCTAssertEqual(model.activeTabId, last)
        await model.load()
        let again = await service.navigations().count
        XCTAssertEqual(again, 1, "a reload does not open it twice")
        model.teardown()

        // The live host says it is connected as soon as the screen listens, which starts the load over.
        let connected = PreviewRemoteBrowserService()
        await connected.pushSessionState(.connected(generation: 4))
        let joining = RemoteBrowserViewModel(service: connected, threadId: "thread", initialPage: "http://localhost:3000/")
        await joining.load()
        await waitUntilPolled("the page on a connected host") { joining.activeTabId?.isEmpty == false && !joining.newTabRequested && joining.initialPage == nil }
        let joined = await connected.navigations().map(\.url)
        XCTAssertEqual(joined, ["http://localhost:3000/"])
        joining.teardown()

        let watcher = RemoteBrowserViewModel(
            service: PreviewRemoteBrowserService(liveAccess: .viewOnly), threadId: "thread", initialPage: "http://localhost:3000/")
        await watcher.load()
        XCTAssertNotNil(watcher.errorMessage)
        watcher.teardown()
    }

    // MARK: - Fixtures

    // MARK: - Evidence pictures

    /// Opt-in Light and Dark PNGs of the new controls (TEST_RUNNER_GOAT_SNAPSHOT_DIR on a simulator).
    func testWriteSnapshots() async throws {
        #if canImport(UIKit)
        guard let path = ProcessInfo.processInfo.environment["GOAT_SNAPSHOT_DIR"], !path.isEmpty else {
            throw XCTSkip("Set GOAT_SNAPSHOT_DIR (TEST_RUNNER_GOAT_SNAPSHOT_DIR on a simulator) to write evidence PNGs")
        }
        let directory = URL(fileURLWithPath: path, isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let (controlled, _) = try await Self.browser()
        _ = await controlled.takeControl()
        let (adding, _) = try await Self.browser()
        adding.requestNewTab()
        let empty = RemoteBrowserViewModel(service: PreviewRemoteBrowserService(tabs: []), threadId: "thread")
        await empty.load()
        let (editing, client) = await editor()
        editing.beginEditing()
        editing.draft?.text = "# Plan\nMy own words"
        let (compared, other) = await editor()
        compared.beginEditing()
        compared.draft?.text = "# Plan\nMy own words"
        other.saveElsewhere("# Plan\nSomeone else's words")
        _ = await compared.saveDraft()
        await compared.openLatest()
        XCTAssertEqual(client.currentText, "original")
        func live(_ model: RemoteBrowserViewModel) -> AnyView {
            AnyView(RemoteBrowserScreenView(viewModel: model, onClose: {}, managesLifecycle: false).environment(\.remoteBrowserHeadlessRender, true))
        }
        let shots: [(String, AnyView)] = [
            ("live-keys", live(controlled)), ("live-new-tab", live(adding)), ("live-open-page", live(empty)),
            ("artifact-edit", AnyView(ArtifactEditorSheet(model: editing))), ("artifact-conflict", AnyView(ArtifactEditorSheet(model: compared))),
        ]
        for (name, palette, scheme) in [("light", GoatColorPalette.light, ColorScheme.light), ("dark", .dark, .dark)] {
            for (shot, view) in shots {
                try Self.write(view.environment(\.goatPalette, palette).environment(\.colorScheme, scheme), scheme: scheme,
                               to: directory.appendingPathComponent("i3-\(shot)-\(name).png"))
            }
        }
        for model in [controlled, adding, empty] { model.teardown() }
        #else
        throw XCTSkip("Pictures need a simulator")
        #endif
    }

    #if canImport(UIKit)
    private static func write(_ view: some View, scheme: ColorScheme, to url: URL) throws {
        let controller = UIHostingController(rootView: view)
        let window = UIWindow(frame: CGRect(x: 0, y: 0, width: 393, height: 852))
        window.overrideUserInterfaceStyle = scheme == .dark ? .dark : .light
        window.rootViewController = controller
        window.makeKeyAndVisible()
        controller.view.layoutIfNeeded()
        RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.4))
        let image = UIGraphicsImageRenderer(bounds: window.bounds).image { window.layer.render(in: $0.cgContext) }
        try XCTUnwrap(image.pngData()).write(to: url)
        window.isHidden = true
    }
    #endif

    static var root: URL {
        URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
    }

    static func source(_ path: String) throws -> String {
        try String(contentsOf: root.appendingPathComponent("Sources/" + path), encoding: .utf8)
    }

    private static func terminal() async throws -> (TerminalViewModel, ResizeRecordingClient) {
        let client = ResizeRecordingClient()
        let model = TerminalViewModel(threadID: "thr-ios-scaffold", client: client, environmentID: "local", target: .new)
        await model.loadRoute()
        _ = try XCTUnwrap(model.activeSession)
        XCTAssertTrue(model.access.canOperate)
        return (model, client)
    }

    private static func browser() async throws -> (RemoteBrowserViewModel, PreviewRemoteBrowserService) {
        let service = PreviewRemoteBrowserService()
        let model = RemoteBrowserViewModel(service: service, threadId: "thread")
        await model.load()
        await waitUntilPolled("first frame") { model.frame != nil }
        return (model, service)
    }
}

private final class ResizeRecordingClient: GoatCoreClientForwarding, @unchecked Sendable {
    private let base = PreviewGoatCoreClient()
    private let lock = NSLock()
    private var recorded: [TerminalDimensions] = []
    var resizes: [TerminalDimensions] { lock.withLock { recorded } }

    func forwardingTarget(operation: String) async throws -> any GoatCoreClientProtocol { base }
    var readyForwardingTarget: (any GoatCoreClientProtocol)? { base }

    func resizeTerminal(sessionID: String, cols: Int, rows: Int) async throws -> TerminalSessionItem {
        lock.withLock { recorded.append(TerminalDimensions(cols: cols, rows: rows)) }
        return try await base.resizeTerminal(sessionID: sessionID, cols: cols, rows: rows)
    }
}

/// One text artifact that checks `expectedVersion` as the host does.
private final class EditableArtifactsClient: GoatArtifactsClientProtocol, @unchecked Sendable {
    struct Create { let kind: String, threadID: String?, requestKey: String }
    struct Update { let expectedVersion: Int, requestKey: String }

    private let lock = NSLock()
    private var texts = ["original"]
    private var createLog: [Create] = []
    private var updateLog: [Update] = []
    private var nextFailure: ArtifactsClientError?
    private var updateHook: (@Sendable () async -> Void)?

    /// Runs while a save is on its way.
    var duringUpdate: (@Sendable () async -> Void)? {
        get { lock.withLock { updateHook } }
        set { lock.withLock { updateHook = newValue } }
    }
    var creates: [Create] { lock.withLock { createLog } }
    var updates: [Update] { lock.withLock { updateLog } }
    var currentText: String { lock.withLock { texts[texts.count - 1] } }
    var failure: ArtifactsClientError? {
        get { lock.withLock { nextFailure } }
        set { lock.withLock { nextFailure = newValue } }
    }

    func saveElsewhere(_ text: String) { lock.withLock { texts.append(text) } }

    private func version(_ number: Int) -> ArtifactVersionRecord {
        ArtifactVersionRecord(artifactId: "art-1", version: number, versionId: "ver-\(number)", contentSha256: "sha-\(number)",
                              rawBytes: 1, pinned: false, change: "Edited", createdAt: Date(timeIntervalSince1970: 0))
    }

    private var record: ArtifactRecord {
        ArtifactRecord(artifactId: "art-1", title: "Plan", kind: "markdown", latestVersion: texts.count,
                       latestVersionId: "ver-\(texts.count)", updatedAt: Date(timeIntervalSince1970: 0), createdAt: Date(timeIntervalSince1970: 0))
    }

    func listArtifacts(machineID: String) async throws -> [ArtifactRecord] { lock.withLock { [record] } }
    func getArtifact(machineID: String, artifactID: String) async throws -> ArtifactDetail {
        lock.withLock { ArtifactDetail(artifact: record, versions: (1...texts.count).reversed().map(version)) }
    }
    func readArtifactText(machineID: String, artifactID: String, version number: Int) async throws -> ArtifactText {
        lock.withLock { ArtifactText(artifact: record, version: version(number), text: texts[number - 1]) }
    }
    func setArtifactPinned(machineID: String, artifactID: String, version: Int, pinned: Bool) async throws -> ArtifactDetail { throw ArtifactsClientError.unavailable }
    func renameArtifact(machineID: String, artifactID: String, title: String) async throws -> ArtifactDetail { throw ArtifactsClientError.unavailable }
    func setArtifactStarred(machineID: String, artifactID: String, starred: Bool) async throws -> ArtifactDetail { throw ArtifactsClientError.unavailable }
    func deleteArtifact(machineID: String, artifactID: String, expectedVersion: Int) async throws { throw ArtifactsClientError.unavailable }
    func restoreArtifact(machineID: String, artifactID: String, version: Int, expectedVersion: Int) async throws -> ArtifactWrite { throw ArtifactsClientError.unavailable }

    func createArtifact(machineID: String, title: String, kind: String, text: String, projectID: String?, threadID: String?, requestKey: String) async throws -> ArtifactWrite {
        try lock.withLock {
            createLog.append(Create(kind: kind, threadID: threadID, requestKey: requestKey))
            if let nextFailure { throw nextFailure }
            return ArtifactWrite(artifact: record, version: version(1))
        }
    }

    func updateArtifact(machineID: String, artifactID: String, expectedVersion: Int, text: String, requestKey: String) async throws -> ArtifactWrite {
        await duringUpdate?()
        return try lock.withLock {
            updateLog.append(Update(expectedVersion: expectedVersion, requestKey: requestKey))
            if let nextFailure { throw nextFailure }
            guard expectedVersion == texts.count else { throw ArtifactsClientError.versionConflict(message: "version_conflict") }
            texts.append(text)
            return ArtifactWrite(artifact: record, version: version(texts.count))
        }
    }
}
