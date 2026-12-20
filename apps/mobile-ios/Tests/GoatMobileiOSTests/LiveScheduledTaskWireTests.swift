import XCTest
@testable import GoatMobileiOSCore

final class LiveScheduledTaskWireTests: XCTestCase {
    func testDecodeFixedTimeAndRejectUnknownSchedule() throws {
        let task: [String: Any] = ["scheduledTaskId": "t", "projectId": "p", "title": "Check", "enabled": true,
                                   "schedule": ["type": "fixed_time", "timeOfDay": "09:00", "weekdays": [1, 3]]]
        let parsed = try LiveGoatCoreClient.decodeScheduledTask(task)
        XCTAssertEqual(parsed.schedule, .fixedTime(timeOfDay: "09:00", weekdays: [1, 3]))
        var unknown = task
        unknown["schedule"] = ["type": "future"]
        XCTAssertThrowsError(try LiveGoatCoreClient.decodeScheduledTask(unknown))
    }
}
