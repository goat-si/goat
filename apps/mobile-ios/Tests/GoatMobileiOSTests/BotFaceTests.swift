import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// The 3D bot face: who may move, what a face says, and what it is painted with.
@MainActor
final class BotFaceTests: XCTestCase {
    private let row = UUID(), header = UUID(), sheet = UUID()

    // MARK: - One moving face per screen

    func testTheFaceOfASheetMovesAndTheOnesBehindItStop() {
        let arbiter = BotFaceMotionArbiter()
        arbiter.claim(.init(state: .working, place: .list, since: Date()), for: row)
        arbiter.claim(.init(state: .idle, place: .sheet), for: sheet)
        XCTAssertEqual(arbiter.owner, sheet)
        arbiter.claim(nil, for: sheet)
        XCTAssertEqual(arbiter.owner, row)
    }

    func testAFailedFaceMovesOnlyWhenNothingElseAsks() {
        let arbiter = BotFaceMotionArbiter()
        arbiter.claim(.init(state: .failed, place: .list), for: row)
        XCTAssertEqual(arbiter.owner, row, "It has its one head shake")
        arbiter.claim(.init(state: .waiting, place: .list), for: header)
        XCTAssertEqual(arbiter.owner, header)
    }

    func testAFailedFaceLeavesTheScreenToFacesAtRestAfterItsShake() {
        let arbiter = BotFaceMotionArbiter(), failed = BotFaceMotionRequest(state: .failed, place: .hero)
        arbiter.claim(.init(state: .idle, place: .list), for: header)
        arbiter.claim(failed.claim(showing: .failed), for: row)
        XCTAssertEqual(arbiter.owner, row)
        arbiter.claim(failed.claim(showing: .failed, hasShaken: true), for: row)
        XCTAssertEqual(arbiter.owner, header)
        arbiter.claim(nil, for: header)
        XCTAssertNil(arbiter.owner, "It does not shake again")
        arbiter.touch(row, isDown: true)
        XCTAssertEqual(arbiter.owner, row, "A finger still moves it")
    }

    func testATouchedFaceHasTheScreenUntilAWhileAfterTheLastInput() async throws {
        let arbiter = BotFaceMotionArbiter(touchHold: .milliseconds(300))
        arbiter.claim(.init(state: .idle, place: .hero), for: header)
        arbiter.claim(.init(state: .working, place: .hero), for: row)
        arbiter.touch(header, isDown: true)
        XCTAssertEqual(arbiter.owner, header)
        // discipline-allow: test-fixed-sleep longer than the hold, to see that it does not run while the finger is down
        try await Task.sleep(for: .milliseconds(500))
        XCTAssertEqual(arbiter.owner, header, "A finger that rests on it still holds it")
        arbiter.touch(header, isDown: false)
        XCTAssertEqual(arbiter.owner, header)
        await waitUntilPolled("the face gives the screen back") { arbiter.owner == self.row }
    }

    func testATouchedFaceThatLeavesGivesTheScreenBackAtOnce() {
        let arbiter = BotFaceMotionArbiter()
        arbiter.claim(.init(state: .idle, place: .hero), for: header)
        arbiter.claim(.init(state: .working, place: .list), for: row)
        arbiter.touch(header, isDown: false)
        arbiter.claim(nil, for: header)
        XCTAssertEqual(arbiter.owner, row)
        arbiter.touch(header, isDown: true)
        XCTAssertEqual(arbiter.owner, row, "A face that may not move cannot be started by a touch")
    }

    func testNewFactsAreNotANewClaim() {
        let request = BotFaceMotionRequest(state: .idle, place: .list, facts: BotFaceFacts(conversation: .init()))
        var later = request
        later.facts?.conversation?.messageAt = 1
        XCTAssertNotEqual(request, later)
        XCTAssertEqual(request.claim(showing: .idle), later.claim(showing: .idle))
    }

    // MARK: - What a thread card says

    private func conversation(_ card: [String: Any]) -> BotFaceFacts.Conversation {
        BotFaceFacts.Conversation(card: card, createdAt: 1, userMessageAt: 5, completedAt: card["done"] as? Int64, updatedAt: 9)
    }

    func testACardThatNeedsThePersonAsks() {
        let card = conversation(["status": "needs_you", "needsYou": ["kind": "approval"]])
        XCTAssertTrue(card.isAsking)
        XCTAssertEqual(card.runStatus, "waiting")
        XCTAssertNil(card.completedAt)
    }

    func testARunThatCouldNotStartFailedAndDoesNotAsk() {
        var card: [String: Any] = [
            "status": "needs_you", "latestRunOutcome": "failed",
            "needsYou": ["kind": "resend", "summary": "The engine could not start. Retry or drop?"],
        ]
        XCTAssertTrue(conversation(card).hasFailed)
        XCTAssertFalse(conversation(card).isAsking)
        card["needsYou"] = ["kind": "resend", "summary": "Send again?"]
        XCTAssertFalse(conversation(card).hasFailed, "An unconfirmed message is a question")
        XCTAssertTrue(conversation(card).isAsking)
    }

    func testAnIdleCardWithAnAnswerIsDone() {
        XCTAssertEqual(conversation(["status": "idle", "latestAnswerExcerpt": "Done", "done": Int64(7)]).completedAt, 7)
        XCTAssertEqual(conversation(["status": "idle", "latestAnswerExcerpt": "Done"]).completedAt, 9)
        let fresh = conversation(["status": "idle", "latestAnswerExcerpt": ""])
        XCTAssertEqual(fresh.status, "idle")
        XCTAssertNil(fresh.completedAt)
        XCTAssertEqual(conversation(["status": "queued"]).queuedAt, 5)
    }

    func testWorkersCountAsTheyDoOnTheWeb() {
        let ended = [
            conversation(["status": "failed", "done": Int64(3)]),
            conversation(["status": "idle", "latestAnswerExcerpt": "Done", "latestRunOutcome": "completed", "done": Int64(4)]),
            conversation(["status": "idle", "latestAnswerExcerpt": ""]),
        ]
        XCTAssertNil(BotFaceFacts.Work([]))
        XCTAssertEqual(BotFaceFacts.Work(ended)?.ended, .init(didFail: false, at: 4))
        let going = BotFaceFacts.Work(ended + [conversation(["status": "running"])])
        XCTAssertEqual(going?.isActive, true)
        XCTAssertNil(going?.ended, "What ended does not matter while a worker goes on")
    }

    func testABotSaysWhatItsCardSays() throws {
        func request(_ activity: BotActivityState, needsYou: Bool = false, facts: BotFaceFacts? = nil) -> BotFaceMotionRequest? {
            let bot = BotRosterItem(
                id: "b", name: "B", roleSummary: "", machineID: "m", activityState: activity, needsYou: needsYou, unreadCount: 0,
                activeThreadID: nil, faceFacts: facts
            )
            return .init(bot, status: .resolve(bot, isMain: false, now: Date(), machineNamesByID: [:]))
        }
        var failed = BotFaceFacts.Conversation()
        failed.status = "failed"
        XCTAssertNil(request(.offline))
        XCTAssertEqual(request(.offline, facts: .init(isConnecting: true))?.state, .connecting)
        XCTAssertEqual(request(.needsAttention, needsYou: true)?.state, .waiting)
        XCTAssertEqual(request(.needsAttention, needsYou: true, facts: .init(conversation: failed))?.state, .idle, "The facts say it failed")
    }

    // MARK: - Colours

    func testGoatKeepsItsOwnColoursUntilThePersonPicksOne() {
        for neutral in [nil, "", "zinc", "#0169CC", "#18181B", "nonsense"] { XCTAssertNil(BotFacePaint.goatColor(neutral), neutral ?? "nil") }
        XCTAssertEqual(BotFacePaint.goatColor("ember"), "#E9782F")
        XCTAssertEqual(BotFacePaint.goatColor("#123456"), "#123456")
    }

    func testSmallFacesAreFlatAndOnlyLargeOnesStandOnTheGround() {
        func paint(_ size: CGFloat) -> BotFacePaint { .paint(.goat(), size: size, isDark: false) }
        XCTAssertNil(paint(20).dome)
        XCTAssertNil(paint(20).sheen)
        XCTAssertNotNil(paint(21).dome)
        XCTAssertNil(paint(55).ground)
        XCTAssertNotNil(paint(56).ground)
        let dome = paint(56).dome
        XCTAssertEqual(dome?.centre.x ?? 0, 9.75, accuracy: 0.1, "The light sits where the contract puts it")
        XCTAssertEqual(dome?.centre.y ?? 0, 8.55, accuracy: 0.1)
        XCTAssertEqual(dome?.radii.width ?? 0, 12.7, accuracy: 0.15)
        XCTAssertEqual(dome?.radii.height ?? 0, 11.2, accuracy: 0.15)
    }

    #if canImport(AppKit)
    /// The shape buttons of a new bot and every row with a face depend on it.
    func testAButtonWorksWhereItsStillFaceIs() throws {
        var clicks = 0
        let window = NSWindow(contentRect: NSRect(x: -4000, y: -4000, width: 100, height: 100), styleMask: [.borderless], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.contentView = NSHostingView(rootView: Button { clicks += 1 } label: {
            BotDrawnFace(drawing: .preset(BotFacePresets.shapes[13], colorHex: "#3E9DA0"), size: 40)
        }.buttonStyle(.plain).frame(width: 100, height: 100))
        window.orderBack(nil)
        defer { window.close() }
        for point in [NSPoint(x: 50, y: 50), NSPoint(x: 33, y: 67)] {
            for type in [NSEvent.EventType.leftMouseDown, .leftMouseUp] {
                window.sendEvent(try XCTUnwrap(NSEvent.mouseEvent(
                    with: type, location: point, modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime,
                    windowNumber: window.windowNumber, context: nil, eventNumber: 0, clickCount: 1, pressure: 1
                )))
            }
        }
        XCTAssertEqual(clicks, 2)
    }
    #endif

    // MARK: - The first connection screen

    private func pairing(camera: Bool = true) -> PairingViewModel {
        PairingViewModel(
            client: SpyPairingClient(), identity: .from(infoDictionary: nil, bundleIdentifier: nil), route: .init(intent: .hub),
            services: PairingServices(
                pen: UnattachedPenPairingService(), approvalScan: PairingApprovalScan.notWired, camera: SpyCameraAccess(isCameraAvailable: camera),
                clipboard: SpyClipboard(), hubStore: SpyHubStore(), isNetworkOffline: { false }
            )
        )
    }

    func testTheFaceGreetsOnlyAPhoneWithoutComputersAndStaysForTheFirstOne() async {
        let model = pairing()
        XCTAssertFalse(model.isFirstConnection, "Not known yet")
        await model.load()
        XCTAssertTrue(model.isFirstConnection)
        model.pairedMachines = [.init(nodeId: "n", label: "Studio", environmentId: "e", relayCount: 1)]
        XCTAssertTrue(model.isFirstConnection, "It celebrates the first computer")
        model.noteFirstConnection()
        XCTAssertFalse(model.isFirstConnection, "The page opened again looks as it always did")
    }

    /// iOS can take many seconds to answer after a restart.
    func testPairingDoesNotWaitForTheNotificationPermission() async {
        let model = PairingViewModel(
            client: SpyPairingClient(), identity: .from(infoDictionary: nil, bundleIdentifier: nil), route: .init(intent: .hub),
            services: PairingServices(
                pen: UnattachedPenPairingService(), approvalScan: PairingApprovalScan.notWired, camera: SpyCameraAccess(isCameraAvailable: true),
                clipboard: SpyClipboard(), hubStore: SpyHubStore(), isNetworkOffline: { false }, notifications: SilentNotifications()
            )
        )
        let load = Task { await model.load() }
        await waitUntilPolled("the buttons work") { model.pairingReady && model.isFirstConnection }
        load.cancel()
    }

    func testTheGuideFollowsThePairing() async {
        let model = pairing()
        await model.load()
        func state(awake: Bool = true) -> BotFaceMotionState { PairingGuideFace.state(model, isAwake: awake, isCelebrating: false) }
        XCTAssertEqual(state(awake: false), .sleeping)
        XCTAssertEqual(state(), .idle)
        model.penView = .dialling(replacing: false)
        XCTAssertEqual(state(), .connecting)
        XCTAssertFalse(PairingGuideFace.looksDown(model))
        model.penView = .code("123456")
        XCTAssertTrue(PairingGuideFace.looksDown(model), "It looks at the code")
        XCTAssertEqual(state(), .idle)
        XCTAssertEqual(PairingGuideFace.state(model, isAwake: true, isCelebrating: true), .finished)
        model.penView = nil
        XCTAssertFalse(PairingGuideFace.looksDown(model))
        model.advancedExpanded = true
        XCTAssertTrue(PairingGuideFace.looksDown(model), "It looks at the field for a link")
        model.penView = .paired(machineNodeId: nil)
        XCTAssertFalse(PairingGuideFace.looksDown(model), "It looks at the person when it worked")
    }

    func testQuestionsWaitWhileTheFirstPairingRunsAndTheFaceIsHappy() async {
        let model = pairing()
        await model.load()
        func holds(_ hasCelebrated: Bool = false, still: Bool = false) -> Bool {
            PairingGuideFace.holdsQuestions(model, hasCelebrated: hasCelebrated, reduceMotion: still)
        }
        XCTAssertFalse(holds())
        model.penView = .checking
        XCTAssertTrue(holds(), "The computer may connect before the page knows it")
        model.penView = .paired(machineNodeId: nil)
        XCTAssertTrue(holds())
        XCTAssertFalse(holds(true), "The hop is over")
        XCTAssertFalse(holds(still: true), "Nothing moves")
        model.penView = nil
        XCTAssertFalse(holds(), "The person cancelled")
    }

    func testTheGuideLeavesTheScanCardOnTheScreen() {
        func face(_ card: CGFloat, _ text: DynamicTypeSize = .large) -> CGFloat? {
            var room = PairingGuideFace.Room(screen: 700)
            room.measure(.init(end: card, width: 360, text: text), isDecided: false)
            return room.face
        }
        XCTAssertNil(PairingGuideFace.Room(screen: 700).face, "Not measured yet")
        XCTAssertEqual(face(596), 96)
        XCTAssertEqual(face(597), 72)
        XCTAssertEqual(face(622), 72)
        XCTAssertEqual(face(623), 56)
        XCTAssertEqual(face(639), 56)
        XCTAssertNil(face(640))
        XCTAssertNil(face(300, .accessibility1), "Large text needs the room")
    }

    func testTheGuideStaysWhileTheSignInCardGrows() {
        var room = PairingGuideFace.Room(screen: 700)
        func measure(_ end: CGFloat, width: CGFloat = 360, _ text: DynamicTypeSize = .large) {
            room.measure(.init(end: end, width: width, text: text), isDecided: room.place != nil)
        }
        measure(590)
        measure(680)
        XCTAssertEqual(room.face, 96, "The sign-in card shows an error")
        measure(680, .xxxLarge)
        XCTAssertNil(room.face, "The person picked larger text")
        measure(610, width: 400, .xxxLarge)
        XCTAssertEqual(room.face, 72, "The page got wider")
    }

    func testTypingIsKeptForEachField() {
        let model = pairing()
        model.setTyping(true, in: .link)
        model.setTyping(false, in: .code)
        XCTAssertTrue(model.isTyping, "The code field went away")
        model.setTyping(false, in: .link)
        XCTAssertFalse(model.isTyping)
    }
}

/// iOS that does not answer.
private final class SilentNotifications: LocalNotificationControlling {
    private let answers = AsyncStream.makeStream(of: SettingsNotificationPermission.self)

    /// Ends only when the test cancels its task.
    func currentPermission() async -> SettingsNotificationPermission {
        for await answer in answers.stream { return answer }
        return .undetermined
    }

    func requestPermission() async -> LocalNotificationRequestOutcome { .granted }
    func sendTestNotification() async -> Bool { false }
}
