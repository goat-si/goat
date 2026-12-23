#if canImport(UIKit) && canImport(GoatClientCore)
import GoatClientCore
import SwiftUI
import UIKit
import XCTest
@testable import GoatMobileiOSCore

/// The moving face in a real window with the real engine and the real display link.
@MainActor
final class BotFaceOnScreenTests: XCTestCase {
    private let window = UIWindow(frame: CGRect(x: 0, y: 0, width: 393, height: 852))

    override func tearDown() async throws {
        window.isHidden = true
        window.rootViewController = nil
    }

    private func show(_ view: some View) {
        window.rootViewController = UIHostingController(rootView: view.environment(\.goatPalette, .light).environment(\.scenePhase, .active))
        window.makeKeyAndVisible()
        window.layoutIfNeeded()
    }

    private func views<View: UIView>(_ type: View.Type) -> [View] {
        func all(_ view: UIView) -> [View] { (view as? View).map { [$0] } ?? view.subviews.flatMap(all) }
        return all(window)
    }

    private var moving: [BotFaceMotionUIView] { views(BotFaceMotionUIView.self) }

    private func face(_ request: BotFaceMotionRequest?, size: CGFloat = 80, arbiter: BotFaceMotionArbiter, touch: Bool = false) -> BotDrawnFace {
        BotDrawnFace(drawing: .goat(), size: size, seed: "goat", request: request, isTouchable: touch, arbiter: arbiter)
    }

    /// Real time has to go by: these tests watch what a display link does, or does not do, meanwhile.
    private func pass(_ seconds: Double) async {
        // discipline-allow: test-fixed-sleep the elapsed time is what is measured
        try? await Task.sleep(for: .seconds(seconds))
    }

    // MARK: - Frames

    func testAMovingFaceCostsSwiftUINothingAndRestsWithoutFrames() async throws {
        show(face(.init(state: .idle, place: .hero), size: 140, arbiter: .init()))
        await waitUntilPolled("the face moves") { self.moving.count == 1 }
        let view = try XCTUnwrap(moving.first)
        let evaluations = BotDrawnFace.evaluations
        var restingSamples = 0, ticksWhileResting = 0
        let end = Date().addingTimeInterval(8)
        while Date() < end {
            let ticks = view.ticks, wasResting = view.isWaiting && !view.isTicking
            await pass(0.05)
            if wasResting, view.isWaiting, !view.isTicking {
                restingSamples += 1
                ticksWhileResting += view.ticks - ticks
            }
        }
        XCTAssertEqual(BotDrawnFace.evaluations, evaluations, "No body evaluation while it moves")
        XCTAssertGreaterThan(view.pictures, 20)
        XCTAssertLessThan(view.ticks, 8 * 62, "At most 60 frames per second")
        XCTAssertGreaterThan(restingSamples, 20)
        XCTAssertEqual(ticksWhileResting, 0, "No frame is asked for at rest")
        print("BOTFACE idle 8 s: ticks \(view.ticks), pictures \(view.pictures), resting \(restingSamples * 50) ms, body evaluations 0")
    }

    // MARK: - Stopping

    func testAFaceStopsWhereNobodySeesIt() async {
        let arbiter = BotFaceMotionArbiter(), screen = Screen()
        show(Stage(screen: screen, face: face(.init(state: .working, place: .list), arbiter: arbiter)))
        await waitUntilPolled("the face moves") { self.moving.count == 1 }
        let hide: [(String, () -> Void, () -> Void)] = [
            ("another tab", { screen.tabActive = false }, { screen.tabActive = true }),
            ("the background", { screen.phase = .background }, { screen.phase = .active }),
        ]
        for (name, leave, come) in hide {
            weak var old = moving.first
            leave()
            await waitUntilPolled("still in \(name)") { self.moving.isEmpty && arbiter.owner == nil }
            XCTAssertNotEqual(old?.isTicking, true, name)
            XCTAssertNotEqual(old?.isWaiting, true, "no timer in \(name)")
            come()
            await waitUntilPolled("it moves again after \(name)") { self.moving.count == 1 }
        }
    }

    func testAFaceScrolledAwayGivesTheScreenToOneThatIsSeen() async throws {
        let arbiter = BotFaceMotionArbiter()
        show(ScrollView {
            VStack(spacing: 0) {
                face(.init(state: .working, place: .list), size: 81, arbiter: arbiter)
                Color.clear.frame(height: 700)
                face(.init(state: .idle, place: .list), size: 82, arbiter: arbiter)
                Color.clear.frame(height: 900)
            }
        })
        await waitUntilPolled("the working one moves") { self.moving.map(\.bounds.width) == [81] }
        let scroll = try XCTUnwrap(views(UIScrollView.self).first)
        scroll.setContentOffset(CGPoint(x: 0, y: 500), animated: false)
        await waitUntilPolled("the one in view moves") { self.moving.map(\.bounds.width) == [82] }
    }

    func testAFaceThatStopsInADragIsTheStillPictureAndComesBackAtRest() async throws {
        let screen = Screen(), cues = BotFaceCues(), arbiter = BotFaceMotionArbiter()
        func stage() -> some View {
            Stage(screen: screen, face: BotDrawnFace(
                drawing: .goat(), size: 140, seed: "goat", request: .init(state: .idle, place: .hero), cues: cues, arbiter: arbiter
            ))
        }
        screen.phase = .background
        show(stage())
        await pass(0.3)
        let still = picture()
        screen.phase = .active
        await waitUntilPolled("it moves") { self.moving.count == 1 }
        cues.send(.dragStart)
        cues.send(.drag(by: CGSize(width: 90, height: 0), milliseconds: 16))
        await pass(0.2)
        XCTAssertNotEqual(picture(), still, "It is turned")
        screen.phase = .background
        await waitUntilPolled("it stops") { self.moving.isEmpty }
        await pass(0.1)
        XCTAssertEqual(picture(), still, "Nobody sees it frozen in the turn")
        screen.phase = .active
        await waitUntilPolled("it moves again") { self.moving.count == 1 }
        await pass(0.1)
        cues.send(.tap)
        await waitUntilPolled("the finger is gone and it comes to rest") { self.moving.first.map { $0.isWaiting && !$0.isTicking } ?? false }
    }

    private func picture() -> Data? {
        window.layoutIfNeeded()
        CATransaction.flush()
        return UIGraphicsImageRenderer(bounds: window.bounds).image { window.layer.render(in: $0.cgContext) }.pngData()
    }

    func testOfManyFacesOneMoves() async {
        let arbiter = BotFaceMotionArbiter()
        show(VStack { ForEach(0..<12) { _ in self.face(.init(state: .idle, place: .list), size: 40, arbiter: arbiter) } })
        await waitUntilPolled("one moves") { self.moving.count == 1 }
        await pass(0.5)
        XCTAssertEqual(moving.count, 1)
    }

    func testReduceMotionAndSmallFacesStayStill() async {
        XCTAssertNil(BotDrawnFace.claim(
            .init(state: .working, place: .hero), tabActive: true, sceneActive: true, reduceMotion: true, isScrolledAway: false
        ))
        let arbiter = BotFaceMotionArbiter()
        show(face(.init(state: .working, place: .list), size: 20, arbiter: arbiter))
        await pass(0.3)
        XCTAssertNil(arbiter.owner)
        XCTAssertTrue(moving.isEmpty)
    }

    // MARK: - States over time

    func testAClockThatIsSetBackDoesNotHoldAFace() {
        let now = Date(timeIntervalSince1970: 1_798_000_000)
        let working = BotFaceMotionRequest(state: .working, place: .list), idle = BotFaceMotionRequest(state: .idle, place: .list)
        var track = BotFaceTrack.next(after: .next(after: nil, for: idle, now: now), for: working, now: now)
        XCTAssertEqual(BotFaceTrack.next(after: track, for: idle, now: now.addingTimeInterval(1)).shown, .working, "The hold")
        track = .next(after: track, for: idle, now: now.addingTimeInterval(-3600))
        XCTAssertEqual(track.shown, .idle)
    }

    func testTheHeadIsDownAlikeForEveryBotAndSize() {
        for size in [40.0, 140] {
            let still = BotFaceStill.of(.goat, .failed, bowedAt: size)
            for seed in ["a", "goat"] {
                let engine = BotFaceEngine(rig: "goat", seed: seed, sizePx: size, state: .failed)
                engine.finishShake()
                let moved = BotFaceStill(engine.frame())
                let a = still.outline.boundingBox.applying(still.transform), b = moved.outline.boundingBox.applying(moved.transform)
                XCTAssertEqual(a.midX, b.midX, accuracy: 0.01)
                XCTAssertEqual(a.midY, b.midY, accuracy: 0.01)
            }
        }
    }

    func testAFinishedBotGoesBackToRestByItself() {
        let now = Date(timeIntervalSince1970: 1_798_000_000)
        func at(_ seconds: Double) -> Date { now.addingTimeInterval(seconds) }
        var done = BotFaceFacts.Conversation()
        done.status = "completed"
        done.completedAt = Int64(now.timeIntervalSince1970 * 1000)
        done.createdAt = done.completedAt
        let working = BotFaceMotionRequest(state: .working, place: .list)
        let idle = BotFaceMotionRequest(state: .idle, place: .list, facts: BotFaceFacts(conversation: done))
        var track = BotFaceTrack.next(after: nil, for: working, now: at(-5))
        XCTAssertEqual(track.shown, .working)
        track = .next(after: track, for: idle, now: at(0.1))
        XCTAssertEqual(track.shown, .finished)
        XCTAssertEqual(track.wakeAt, at(4))
        track = .next(after: track, for: idle, now: at(4))
        XCTAssertEqual(track.shown, .idle)
        XCTAssertEqual(track.wakeAt, at(2 * 60 * 60), "Two quiet hours later it sleeps")
        track = .next(after: track, for: idle, now: at(2 * 60 * 60))
        XCTAssertEqual(track.shown, .sleeping)
        XCTAssertNil(track.wakeAt)
    }

    func testAQueuedMessageIsReadForAWhile() {
        let now = Date(timeIntervalSince1970: 1_798_000_000)
        var queued = BotFaceFacts.Conversation()
        queued.status = "queued"
        queued.queuedAt = Int64(now.timeIntervalSince1970 * 1000)
        let request = BotFaceMotionRequest(state: .idle, place: .list, facts: BotFaceFacts(conversation: queued))
        let track = BotFaceTrack.next(after: nil, for: request, now: now)
        XCTAssertEqual(track.shown, .reading)
        XCTAssertEqual(track.wakeAt, now.addingTimeInterval(90))
        XCTAssertEqual(BotFaceTrack.next(after: track, for: request, now: now.addingTimeInterval(90)).shown, .idle)
    }

    func testAFailedFaceShakesOnceAndThenOneAtRestMoves() async throws {
        let arbiter = BotFaceMotionArbiter()
        show(VStack {
            face(.init(state: .failed, place: .hero), size: 140, arbiter: arbiter)
            face(.init(state: .idle, place: .list), size: 81, arbiter: arbiter)
        })
        await waitUntilPolled("it shakes") { self.moving.first.map { $0.bounds.width == 140 && $0.pictures > 5 } ?? false }
        await waitUntilPolled("the one at rest moves") { self.moving.map(\.bounds.width) == [81] }
        await pass(2)
        XCTAssertEqual(moving.map(\.bounds.width), [81])
    }

    func testAFaceThatRestsShakesWhenItsBotFails() async throws {
        let arbiter = BotFaceMotionArbiter(), screen = Screen()
        screen.request = .init(state: .sleeping, place: .hero)
        show(Changing(screen: screen, arbiter: arbiter))
        await waitUntilPolled("it moves") { self.moving.count == 1 }
        let view = try XCTUnwrap(moving.first)
        await waitUntilPolled("it sleeps", timeout: .seconds(30)) { view.isWaiting && !view.isTicking }
        let before = view.pictures
        screen.request = .init(state: .failed, place: .hero)
        await waitUntilPolled("it gives the screen up") { arbiter.owner == nil }
        XCTAssertGreaterThan(view.pictures - before, 10, "It shook its head first")
    }

    func testAShakeThatWasCutShortIsPlayedWhenTheFaceComesBack() async throws {
        let screen = Screen(), arbiter = BotFaceMotionArbiter()
        show(Stage(screen: screen, face: face(.init(state: .failed, place: .hero), size: 140, arbiter: arbiter)))
        await waitUntilPolled("it starts to shake") { (self.moving.first?.pictures ?? 0) > 5 }
        screen.phase = .background
        await waitUntilPolled("it stops") { self.moving.isEmpty }
        screen.phase = .active
        await waitUntilPolled("it moves again") { self.moving.count == 1 }
        let view = try XCTUnwrap(moving.first)
        await waitUntilPolled("it gives the screen up") { arbiter.owner == nil }
        XCTAssertGreaterThan(view.pictures, 10, "The person sees the shake")
    }

    func testAFailedFaceKeepsItsHeadDownAfterTheShake() async throws {
        let screen = Screen(), arbiter = BotFaceMotionArbiter()
        screen.phase = .background
        show(Stage(screen: screen, face: face(.init(state: .failed, place: .hero), size: 140, arbiter: arbiter)))
        await pass(0.3)
        let upright = picture()
        screen.phase = .active
        await waitUntilPolled("it shakes") { self.moving.count == 1 }
        await waitUntilPolled("it gives the screen up") { arbiter.owner == nil && self.moving.isEmpty }
        await pass(0.2)
        let bowed = picture()
        XCTAssertNotEqual(bowed, upright)
        screen.phase = .background
        await pass(0.3)
        XCTAssertEqual(picture(), bowed, "Also while the app goes away")
    }

    /// A working face that just turned in full would turn again on every return with a new engine.
    func testAFaceThatComesBackDoesNotTurnInFullAgain() throws {
        func turns(_ view: BotFaceMotionUIView, seconds: Double) -> Bool {
            var widest: CGFloat = 0, narrowest = CGFloat.infinity
            for _ in 0..<Int(seconds * 60) {
                view.advanceForTests(1000 / 60)
                let width = view.outlineForTests.width
                widest = max(widest, width)
                narrowest = min(narrowest, width)
            }
            return narrowest < widest * 0.75
        }
        window.rootViewController = UIViewController()
        window.makeKeyAndVisible()
        var early = 0, again = 0
        for index in 0..<60 {
            let id = UUID(), face = BotFaceMotionUIView.Face(
                rig: .goat, seed: "bot-\(index)", size: 140, state: .working, paint: .paint(.goat(), size: 140, isDark: false)
            )
            let first = BotFaceMotionUIView(face, id: id)
            window.addSubview(first)
            guard turns(first, seconds: 2) else { first.removeFromSuperview(); continue }
            early += 1
            first.removeFromSuperview()
            let second = BotFaceMotionUIView(face, id: id)
            window.addSubview(second)
            if turns(second, seconds: 2) { again += 1 }
            second.removeFromSuperview()
        }
        XCTAssertGreaterThan(early, 5)
        XCTAssertEqual(again, 0)
    }

    func testTheLastOfThreeRequestsInOneHoldCounts() async throws {
        let screen = Screen()
        screen.request = .init(state: .idle, place: .hero)
        show(Changing(screen: screen, arbiter: .init()))
        await waitUntilPolled("it moves") { self.moving.count == 1 }
        screen.request = .init(state: .reading, place: .hero)
        await waitUntilPolled("it reads") { self.moving.first?.state == .reading }
        await pass(0.3)
        screen.request = .init(state: .working, place: .hero)
        await pass(0.4)
        screen.request = .init(state: .idle, place: .hero)
        await pass(2)
        XCTAssertEqual(moving.first?.state, .idle)
    }

    // MARK: - The first connection screen

    /// With a camera, as on every phone. The face never pushes the scan card off the screen.
    func testTheGreetingFaceIsAsLargeAsThePhoneAllows() async {
        typealias Phone = (name: String, size: CGSize, top: CGFloat, bottom: CGFloat, text: DynamicTypeSize, face: CGFloat?)
        let phones: [Phone] = [
            ("SE", CGSize(width: 375, height: 667), 20, 0, .large, nil), ("13 mini", CGSize(width: 375, height: 812), 50, 34, .large, 72),
            ("17e", CGSize(width: 390, height: 844), 47, 34, .large, 96), ("16", CGSize(width: 393, height: 852), 59, 34, .large, 96),
            ("17 Pro", CGSize(width: 402, height: 874), 62, 34, .large, 96), ("Air", CGSize(width: 420, height: 912), 68, 34, .large, 96),
            ("16 Plus", CGSize(width: 430, height: 932), 59, 34, .large, 96), ("17 Pro Max", CGSize(width: 440, height: 956), 62, 34, .large, 96),
            ("17 Pro Max with large text", CGSize(width: 440, height: 956), 62, 34, .accessibility1, nil),
        ]
        for phone in phones {
            let model = PairingViewModel(
                client: SpyPairingClient(), identity: .from(infoDictionary: nil, bundleIdentifier: nil), route: .init(intent: .hub),
                services: PairingServices(
                    pen: UnattachedPenPairingService(), approvalScan: PairingApprovalScan.notWired, camera: SpyCameraAccess(),
                    clipboard: SpyClipboard(), hubStore: SpyHubStore(), isNetworkOffline: { false }
                )
            )
            model.accountCard = PairingAccountCard.model(for: PreviewCloudAccountClient(snapshot: .signedOut), appleEntitled: true)
            window.frame = CGRect(origin: .zero, size: phone.size)
            let page = UIHostingController(rootView: NavigationStack { AddEnvironmentView(viewModel: model) }
                .environment(\.goatPalette, .light).environment(\.scenePhase, .active).environment(\.workspaceTabActive, true)
                .dynamicTypeSize(phone.text))
            window.rootViewController = page
            page.additionalSafeAreaInsets = UIEdgeInsets(
                top: phone.top - window.safeAreaInsets.top, left: 0, bottom: phone.bottom - window.safeAreaInsets.bottom, right: 0
            )
            window.makeKeyAndVisible()
            window.layoutIfNeeded()
            await waitUntilPolled("the page of \(phone.name) is ready") { model.isFirstConnection }
            await pass(0.4)
            XCTAssertEqual(moving.first?.bounds.width, phone.face, phone.name)
        }
    }

    // MARK: - Touch

    func testAQuickLiftReachesTheFaceAfterTheTouchThatStartedIt() async {
        // Nothing of an older touch comes along.
        let old = BotFaceCues()
        old.expectView()
        old.send(.tap)
        XCTAssertEqual(old.waiting, 1)
        old.stopExpecting()
        old.send(.tap)
        XCTAssertEqual(old.waiting, 0)

        let cues = BotFaceCues()
        let view = BotFaceMotionUIView(.init(rig: .goat, seed: "goat", size: 140, state: .idle, paint: .paint(.goat(), size: 140, isDark: false)))
        cues.expectView()
        cues.send(.dragStart)
        cues.send(.drag(by: CGSize(width: 90, height: 0), milliseconds: 16))
        cues.attach(view)
        window.rootViewController = UIViewController()
        window.makeKeyAndVisible()
        window.addSubview(view)
        cues.send(.dragEnd)
        await waitUntilPolled("the head turns back and rests") { view.isWaiting && !view.isTicking }
        view.removeFromSuperview()
    }

    func testATouchStartsAStillFaceAndTheTurnComesBack() async throws {
        let arbiter = BotFaceMotionArbiter(touchHold: .milliseconds(400))
        show(VStack {
            face(.init(state: .working, place: .hero), size: 81, arbiter: arbiter)
            face(.init(state: .idle, place: .hero), size: 140, arbiter: arbiter, touch: true)
        })
        await waitUntilPolled("the working one moves") { self.moving.map(\.bounds.width) == [81] }
        let area = try XCTUnwrap(hands.first)
        area.tapped()
        await waitUntilPolled("the touched one moves") { self.moving.map(\.bounds.width) == [140] }
        await waitUntilPolled("it gives the screen back") { self.moving.map(\.bounds.width) == [81] }
    }

    func testOnlyASidewaysDragTurnsAFace() {
        XCTAssertTrue(BotFaceTouchArea.Hand.isSideways(CGPoint(x: 120, y: 60)))
        XCTAssertFalse(BotFaceTouchArea.Hand.isSideways(CGPoint(x: 60, y: -120)))
        XCTAssertFalse(BotFaceTouchArea.Hand.isSideways(.zero))
    }

    func testAFaceInAButtonLeavesTheTapToTheButton() async {
        show(Button {} label: { face(.init(state: .idle, place: .list), arbiter: .init()) })
        await waitUntilPolled("it moves") { self.moving.count == 1 }
        XCTAssertTrue(hands.isEmpty)
        XCTAssertEqual(moving.first?.isUserInteractionEnabled, false)
    }

    private var hands: [BotFaceTouchArea.Hand] {
        func all(_ view: UIView) -> [UIView] { [view] + view.subviews.flatMap(all) }
        return all(window).flatMap { $0.gestureRecognizers ?? [] }.compactMap { $0.delegate as? BotFaceTouchArea.Hand }
    }
}

@MainActor
@Observable
private final class Screen {
    var tabActive = true
    var phase = ScenePhase.active
    var request: BotFaceMotionRequest?
}

private struct Changing: View {
    let screen: Screen
    let arbiter: BotFaceMotionArbiter

    var body: some View { BotDrawnFace(drawing: .goat(), size: 140, seed: "goat", request: screen.request, arbiter: arbiter) }
}

private struct Stage<Face: View>: View {
    let screen: Screen
    let face: Face

    var body: some View {
        face.environment(\.workspaceTabActive, screen.tabActive).environment(\.scenePhase, screen.phase)
    }
}
#endif
