import Foundation
import XCTest
@testable import GoatMobileiOSCore

@MainActor
final class ThreadMediaShareResultTests: XCTestCase {
    func testUnavailablePresenterReportsFailure() async {
        let result = await ThreadMediaSharePresenter.shareResult(URL(fileURLWithPath: "/unused"), present: { _, completion in
            completion(false)
        })
        XCTAssertFalse(result)
    }
    func testSuccessfulShareIsReported() async {
        let result = await ThreadMediaSharePresenter.shareResult(URL(fileURLWithPath: "/unused"), present: { _, completion in
            completion(true)
        })
        XCTAssertTrue(result)
    }
}
