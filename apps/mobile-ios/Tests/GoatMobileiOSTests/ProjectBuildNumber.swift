import Foundation
import XCTest

/// The build number `project.yml` declares. Every target inherits one value, so a second declaration (an app and an
/// extension that could drift apart) or a value that is not a whole number fails the test. The number itself changes
/// with every TestFlight build, so tests must not pin it.
func declaredProjectBuildNumber(in projectYML: String, file: StaticString = #filePath, line: UInt = #line) throws -> Int {
    let key = "CURRENT_PROJECT_VERSION:"
    let values = projectYML.components(separatedBy: .newlines)
        .map { $0.trimmingCharacters(in: .whitespaces) }
        .filter { $0.hasPrefix(key) }
        .map { $0.dropFirst(key.count).trimmingCharacters(in: CharacterSet(charactersIn: " \"")) }
    XCTAssertEqual(values.count, 1, "project.yml must declare one build number for all targets", file: file, line: line)
    return try XCTUnwrap(values.first.flatMap { Int($0) }, "The build number must be a whole number", file: file, line: line)
}
