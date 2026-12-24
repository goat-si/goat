import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Build 32: the goal's buttons and what it used stand above its objective, which can be pages long.
@MainActor
final class Build32GoalSheetTests: XCTestCase {
    private static let objective = String(String(repeating: "Ship the build without a blank feed. ", count: 60).prefix(2_000))

    private var hosts: [SlowNetHost] = []

    override func tearDown() async throws {
        hosts = []
        try await super.tearDown()
    }

    /// A thread on a computer that takes goal controls, which the preview does not.
    private func loaded(_ status: String = "active", tokens: UInt64 = 433_000) async throws -> ThreadDetailViewModel {
        let host = try await SlowNetHost()
        hosts.append(host)
        let log = PagedLog([SlowNetHost.message(1, user: true)])
        host.bridge.inner.rpcStructuredResponder = { log.answer($0, $1) }
        let model = host.screen()
        await model.load()
        model.turnControl.control.goal = ThreadProviderGoalSnapshot(
            objective: Self.objective, status: status, tokensUsed: tokens, timeUsedSeconds: 2_160, checks: 2
        )
        return model
    }

    private func sheet(_ model: ThreadDetailViewModel) -> some View {
        ThreadStatusSheet(
            viewModel: model, floating: ThreadFloatingControlModel(stopStore: ThreadBackgroundStopStore()),
            thread: GoatThreadRef(environmentId: "mac-studio", threadId: "thr-keychain"), destinations: ThreadChromeDestinations()
        )
    }

    /// The first 400 pt, which the objective alone would fill twice. What changes there is on screen without scrolling.
    private func top(_ model: ThreadDetailViewModel, scheme: ColorScheme = .light) throws -> Data {
        try Build32ComposerModelNameTests.picture(sheet(model), height: 400, scheme: scheme)
    }

    func testTheButtonsTheUsageAndAFailureAreOnTheFirstScreen() async throws {
        let model = try await loaded()
        XCTAssertTrue(ThreadGoalControls(viewModel: model).isAvailable)
        let plain = try top(model), again = try top(model)
        XCTAssertEqual(plain, again, "two pictures of the same sheet differ")

        model.turnControl.busyAction = .pauseGoal
        let busy = try top(model)
        XCTAssertNotEqual(plain, busy, "the buttons, which are dimmed now, are not there")
        model.turnControl.busyAction = nil

        model.turnControl.actionError = "The computer did not answer."
        let failed = try top(model)
        XCTAssertNotEqual(plain, failed, "a failure of the buttons is not there")

        let other = try top(await loaded(tokens: 911_000))
        XCTAssertNotEqual(plain, other, "the tokens are not there")
    }

    /// Two buttons share the width only when the longer label fits its half.
    func testTheButtonsStandBelowEachOtherWhenTheLongerLabelDoesNotFitItsHalf() throws {
        func height(_ widths: CGFloat..., in width: CGFloat? = 208) -> CGFloat {
            let row = EqualWidthButtonRow {
                ForEach(Array(widths.enumerated()), id: \.offset) { Color.gray.frame(width: $0.element, height: 44).frame(maxWidth: .infinity) }
            }
            .frame(width: width)
            #if canImport(UIKit)
            return UIHostingController(rootView: row).sizeThatFits(in: CGSize(width: width ?? .infinity, height: 1_000)).height
            #else
            return NSHostingView(rootView: row).fittingSize.height
            #endif
        }
        XCTAssertEqual(height(60, 100), 44, accuracy: 0.5)
        XCTAssertEqual(height(60, 120), 96, accuracy: 0.5, "both would fit side by side, but not with equal widths")
        XCTAssertEqual(height(200), 44, accuracy: 0.5)
        XCTAssertEqual(height(60, 60, 60), 44, accuracy: 0.5)
        XCTAssertEqual(height(60, 60, 80), 148, accuracy: 0.5)
        XCTAssertEqual(height(60, 120, in: nil), 44, accuracy: 0.5, "with all the room there is")
    }

    /// The goal and Persistence mode share one failure. It belongs to the button that was pressed.
    func testAFailureStandsBelowTheButtonThatFailed() {
        func place(_ goal: Bool, _ persistence: Bool, _ pressed: Bool) -> ThreadStatusSheet.ErrorPlace {
            ThreadStatusSheet.errorPlace(hasGoal: goal, hasPersistence: persistence, pressedPersistence: pressed)
        }
        XCTAssertEqual(place(true, true, false), .goal)
        XCTAssertEqual(place(true, true, true), .persistence)
        XCTAssertEqual(place(true, false, true), .goal, "Persistence mode has ended")
        XCTAssertEqual(place(false, true, true), .persistence)
        XCTAssertEqual(place(false, true, false), .end)
        XCTAssertEqual(place(false, false, true), .end)
    }

    /// Opt-in pictures in both palettes. Set GOAT_SNAPSHOT_DIR to write them.
    func testWriteGoalSheetPictures() async throws {
        guard let path = ProcessInfo.processInfo.environment["GOAT_SNAPSHOT_DIR"], !path.isEmpty else {
            throw XCTSkip("Set GOAT_SNAPSHOT_DIR to write the pictures")
        }
        let directory = URL(fileURLWithPath: path, isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        for status in ["active", "paused"] {
            for scheme in [ColorScheme.light, .dark] {
                let file = directory.appendingPathComponent("b32-goal-\(status)-\(scheme == .dark ? "dark" : "light").png")
                try top(await loaded(status), scheme: scheme).write(to: file)
            }
        }
    }

    #if canImport(UIKit)
    /// Without the scroll view of the sheet, whose content a test cannot reach.
    private func section(_ model: ThreadDetailViewModel) throws -> some View {
        let goal = try XCTUnwrap(model.turnControl.control.goal)
        return ThreadStatusGoalSection(goal: goal, viewModel: model, controls: ThreadGoalControls(viewModel: model), error: nil) {}
            .padding(20).frame(maxHeight: .infinity, alignment: .top)
    }

    func testTheButtonsStandAboveTheObjectiveAndAreLargeEnough() async throws {
        for (status, words) in [("active", ["Pause", "Clear goal"]), ("paused", ["Resume", "Clear goal"])] {
            let screen = Build23Screen(try section(await loaded(status)))
            func frame(_ matches: (String) -> Bool) -> CGRect? { screen.elements.first { matches($0.accessibilityLabel ?? "") }?.accessibilityFrame }
            await screen.settle { frame { $0 == "Clear goal" } != nil }
            let objective = try XCTUnwrap(frame { $0.hasPrefix("Ship the build") })
            for word in words {
                let button = try XCTUnwrap(frame { $0 == word }, "\(status): \(word)")
                XCTAssertGreaterThanOrEqual(button.height, 44, word)
                XCTAssertGreaterThanOrEqual(button.width, 44, word)
                XCTAssertLessThanOrEqual(button.maxY, objective.minY, word)
            }
            XCTAssertLessThanOrEqual(try XCTUnwrap(frame { $0.contains("433k") }).maxY, objective.minY)
            screen.close()
        }
    }

    func testLargeTextAndLongWordsPutTheButtonsBelowEachOther() async throws {
        for (size, language, resume, clear, isRow) in [
            (DynamicTypeSize.large, "en", "Resume", "Clear goal", true), (.accessibility3, "en", "Resume", "Clear goal", false),
            (.xxxLarge, "fr", "Reprendre", "Effacer l’objectif", false),
        ] {
            let screen = Build23Screen(try section(await loaded("paused")).environment(\.dynamicTypeSize, size).environment(\.locale, Locale(identifier: language)))
            func frame(_ word: String) -> CGRect? { screen.elements.first { $0.accessibilityLabel == word }?.accessibilityFrame }
            await screen.settle { frame(clear) != nil }
            let first = try XCTUnwrap(frame(resume), language), second = try XCTUnwrap(frame(clear), language)
            if isRow {
                XCTAssertEqual(first.minY, second.minY, accuracy: 0.5)
                XCTAssertEqual(first.width, second.width, accuracy: 0.5)
            } else {
                XCTAssertGreaterThanOrEqual(second.minY, first.maxY, "\(language) \(size)")
                XCTAssertGreaterThan(second.width, 300)
            }
            screen.close()
        }
    }
    #endif
}
