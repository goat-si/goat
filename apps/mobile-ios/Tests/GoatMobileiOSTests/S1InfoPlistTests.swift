import Foundation
import XCTest

/// The app's Info.plist template (`SupportingFiles/Info.plist`). A key written twice is read once, so an edit to one
/// copy can be silently lost.
final class S1InfoPlistTests: XCTestCase {
    private var infoPlistURL: URL {
        URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .appendingPathComponent("SupportingFiles/Info.plist")
    }

    func testTopLevelKeysAreWrittenOnce() throws {
        let text = try String(contentsOf: infoPlistURL, encoding: .utf8)
        let keys = text.split(separator: "\n").compactMap { line -> String? in
            guard line.hasPrefix("\t<key>"), line.hasSuffix("</key>") else { return nil }
            return String(line.dropFirst("\t<key>".count).dropLast("</key>".count))
        }
        XCTAssertFalse(keys.isEmpty, "Read the top-level keys of \(infoPlistURL.path)")
        let repeated = Dictionary(grouping: keys, by: { $0 }).filter { $0.value.count > 1 }.keys.sorted()
        XCTAssertEqual(repeated, [], "Keys written more than once")
    }
}
