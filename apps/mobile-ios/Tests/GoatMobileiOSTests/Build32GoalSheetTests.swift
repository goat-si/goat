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
    private func top(_ model: ThreadDetailViewModel, scheme: ColorScheme = .light) async throws -> Data {
        try await Build32ComposerModelNameTests.picture(sheet(model), height: 400, scheme: scheme)
    }

    func testTheButtonsTheUsageAndAFailureAreOnTheFirstScreen() async throws {
        let model = try await loaded()
        XCTAssertTrue(ThreadGoalControls(viewModel: model).isAvailable)
        let plain = try await top(model), again = try await top(model)
        XCTAssertEqual(plain, again, "two pictures of the same sheet differ")

        model.turnControl.busyAction = .pauseGoal
        let busy = try await top(model)
        XCTAssertNotEqual(plain, busy, "the buttons, which are dimmed now, are not there")
        model.turnControl.busyAction = nil

        model.turnControl.actionError = "The computer did not answer."
        let failed = try await top(model)
        XCTAssertNotEqual(plain, failed, "a failure of the buttons is not there")

        let other = try await top(loaded(tokens: 911_000))
        XCTAssertNotEqual(plain, other, "the tokens are not there")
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
                try await top(loaded(status), scheme: scheme).write(to: file)
            }
        }
    }

    #if canImport(UIKit)
    func testTheButtonsStandAboveTheObjectiveAndAreLargeEnough() async throws {
        for (status, words) in [("active", ["Pause", "Clear goal"]), ("paused", ["Resume", "Clear goal"])] {
            let screen = Build23Screen(sheet(try await loaded(status)))
            func frame(_ matches: (String) -> Bool) -> CGRect? { screen.elements.first { matches($0.accessibilityLabel ?? "") }?.accessibilityFrame }
            await screen.settle { frame { $0 == "Clear goal" } != nil }
            let objective = try XCTUnwrap(frame { $0.hasPrefix("Ship the build") })
            for word in words {
                let button = try XCTUnwrap(frame { $0 == word }, "\(status): \(word)")
                XCTAssertGreaterThanOrEqual(button.height, 44, word)
                XCTAssertGreaterThanOrEqual(button.width, 44, word)
                XCTAssertLessThanOrEqual(button.maxY, objective.minY, word)
                XCTAssertLessThan(button.maxY, 426, "\(word) is on the lower half of the screen, which a half open sheet does not show")
            }
            XCTAssertLessThanOrEqual(try XCTUnwrap(frame { $0.contains("433K") || $0.contains("433k") }).maxY, objective.minY)
            screen.close()
        }
    }
    #endif
}
