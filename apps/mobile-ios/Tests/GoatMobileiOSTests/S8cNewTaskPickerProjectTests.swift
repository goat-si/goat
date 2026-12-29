import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

@MainActor
final class S8cNewTaskPickerProjectTests: XCTestCase {
    private let directory = FileManager.default.temporaryDirectory
        .appendingPathComponent("s8c-picker-\(UUID().uuidString)", isDirectory: true)

    override func tearDownWithError() throws {
        try? FileManager.default.removeItem(at: directory)
    }

    // MARK: - Folder Path Validation & Start Locations

    func testFolderPathNormalizationAndValidationAlerts() {
        XCTAssertEqual(normalizeNewTaskStartFolderPath(""), .failure(.empty))
        XCTAssertEqual(normalizeNewTaskStartFolderPath("   \n\t "), .failure(.empty))
        XCTAssertEqual(NewTaskFolderPathValidationError.empty.alertTitle, "Enter a folder path")
        XCTAssertEqual(NewTaskFolderPathValidationError.empty.alertMessage, "The folder path cannot be empty.")

        XCTAssertEqual(normalizeNewTaskStartFolderPath("relative/dir"), .failure(.notAbsolute))
        XCTAssertEqual(normalizeNewTaskStartFolderPath("./local"), .failure(.notAbsolute))
        XCTAssertEqual(NewTaskFolderPathValidationError.notAbsolute.alertTitle, "Enter a full folder path")
        XCTAssertEqual(NewTaskFolderPathValidationError.notAbsolute.alertMessage, "Start with /, ~ or a drive letter such as C:\\.")

        XCTAssertEqual(normalizeNewTaskStartFolderPath("  /Users/jun/app/  "), .success("/Users/jun/app"))
        XCTAssertEqual(normalizeNewTaskStartFolderPath("/"), .success("/"))
        XCTAssertEqual(normalizeNewTaskStartFolderPath("///"), .success("/"))
        XCTAssertEqual(normalizeNewTaskStartFolderPath("~"), .success("~"))
        XCTAssertEqual(normalizeNewTaskStartFolderPath("~/project/"), .success("~/project"))
        XCTAssertEqual(normalizeNewTaskStartFolderPath("C:\\\\\\"), .success("C:\\"))
        XCTAssertEqual(normalizeNewTaskStartFolderPath("C:/Users/jun/app/"), .success("C:/Users/jun/app"))
        XCTAssertEqual(normalizeNewTaskStartFolderPath("\\\\server\\share\\dir\\"), .success("\\\\server\\share\\dir"))
    }
}
