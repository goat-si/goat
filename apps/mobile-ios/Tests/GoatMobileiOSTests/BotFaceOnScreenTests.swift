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
            weak var old: BotFaceMotionUIView?
            old = moving.first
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

    func testOnlyWorkThatCompletedLooksHappy() {
        let now = Date(timeIntervalSince1970: 1_798_000_000), end = Int64(now.timeIntervalSince1970 * 1000)
        func shown(_ outcome: String, byWorker: Bool) -> BotFaceMotionState {
            let ended = BotFaceFacts.Conversation(
                card: ["status": outcome == "failed" ? "failed" : "idle", "latestAnswerExcerpt": "Half an", "latestRunOutcome": outcome],
                createdAt: end, userMessageAt: nil, completedAt: end, updatedAt: end
            )
            let facts = byWorker ? BotFaceFacts(work: .init([ended])) : BotFaceFacts(conversation: ended)
            return BotFaceTrack.next(after: nil, for: .init(state: .idle, place: .list, facts: facts), now: now.addingTimeInterval(1)).shown
        }
        for byWorker in [false, true] {
            XCTAssertEqual(shown("completed", byWorker: byWorker), .finished)
            XCTAssertEqual(shown("failed", byWorker: byWorker), .failed)
            XCTAssertEqual(shown("stopped_by_person", byWorker: byWorker), .idle)
        }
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

    /// Taps move a failed face again. When the app goes away meanwhile, it comes back with its head down and at rest.
    func testAFailedFaceTappedBeforeTheAppGoesAwayComesBackSettled() {
        let face = BotFaceMotionUIView.Face(rig: .goat, seed: "goat", size: 140, state: .failed, paint: .paint(.goat(), size: 140, isDark: false))
        window.rootViewController = UIViewController()
        window.makeKeyAndVisible()
        func added(_ id: UUID) -> BotFaceMotionUIView {
            let view = BotFaceMotionUIView(face, id: id, hasShaken: true)
            window.addSubview(view)
            return view
        }
        let settled = added(UUID())
        let bowed = settled.outlineForTests
        settled.removeFromSuperview()
        for (taps, pause) in [(1, 80.0), (3, 120), (6, 90), (4, 450)] {
            let id = UUID(), first = added(id)
            for _ in 0..<taps {
                first.perform(.tap)
                for _ in 0..<Int(pause / 10) { first.advanceForTests(10) }
            }
            first.removeFromSuperview()
            let back = added(id)
            for moment in 0..<30 {
                let now = back.outlineForTests
                XCTAssertEqual(now.minX, bowed.minX, accuracy: 1, "\(taps) taps, \(moment * 100) ms")
                XCTAssertEqual(now.minY, bowed.minY, accuracy: 1, "\(taps) taps, \(moment * 100) ms")
                XCTAssertEqual(now.width, bowed.width, accuracy: 1, "\(taps) taps, \(moment * 100) ms")
                back.advanceForTests(100)
            }
            back.removeFromSuperview()
        }
    }

    /// A working face that just turned in full would turn again on every return with a new engine.
    func testAFaceThatComesBackDoesNotTurnInFullAgain() throws {
        /// The eyes are away only while the back of the head shows. The outline does not tell: a hop or a headbutt changes
        /// its width as much as a turn does.
        func turns(_ view: BotFaceMotionUIView, seconds: Double) throws -> Bool {
            // The picture's one shape layer besides the head and the front parts.
            let eyes = try XCTUnwrap(view.layer.sublayers?.first?.sublayers?.lazy.compactMap { $0 as? CAShapeLayer }.first)
            var wereAway = false
            for _ in 0..<Int(seconds * 60) {
                view.advanceForTests(1000 / 60)
                if eyes.path?.isEmpty ?? true { wereAway = true }
            }
            return wereAway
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
            guard try turns(first, seconds: 2) else { first.removeFromSuperview(); continue }
            early += 1
            first.removeFromSuperview()
            let second = BotFaceMotionUIView(face, id: id)
            window.addSubview(second)
            if try turns(second, seconds: 2) { again += 1 }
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

    private struct Phone {
        let name: String
        let size: CGSize
        let top, bottom: CGFloat
        static let se = Phone(name: "SE", size: CGSize(width: 375, height: 667), top: 20, bottom: 0)
        static let mini = Phone(name: "13 mini", size: CGSize(width: 375, height: 812), top: 50, bottom: 34)
        static let pro = Phone(name: "17 Pro", size: CGSize(width: 402, height: 874), top: 62, bottom: 34)
        static let max = Phone(name: "17 Pro Max", size: CGSize(width: 440, height: 956), top: 62, bottom: 34)
    }

    private func pairing(camera: SpyCameraAccess = .init(), link: String? = nil) -> PairingViewModel {
        let model = PairingViewModel(
            client: SpyPairingClient(), identity: .from(infoDictionary: nil, bundleIdentifier: nil), route: .init(intent: .hub, penDeepLink: link),
            services: PairingServices(
                pen: UnattachedPenPairingService(), approvalScan: PairingApprovalScan.notWired, camera: camera,
                clipboard: SpyClipboard(), hubStore: SpyHubStore(), isNetworkOffline: { false }
            )
        )
        model.accountCard = PairingAccountCard.model(for: PreviewCloudAccountClient(snapshot: .signedOut), appleEntitled: true)
        return model
    }

    private func open(_ model: PairingViewModel, on phone: Phone, taller: CGFloat = 0, screen: Screen = .init()) async {
        window.rootViewController = UIHostingController(
            rootView: Sized(screen: screen) { NavigationStack { AddEnvironmentView(viewModel: model) } }
                .environment(\.goatPalette, .light).environment(\.scenePhase, .active).environment(\.workspaceTabActive, true)
        )
        window.makeKeyAndVisible()
        hold(phone, taller: taller)
        await waitUntilSeen("the page of \(phone.name) is ready") { model.isFirstConnection }
        await see(0.4)
    }

    /// Gives the window the size of another phone, as a turned phone or a resized window does.
    private func hold(_ phone: Phone, taller: CGFloat = 0) {
        window.frame = CGRect(x: 0, y: 0, width: phone.size.width, height: phone.size.height + taller)
        window.rootViewController?.additionalSafeAreaInsets = .zero
        window.layoutIfNeeded()
        window.rootViewController?.additionalSafeAreaInsets = UIEdgeInsets(
            top: phone.top - window.safeAreaInsets.top, left: 0, bottom: phone.bottom - window.safeAreaInsets.bottom, right: 0
        )
        window.layoutIfNeeded()
    }

    /// This window has no app around it, so nothing gives it regular frames. A layout that is due can wait for seconds, for the
    /// whole page. A phone does it with the next frame, and here the test does.
    private func waitUntilSeen(_ what: String, timeout: Duration = .seconds(10), line: UInt = #line, _ condition: () -> Bool) async {
        await waitUntilPolled(what, timeout: timeout, line: line) {
            window.layoutIfNeeded()
            return condition()
        }
    }

    private func see(_ seconds: Double) async {
        let end = ContinuousClock.now + .seconds(seconds)
        await waitUntilSeen("time goes by") { ContinuousClock.now >= end }
    }

    private var greeting: CGFloat? { moving.first?.bounds.width }

    /// With a camera, as on every phone. The face never pushes the scan card off the screen, and a point or two more or less
    /// do not change it.
    func testTheGreetingFaceIsAsLargeAsThePhoneAllows() async {
        let phones: [(phone: Phone, english: CGFloat?, korean: CGFloat?)] = [
            (.se, nil, nil), (.mini, nil, nil),
            (.init(name: "17e", size: CGSize(width: 390, height: 844), top: 47, bottom: 34), 56, 72),
            (.init(name: "16", size: CGSize(width: 393, height: 852), top: 59, bottom: 34), 56, 72), (.pro, 72, 96),
            (.init(name: "Air", size: CGSize(width: 420, height: 912), top: 68, bottom: 34), 96, 96),
            (.init(name: "16 Plus", size: CGSize(width: 430, height: 932), top: 59, bottom: 34), 96, 96), (.max, 96, 96),
        ]
        let active = GoatL10n.activeLocale
        defer { GoatL10n.setActiveLocale(active) }
        for language in ["en", "ko"] {
            GoatL10n.setActiveLocale(Locale(identifier: language))
            for (phone, english, korean) in phones {
                for taller in [CGFloat(-2), 0, 2] {
                    await open(pairing(), on: phone, taller: taller)
                    XCTAssertEqual(greeting, language == "ko" ? korean : english, "\(language), \(phone.name), \(taller) points taller")
                }
            }
        }
        GoatL10n.setActiveLocale(active)
        let large = Screen()
        large.text = .accessibility1
        await open(pairing(), on: .max, screen: large)
        XCTAssertNil(greeting)
    }

    /// The page then starts with the live camera, whose card is taller.
    func testTheGreetingFaceIsThereWhenTheCameraWasAllowedBefore() async {
        for opensAgain in [false, true] {
            let model = pairing(camera: .init(status: .granted))
            if opensAgain { await model.load() }
            await open(model, on: .max)
            XCTAssertTrue(model.isCameraActive)
            XCTAssertEqual(greeting, 96, "Opened again: \(opensAgain)")
            let view = moving.first
            model.cancelScan()
            await see(0.4)
            XCTAssertEqual(greeting, 96)
            XCTAssertTrue(moving.first === view, "Nothing moves when the scan is cancelled")
        }
    }

    func testTheGreetingFaceIsDecidedWithTheCardOfACameraThatIsOff() async {
        for status in [CameraPermissionState.denied, .restricted] {
            await open(pairing(camera: .init(status: status)), on: .max)
            XCTAssertEqual(greeting, 96, "\(status)")
            await open(pairing(camera: .init(status: status)), on: .se)
            XCTAssertNil(greeting, "\(status)")
        }
    }

    func testTheGreetingFaceIsDecidedAgainWhileThePersonScansOrPairs() async {
        for pairs in [false, true] {
            let model = pairing(camera: .init(status: .granted)), screen = Screen()
            await open(model, on: .max, screen: screen)
            if pairs { model.penView = .code("123456") }
            await see(0.4)
            XCTAssertEqual(greeting, 96, "Pairs: \(pairs)")
            screen.text = .xLarge
            await see(0.4)
            XCTAssertNotNil(greeting, "The card with the code does not count. Pairs: \(pairs)")
            XCTAssertEqual(greeting, 96, "Pairs: \(pairs)")
            screen.text = .accessibility1
            await waitUntilSeen("large text needs the room. Pairs: \(pairs)") { self.greeting == nil }
            screen.text = .large
            await waitUntilSeen("the text is small again. Pairs: \(pairs)") { self.greeting != nil }
            hold(.se)
            await waitUntilSeen("the window got smaller. Pairs: \(pairs)") { self.greeting == nil }
            hold(.max)
            await waitUntilSeen("there is room again. Pairs: \(pairs)") { self.greeting == 96 }
            if pairs { model.penView = .paired(machineNodeId: nil) }
            await waitUntilSeen("it is there for the end. Pairs: \(pairs)") { !pairs || self.moving.first?.state == .finished }
        }
    }

    /// The card of the link needs the room. The face comes when the person answers it, with the card of the pairing.
    func testTheGreetingFaceComesAfterTheLinkThatOpenedThePage() async {
        let model = pairing(link: "x")
        await open(model, on: .max)
        XCTAssertNotNil(model.incomingLink)
        XCTAssertNil(greeting)
        model.cancelIncomingLink()
        model.penView = .dialling(replacing: false)
        await waitUntilSeen("it connects") { self.greeting == 96 && self.moving.first?.state == .connecting }
    }

    func testThePageGoesBackToTheTopWhenTheFaceIsDecidedAgain() async throws {
        let model = pairing()
        await open(model, on: .max)
        func page() throws -> UIScrollView { try XCTUnwrap(views(UIScrollView.self).max { $0.bounds.height < $1.bounds.height }) }
        func offset() throws -> CGFloat { try page().contentOffset.y + page().adjustedContentInset.top }
        // The face stays in sight, because it stands still where nobody sees it.
        try page().contentOffset.y += 40
        await see(0.2)
        XCTAssertEqual(try offset(), 40, accuracy: 1)
        model.setTyping(true, in: .link)
        hold(.pro)
        await waitUntilSeen("the face got smaller") { self.greeting == 72 }
        await see(0.3)
        XCTAssertGreaterThan(try offset(), 20, "Nothing moves under a person who types")
        model.setTyping(false, in: .link)
        hold(.max)
        await waitUntilSeen("the face got larger") { self.greeting == 96 }
        await waitUntilSeen("the page is at the top") { ((try? offset()) ?? 99) < 1 }
    }

    func testTheGreetingHoldsQuestionsUntilTheHopIsOverOrThePageIsLeft() async {
        for leaves in [false, true] {
            let model = pairing()
            await open(model, on: .max)
            XCTAssertFalse(FirstPairingGreeting.shared.isRunning)
            model.penView = .checking
            await waitUntilSeen("it waits with the pairing") { FirstPairingGreeting.shared.isRunning }
            model.penView = .paired(machineNodeId: nil)
            await see(1)
            XCTAssertTrue(FirstPairingGreeting.shared.isRunning)
            if leaves { window.rootViewController = UIViewController() }
            await waitUntilSeen("it ends. Leaves: \(leaves)", timeout: .seconds(leaves ? 2 : 10)) { !FirstPairingGreeting.shared.isRunning }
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
    var text = DynamicTypeSize.large
}

private struct Sized<Page: View>: View {
    let screen: Screen
    @ViewBuilder let page: Page

    var body: some View { page.dynamicTypeSize(screen.text) }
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
