import XCTest
@testable import GoatMobileiOSCore

@MainActor
private final class RecordingHapticDriver: GoatHapticFeedbackDriver {
    var preparedEvents: [GoatHapticEvent] = []
    var triggeredEvents: [GoatHapticEvent] = []

    func prepare(for event: GoatHapticEvent) {
        preparedEvents.append(event)
    }

    func trigger(_ event: GoatHapticEvent) {
        triggeredEvents.append(event)
    }
}

final class GoatHapticsTests: XCTestCase {
    @MainActor
    func testGoatHapticsDispatchesAllSemanticEventsAndHonorsMuteAndReduceMotion() {
        @MainActor
        final class ReduceMotionFlag {
            var isEnabled = false
        }

        let driver = RecordingHapticDriver()
        let reduceMotion = ReduceMotionFlag()
        let haptics = GoatHaptics(
            driver: driver,
            isEnabled: true,
            respectsReduceMotion: true,
            reduceMotionProvider: { reduceMotion.isEnabled }
        )

        haptics.prepare(.selectionTick)
        haptics.selectionTick()
        haptics.tactileStep()
        haptics.confirmAction()
        haptics.destructiveWarning()
        haptics.errorNotice()

        XCTAssertEqual(driver.preparedEvents, [.selectionTick])
        XCTAssertEqual(
            driver.triggeredEvents,
            [.selectionTick, .tactileStep, .confirmAction, .destructiveWarning, .errorNotice]
        )

        haptics.isEnabled = false
        XCTAssertTrue(haptics.isMuted)
        XCTAssertTrue(haptics.isSuppressed)
        haptics.prepare(.tactileStep)
        haptics.selectionTick()
        haptics.tactileStep()
        haptics.confirmAction()
        haptics.destructiveWarning()
        haptics.errorNotice()
        XCTAssertEqual(driver.preparedEvents.count, 1)
        XCTAssertEqual(driver.triggeredEvents.count, 5)

        haptics.isMuted = false
        XCTAssertTrue(haptics.isEnabled)
        reduceMotion.isEnabled = true
        XCTAssertTrue(haptics.isSuppressed)
        haptics.confirmAction()
        XCTAssertEqual(driver.triggeredEvents.count, 5)

        haptics.respectsReduceMotion = false
        XCTAssertFalse(haptics.isSuppressed)
        haptics.confirmAction()
        XCTAssertEqual(driver.triggeredEvents.last, .confirmAction)
        XCTAssertEqual(driver.triggeredEvents.count, 6)
    }
}
