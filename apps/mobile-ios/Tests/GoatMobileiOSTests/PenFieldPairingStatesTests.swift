import XCTest
@testable import GoatMobileiOSCore

/// Live run on trunk 4ff485d2bdd8: a Pen link pasted into Advanced > Pen link, with a machine already paired, started a
/// live attempt and the page stayed plain for the whole wait. The attempt's states are in the model; the page never
/// brought the card at its top into view. RN starts the attempt on the edit (`handlePenLinkChange`,
/// ConnectionsNewRouteScreen.tsx:649-657) and `startPenPairing` reveals the card (`revealPairingCardAtTop`, :336-350,
/// :381, :387, :407), as every rejected input does (:573, :592) and a failed clipboard read (:613).
@MainActor
final class PenFieldPairingStatesTests: XCTestCase {
    /// A live Pen bridge that holds the attempt open until released, and sends the 6-digit code when told. Like
    /// `LiveGoatCoreClient` since #6748, a cancel closes the open handle and ends the held attempt; `wire` records
    /// each open and close in order.
    final class HeldLive: PenPairingLiveClient, @unchecked Sendable {
        private let lock = NSLock()
        private var gate: CheckedContinuation<Void, any Error>?
        private var sendCode: (@Sendable (String) -> Void)?
        private var openLink: String?
        private var log: [String] = []
        private var cancels = 0

        func pairPenLink(
            _ link: String,
            isCurrent: (@Sendable () -> Bool)?,
            onVerificationCode: @escaping @Sendable (String) -> Void
        ) async throws -> MachineSummary {
            // Like LiveGoatCoreClient.beginPairingAttempt: a superseded attempt never opens a handle.
            guard isCurrent?() ?? true else { throw CancellationError() }
            try await withCheckedThrowingContinuation { continuation in
                lock.withLock {
                    gate = continuation
                    sendCode = onVerificationCode
                    openLink = link
                    log.append("open " + link.suffix(1))
                }
            }
            return MachineSummary(id: "held", name: "Held", transportLabel: "Pen", status: .online, activeThreadCount: 0)
        }

        func cancelActivePenPairing() {
            let continuation = lock.withLock { () -> CheckedContinuation<Void, any Error>? in
                cancels += 1
                guard let open = openLink else { return nil }
                log.append("close " + open.suffix(1))
                openLink = nil
                defer { gate = nil }
                return gate
            }
            continuation?.resume(throwing: CancellationError())
        }

        var holding: Bool { lock.withLock { gate != nil } }
        var wire: [String] { lock.withLock { log } }
        /// Every `cancelActivePenPairing` call, including ones that found no open handle.
        var cancelCalls: Int { lock.withLock { cancels } }

        func code(_ code: String) {
            lock.withLock { sendCode }?(code)
        }

        func release() {
            let continuation = lock.withLock { () -> CheckedContinuation<Void, any Error>? in
                openLink = nil
                defer { gate = nil }
                return gate
            }
            continuation?.resume()
        }
    }

    private let link = "goat2://pair?pen=" + String(repeating: "B", count: 120)

    private func model(
        live: HeldLive = HeldLive(), clipboard: PairingClipboardResult = .text("")
    ) async -> PairingViewModel {
        let client = PreviewGoatCoreClient()
        let model = PairingViewModel(
            client: GoatCorePairingClient(client), identity: .preview, route: AddEnvironmentRoute(),
            services: PairingServices(
                pen: GoatCorePenPairingService(client: client, live: live, previewSettle: .seconds(5)),
                approvalScan: { _ in .notApprovalQR }, camera: SpyCameraAccess(), clipboard: SpyClipboard(result: clipboard),
                hubStore: SpyHubStore(), isNetworkOffline: { false }
            )
        )
        await model.load()
        return model
    }

    private func settle(_ done: () -> Bool) async {
        for _ in 0..<200 where !done() { await Task.yield() }
    }

    func testALinkPastedIntoThePenFieldShowsWaitingThenTheCodeOnALiveHost() async throws {
        let live = HeldLive()
        let model = await model(live: live)
        XCTAssertFalse(model.pairedMachines.isEmpty, "the run had a machine paired already")
        model.enterManual()
        let beforePaste = model.scrollRequest

        model.penLinkChanged(link)
        await settle { live.holding }
        XCTAssertTrue(live.holding, "the live attempt is open")
        XCTAssertEqual(model.displayedPenView, .requesting, "Sending pairing request… while the host waits")
        XCTAssertNotEqual(model.scrollRequest, beforePaste)
        XCTAssertEqual(model.scrollRequest?.target, .pairingCard, "the page scrolls up to the card the attempt fills")

        live.code("482913")
        await settle { model.displayedPenView == .code("482913") }
        XCTAssertEqual(model.displayedPenView, .code("482913"), "the 6-digit code to compare on GOAT Desktop")
        XCTAssertEqual(model.lastPairingCode, "482913")

        live.release()
        await model.activePenTask?.value
        XCTAssertEqual(model.displayedPenView, .paired(machineNodeId: "held"))
    }

    func testEveryRNRevealPathScrollsToTheCard() async throws {
        let model = await model(clipboard: .notPasted)

        await model.pastePairingLink()
        XCTAssertTrue(model.advancedExpanded, "a failed read opens Advanced (:612)")
        XCTAssertEqual(model.scrollRequest?.target, .pairingCard, "and still shows the card with the error (:613)")
        var last = model.scrollRequest

        model.penLinkChanged("goat2-dev://pair?pen=" + String(repeating: "C", count: 120))
        await model.submitPenLink()
        XCTAssertNotNil(model.penError, "another channel's link is refused")
        XCTAssertNotEqual(model.scrollRequest, last, "a channel mismatch from the Pen field reveals the card (:573)")
        XCTAssertEqual(model.scrollRequest?.target, .pairingCard)
        last = model.scrollRequest

        model.penLinkChanged("not a pairing link")
        await model.submitPenLink()
        XCTAssertNotEqual(model.scrollRequest, last, "a rejected input reveals the card (:592)")
        XCTAssertEqual(model.scrollRequest?.target, .pairingCard)
    }

    func testTheSameLinkAgainRevealsTheRunningAttempt() async throws {
        let live = HeldLive()
        let model = await model(live: live)
        model.penLinkChanged(link)
        await settle { live.holding }
        let first = model.scrollRequest
        model.penLinkChanged(link + " ")
        XCTAssertNotEqual(model.scrollRequest, first, "a held invite reveals the card again (:385-388)")
        XCTAssertEqual(model.scrollRequest?.target, .pairingCard)
        live.release()
        await model.activePenTask?.value
    }

    func testEnterManualScrollsDownAndTheAdvancedToggleDoesNotScroll() async throws {
        let model = await model()
        model.toggleAdvanced()
        XCTAssertTrue(model.advancedExpanded)
        XCTAssertNil(model.scrollRequest, "RN's Advanced header only toggles (PairingManualSection onToggleExpanded, :971)")
        model.toggleAdvanced()
        model.enterManual()
        XCTAssertTrue(model.advancedExpanded)
        XCTAssertEqual(model.scrollRequest?.target, .manualInput, "Enter link manually scrolls to the fields (:926-929)")
    }

    /// Simulator walk of #6755: after Pair with link refused a link, the page scrolled up with no error card. Dismissing
    /// the keyboard makes the text field write its unchanged text back; RN's onChangeText fires only on a real change
    /// (handlePenLinkChange, ConnectionsNewRouteScreen.tsx:649-657), so the error stays until the text changes.
    func testTheSameTextWrittenBackKeepsTheRefusal() async throws {
        let model = await model()
        model.penLinkChanged("not a pairing link")
        await model.submitPenLink()
        let refusal = try XCTUnwrap(model.penError)
        model.penLinkChanged("not a pairing link")
        XCTAssertEqual(model.penError, refusal, "an unchanged value is not an edit")
        model.penLinkChanged("not a pairing link!")
        XCTAssertNil(model.penError, "a real edit clears it (:653)")
    }

    /// The same holds for Address and Code: their change handlers clear the attempt (RN handleHostChange and
    /// handleCodeChange, ConnectionsNewRouteScreen.tsx:624-647), so a write-back of unchanged text must not.
    func testTheSameAddressOrCodeWrittenBackKeepsTheRefusal() async throws {
        let model = await model()
        model.hostChanged("goat2-approve:not-a-real-request")
        await model.submitHub()
        let refusal = try XCTUnwrap(model.pairingConnectionError)
        model.hostChanged(model.hostInput)
        XCTAssertEqual(model.pairingConnectionError, refusal, "an unchanged address is not an edit")
        model.codeChanged(model.codeInput)
        XCTAssertEqual(model.pairingConnectionError, refusal, "an unchanged code is not an edit")
        model.codeChanged("123456")
        XCTAssertNil(model.pairingConnectionError, "a real edit clears it (:644-647)")
    }
}
