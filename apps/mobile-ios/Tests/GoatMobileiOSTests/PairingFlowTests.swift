import XCTest
@testable import GoatMobileiOSCore

/// Add Environment state machine against RN ConnectionsNewRouteScreen.tsx.
@MainActor
final class PairingFlowTests: XCTestCase {
    private let penLink = "goat2://pair?pen=" + String(repeating: "B", count: 120)

    private func makeVM(
        route: AddEnvironmentRoute = AddEnvironmentRoute(),
        pen: SpyPenPairingService = SpyPenPairingService(),
        approval: @escaping @Sendable (String) -> PairingApprovalScan = { _ in .notApprovalQR },
        camera: SpyCameraAccess = SpyCameraAccess(),
        clipboard: SpyClipboard = SpyClipboard(),
        hubStore: SpyHubStore = SpyHubStore(),
        client: SpyPairingClient = SpyPairingClient(),
        offline: Bool = false
    ) async -> PairingViewModel {
        let vm = PairingViewModel(
            client: client,
            identity: .preview,
            route: route,
            services: PairingServices(
                pen: pen,
                approvalScan: approval,
                camera: camera,
                clipboard: clipboard,
                hubStore: hubStore,
                isNetworkOffline: { offline }
            )
        )
        await vm.load()
        return vm
    }

    // connectionsNewRouteHelpers.ts:54-82, connectHubIntent.ts:6-16.
    func testTitleFollowsIntent() async {
        let empty = await makeVM(client: SpyPairingClient(machines: []))
        XCTAssertEqual(empty.title, "Pair a computer")
        let one = await makeVM(client: SpyPairingClient(machines: [.fixture("hub")]))
        XCTAssertEqual(one.title, "Pair another computer", "Without an intent the current computer stays")
        XCTAssertFalse(one.scanHint.contains("removed from this phone"))
        let change = await makeVM(route: AddEnvironmentRoute(intent: .changeHub), client: SpyPairingClient(machines: [.fixture("hub")]))
        XCTAssertEqual(change.title, "Change machine")
        XCTAssertTrue(change.scanHint.hasSuffix("Your current machine is removed from this phone after the new one connects."))
        let another = await makeVM(route: AddEnvironmentRoute(intent: .addServer), client: SpyPairingClient(machines: [.fixture("hub")]))
        XCTAssertEqual(another.title, "Pair another computer")
        let route = await makeVM(route: AddEnvironmentRoute(routeFor: "hub"))
        XCTAssertEqual(route.title, "Add route")
        // A link always asks to add a machine, also when it brings the first one.
        let first = await makeVM(route: AddEnvironmentRoute(intent: .addServer), client: SpyPairingClient(machines: []))
        XCTAssertEqual(first.title, "Pair a computer")
        first.penView = .paired(machineNodeId: nil)
        first.pairedMachines = [.init(nodeId: "n", label: "Studio", environmentId: "e", relayCount: 1)]
        XCTAssertEqual(first.title, "Pair a computer", "Also while the face celebrates")
        first.noteFirstConnection()
        XCTAssertEqual(first.title, "Pair another computer", "The page was left and opened again")
    }

    // ConnectionsNewRouteScreen.tsx:160-162,815-834 and PairingManualSection.tsx:97.
    func testAdvancedCollapsedByDefaultAndHeaderActionOnlyWhenExpanded() async {
        let vm = await makeVM()
        XCTAssertFalse(vm.advancedExpanded)
        XCTAssertFalse(vm.showsHeaderSubmit)
        vm.toggleAdvanced()
        XCTAssertTrue(vm.showsHeaderSubmit)
        XCTAssertTrue(vm.headerSubmitDisabled, "empty fields cannot submit")
        let routed = await makeVM(route: AddEnvironmentRoute(routeFor: "m1"))
        XCTAssertTrue(routed.advancedExpanded)
    }

    // ConnectionsNewRouteScreen.tsx:665-683, PairingScanCard.tsx camera states.
    func testCameraIsNeverRequestedOnAppearAndDeniedShowsSettingsAlert() async {
        let camera = SpyCameraAccess(status: .undetermined, grantOnRequest: false, canAskAgainAfter: false)
        let vm = await makeVM(camera: camera)
        XCTAssertEqual(camera.requestCount, 0, "camera permission is requested only on tap")
        XCTAssertFalse(vm.isCameraActive)
        await vm.scanPressed()
        XCTAssertEqual(camera.requestCount, 1)
        XCTAssertTrue(vm.showsCameraAccessAlert)
        XCTAssertEqual(PairingCopy.cameraAlertTitle, "Camera access needed")
        XCTAssertEqual(vm.cameraPermission, .denied)
    }

    func testGrantedCameraOpensLiveScannerAndCancelScanParksIt() async {
        let camera = SpyCameraAccess(status: .granted)
        let vm = await makeVM(camera: camera)
        XCTAssertTrue(vm.isCameraActive, "a granted camera opens the live scanner first")
        vm.cancelScan()
        XCTAssertFalse(vm.isCameraActive)
        await vm.scanPressed()
        XCTAssertTrue(vm.isCameraActive)
    }

    // ConnectionsNewRouteScreen.tsx:554-566,992-996: approval QR opens 12C's sheet and parks the camera.
    func testApprovalScanOpensApprovalSheetAndNeverPairs() async {
        let pen = SpyPenPairingService()
        var opened: [String] = []
        let vm = await makeVM(pen: pen, approval: { _ in .approval }, camera: SpyCameraAccess(status: .granted))
        vm.onApprovalQR = { opened.append($0) }
        await vm.handleScan("approval-payload")
        XCTAssertEqual(opened, ["approval-payload"])
        XCTAssertTrue(vm.approvalSheetOpen)
        XCTAssertFalse(vm.isCameraActive)
        XCTAssertEqual(pen.pairCalls, [])
        vm.approvalSheetClosed()
        XCTAssertFalse(vm.approvalSheetOpen)
        XCTAssertFalse(vm.isCameraActive, "late camera frames stay parked until the next scan")
    }

    // pairingErrorCopy.ts:33-38: expired and invalid approval QRs show fixed copy and never open the sheet.
    func testExpiredAndInvalidApprovalShowCopyAndNeverOpenSheet() async {
        let cases: [(PairingApprovalScan, String)] = [
            (.expired(.mesh), "This device approval QR code expired. Refresh the QR code on the new computer and scan again."),
            (.expired(.web), "This temporary web login QR code expired. Request a new QR code in the browser and scan again."),
            (.invalid, "This approval QR code is invalid or was rejected for security reasons. Show a fresh QR code and scan again."),
        ]
        for (outcome, copy) in cases {
            let pen = SpyPenPairingService()
            var opened = 0
            let vm = await makeVM(pen: pen, approval: { _ in outcome })
            vm.onApprovalQR = { _ in opened += 1 }
            await vm.handleScan("approval-like")
            XCTAssertEqual(opened, 0)
            XCTAssertFalse(vm.approvalSheetOpen)
            XCTAssertEqual(vm.penError, copy)
            XCTAssertEqual(pen.pairCalls, [])
        }
    }

    func testNotApprovalContinuesToPenPairing() async {
        let pen = SpyPenPairingService(script: [.dialling(replacing: false), .code("482913")], final: nil, hold: true)
        let vm = await makeVM(pen: pen, approval: { _ in .notApprovalQR })
        await vm.handleScan(penLink)
        await pen.waitUntilHolding()
        XCTAssertEqual(pen.pairCalls, [penLink])
        XCTAssertEqual(vm.penView, .code("482913"))
        XCTAssertEqual(vm.lastPairingCode, "482913")
    }

    // PairingViewCard.tsx:214-296: the phone compares locally; it never approves or resumes.
    func testSixDigitCheckIsLocalAndMismatchOffersCancelPairing() async {
        let pen = SpyPenPairingService(script: [.code("482913")], final: nil, hold: true)
        let vm = await makeVM(pen: pen)
        await vm.handleScan(penLink)
        await pen.waitUntilHolding()
        vm.setCodeVerification("48a29")
        XCTAssertEqual(vm.codeVerificationInput, "4829")
        XCTAssertEqual(vm.codeCheck, .incomplete)
        vm.setCodeVerification("4829131")
        XCTAssertEqual(vm.codeVerificationInput, "482913")
        XCTAssertEqual(vm.codeCheck, .match)
        vm.setCodeVerification("482914")
        XCTAssertEqual(vm.codeCheck, .mismatch)
        XCTAssertEqual(pen.pairCalls.count, 1)
        XCTAssertEqual(pen.resumeCalls, [])
        vm.penCancel()
        await pen.waitForCancel()
        XCTAssertEqual(pen.cancelCalls, [true], "cancel discards the attempt")
        XCTAssertNil(vm.penView)
        XCTAssertNil(vm.lastPairingCode)
    }

    func testChannelMismatchNeverDials() async {
        let pen = SpyPenPairingService()
        let vm = await makeVM(pen: pen)
        await vm.handleScan("goat2-dev://pair?pen=" + String(repeating: "C", count: 120))
        XCTAssertEqual(pen.pairCalls, [])
        XCTAssertEqual(vm.penError, "This pairing code is for GOAT 2 Dev, not GOAT 2. Open GOAT 2 on your computer, or scan with GOAT 2 Dev on this phone.")
    }

    // Security review: approval shapes never dial or hub-pair while 12C's classifier is not wired.
    func testApprovalShapedInputNeverDialsOrPairsThroughAnyField() async {
        let pen = SpyPenPairingService()
        let client = SpyPairingClient()
        let vm = await makeVM(pen: pen, client: client)
        await vm.handleScan("goat2-approve:mesh/v1?x=\(penLink)")
        XCTAssertEqual(vm.penError, PairingCopy.approvalInvalid)
        await vm.handleScan("goat2-approve:web/v1?u=https://hub.example.com/#token=abc")
        vm.penLinkChanged("goat2-approve:mesh/v1?x=\(penLink)")
        await vm.submitPenLink()
        XCTAssertEqual(vm.penError, PairingCopy.approvalInvalid)
        await vm.activePenTask?.value
        XCTAssertEqual(pen.pairCalls, [])
        XCTAssertEqual(client.pairCalls, [])
    }

    // ConnectionsNewRouteScreen.tsx:372-384: the Pen link field and Pair with link refuse another channel too.
    func testChannelMismatchFromThePenLinkFieldNeverDials() async {
        let devLink = "goat2-dev://pair?pen=" + String(repeating: "D", count: 120)
        let pen = SpyPenPairingService()
        let vm = await makeVM(pen: pen)
        vm.penLinkChanged(devLink)
        await vm.submitPenLink()
        XCTAssertEqual(vm.penError, PairingCopy.channelMismatch(PenChannelMismatch(expectedChannel: .release, scannedChannel: .dev, scannedScheme: "goat2-dev")))
        vm.penLinkChanged("x")
        vm.penLinkChanged(devLink)
        await vm.submitPenLink()
        await vm.activePenTask?.value
        XCTAssertEqual(pen.pairCalls, [])
    }

    func testANewerHubRemovalPromptEndsTheOlderOneAsKeep() async {
        let vm = await makeVM()
        let first = Task { await vm.askHubRemoval(HubRemovalPrompt(label: "a", notice: "n")) }
        while vm.hubRemovalPrompt == nil { await Task.yield() }
        let second = Task { await vm.askHubRemoval(HubRemovalPrompt(label: "b", notice: "n")) }
        while vm.hubRemovalPrompt?.label != "b" { await Task.yield() }
        let firstAnswer = await first.value
        XCTAssertFalse(firstAnswer)
        vm.answerHubRemoval(remove: true)
        let secondAnswer = await second.value
        XCTAssertTrue(secondAnswer)
    }

    func testPenLinkNeverUsesHubPairing() async {
        let client = SpyPairingClient()
        let pen = SpyPenPairingService(script: [], final: .paired(machineNodeId: "n1"))
        let vm = await makeVM(pen: pen, client: client)
        await vm.handleScan(penLink)
        await vm.activePenTask?.value
        XCTAssertEqual(client.pairCalls, [])
        XCTAssertEqual(vm.penView, .paired(machineNodeId: "n1"))
        XCTAssertEqual(vm.identityState, .completed)
    }

    func testRefusedAndFailureThenScanAgainReturnsToScanner() async {
        let pen = SpyPenPairingService(script: [], final: .refused(reason: "mismatch"))
        let vm = await makeVM(pen: pen, camera: SpyCameraAccess(status: .granted))
        await vm.handleScan(penLink)
        await vm.activePenTask?.value
        XCTAssertEqual(vm.penView, .refused(reason: "mismatch"))
        XCTAssertFalse(vm.isCameraActive)
        vm.penScanAgain()
        XCTAssertNil(vm.penView)
        XCTAssertTrue(vm.isCameraActive)

        let failing = SpyPenPairingService(error: .busy)
        let vm2 = await makeVM(pen: failing)
        await vm2.handleScan(penLink)
        await vm2.activePenTask?.value
        XCTAssertNil(vm2.penView)
        XCTAssertEqual(vm2.penError, "Another pairing attempt is already in progress. Try again in a moment.")
    }

    func testUnattachedServiceFailsClosed() async {
        let vm = PairingViewModel(client: SpyPairingClient(), identity: .preview)
        await vm.load()
        await vm.handleScan(penLink)
        await vm.activePenTask?.value
        XCTAssertNil(vm.penView)
        XCTAssertNotNil(vm.penError)
        XCTAssertNotEqual(vm.identityState, .completed)
    }

    func testTeardownCancelsActiveAttemptAndStaleResultsNeverApply() async {
        let pen = SpyPenPairingService(script: [.dialling(replacing: false)], final: .paired(machineNodeId: "late"), hold: true)
        let vm = await makeVM(pen: pen)
        await vm.handleScan(penLink)
        await pen.waitUntilHolding()
        vm.teardown()
        await pen.waitForCancel()
        pen.release()
        await vm.activePenTask?.value
        XCTAssertEqual(pen.cancelCalls, [true])
        XCTAssertNotEqual(vm.penView, .paired(machineNodeId: "late"))
    }

    // ConnectionsNewRouteScreen.tsx:596-622.
    func testPasteDeniedOpensAdvancedWithCopy() async {
        let vm = await makeVM(clipboard: SpyClipboard(result: .notPasted))
        await vm.pastePairingLink()
        XCTAssertTrue(vm.advancedExpanded)
        XCTAssertEqual(vm.penError, "GOAT could not read a link from the clipboard. If iOS asks, choose Allow Paste, or paste the link under Advanced.")
        let sas = await makeVM(clipboard: SpyClipboard(result: .text("123 456")))
        await sas.pastePairingLink()
        XCTAssertEqual(sas.penError, PairingCopy.rejectedInput(.sasCode("123456")))
    }

    // penHubPairing.ts:48-63, connectHubIntent.ts:49-78, confirmHubRemoval.ts:12-28.
    func testChangeMachineRemovesOldHubAfterConfirmOnlyWithDependents() async throws {
        let change = AddEnvironmentRoute(intent: .changeHub)
        let hubStore = SpyHubStore(storedHubId: "old", dependents: ["laptop"])
        let client = SpyPairingClient(machines: [.fixture("old")], pairedID: "new")
        let vm = await makeVM(route: change, hubStore: hubStore, client: client)
        XCTAssertEqual(vm.title, "Change machine")
        let task = Task { try await vm.completeHubPairing(pairedEnvironmentId: "new", isCurrent: { true }) }
        while vm.hubRemovalPrompt == nil { await Task.yield() }
        XCTAssertEqual(vm.hubRemovalPrompt?.title, "Remove old?")
        XCTAssertEqual(vm.hubRemovalPrompt?.keepTitle, "Keep old")
        vm.answerHubRemoval(remove: false)
        let kept = try await task.value
        XCTAssertTrue(kept)
        XCTAssertEqual(client.removeCalls, [], "Keep leaves the old hub saved")
        XCTAssertEqual(hubStore.remembered, ["new"])

        let silentStore = SpyHubStore(storedHubId: "old", dependents: [])
        let silentClient = SpyPairingClient(machines: [.fixture("old")], pairedID: "new")
        let silent = await makeVM(route: change, hubStore: silentStore, client: silentClient)
        _ = try await silent.completeHubPairing(pairedEnvironmentId: "new", isCurrent: { true })
        XCTAssertEqual(silentClient.removeCalls, ["old"], "no dependents removes without asking")

        let failingClient = SpyPairingClient(machines: [.fixture("old")], pairedID: "new", removeError: .rpcFailure(message: "x"))
        let failing = await makeVM(route: change, hubStore: SpyHubStore(storedHubId: "old", dependents: []), client: failingClient)
        _ = try await failing.completeHubPairing(pairedEnvironmentId: "new", isCurrent: { true })
        XCTAssertEqual(failing.completionError, "Connected to the new hub, but couldn't remove old. Remove it from Environments.")
    }

    /// A page opened without an intent adds a computer. It used to remove the saved one, and without dependents it did not even ask.
    func testAPageWithoutAnIntentKeepsTheSavedComputer() async throws {
        let client = SpyPairingClient(machines: [.fixture("old")], pairedID: "new")
        let vm = await makeVM(hubStore: SpyHubStore(storedHubId: "old", dependents: []), client: client)
        let finished = try await vm.completeHubPairing(pairedEnvironmentId: "new", isCurrent: { true })
        XCTAssertTrue(finished)
        XCTAssertNil(vm.hubRemovalPrompt)
        XCTAssertEqual(client.removeCalls, [])
    }

    func testHubIntentNeverRemoves() async {
        let client = SpyPairingClient(machines: [], pairedID: "new")
        let vm = await makeVM(route: AddEnvironmentRoute(intent: .hub), client: client)
        await vm.handleScan("https://hub.example.com/#token=abc")
        XCTAssertEqual(client.removeCalls, [])
    }

    /// The card shows Cancel from the moment the page opens.
    func testALinkCancelledBeforeItWasReadStaysCancelled() async {
        for whileReading in [false, true] {
            for unreadable in [false, true] {
                let pen = SpyPenPairingService(inviteError: unreadable), hubStore = SpyHubStore()
                let vm = PairingViewModel(
                    client: SpyPairingClient(), identity: .preview, route: AddEnvironmentRoute(penDeepLink: penLink),
                    services: PairingServices(
                        pen: pen, approvalScan: PairingApprovalScan.notWired, camera: SpyCameraAccess(), clipboard: SpyClipboard(),
                        hubStore: hubStore, isNetworkOffline: { false }
                    )
                )
                let cancel = { [unowned vm] in
                    XCTAssertEqual(vm.incomingLink, .loading)
                    vm.cancelIncomingLink()
                }
                if whileReading { pen.onInspect = cancel } else { hubStore.onAsk = cancel }
                await vm.load()
                XCTAssertNil(vm.incomingLink, "While reading: \(whileReading), unreadable: \(unreadable)")
                XCTAssertNil(vm.incomingLinkProblem)
            }
        }
    }

    // IncomingPenLinkCard.tsx:9-55.
    func testIncomingPenLinkNeedsConfirmAndInvalidNeverPairs() async {
        let pen = SpyPenPairingService(script: [], final: .paired(machineNodeId: "n"), inviteLabel: "192.168.1.4:47021")
        let vm = await makeVM(route: AddEnvironmentRoute(penDeepLink: penLink), pen: pen)
        XCTAssertEqual(vm.incomingLink, .ready(machine: "192.168.1.4:47021"))
        XCTAssertEqual(pen.pairCalls, [])
        vm.confirmIncomingLink()
        await vm.activePenTask?.value
        XCTAssertEqual(pen.pairCalls, [penLink])
        XCTAssertNil(vm.incomingLink)

        let bad = SpyPenPairingService(inviteError: true)
        let vm2 = await makeVM(route: AddEnvironmentRoute(penDeepLink: penLink), pen: bad)
        XCTAssertEqual(vm2.incomingLink, .invalid)
        vm2.confirmIncomingLink()
        XCTAssertEqual(bad.pairCalls, [])
    }
}
