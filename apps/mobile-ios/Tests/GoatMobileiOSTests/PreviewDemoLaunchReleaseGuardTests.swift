import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// `-goat-preview-demo` must exist only in DEBUG builds. Release builds are not built on the hub Mac,
/// so this proves it from the sources the Release build compiles: every line that names the argument,
/// `GoatPreviewDemoLaunch` or (in the app entry) `PreviewGoatCoreClient` must sit in an active `#if DEBUG`
/// branch, so a build without `DEBUG` compiles none of them.
final class PreviewDemoLaunchReleaseGuardTests: XCTestCase {
    private var packageRoot: URL {
        URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent() // GoatMobileiOSTests
            .deletingLastPathComponent() // Tests
            .deletingLastPathComponent() // apps/mobile-ios
    }

    func testDebugLaunchArgumentIsRecognized() {
        #if DEBUG
        XCTAssertEqual(GoatPreviewDemoLaunch.argument, "-goat-preview-demo")
        XCTAssertTrue(GoatPreviewDemoLaunch.isRequested(arguments: ["GOAT2NativeDev", "-goat-preview-demo"]))
        XCTAssertFalse(GoatPreviewDemoLaunch.isRequested(arguments: ["GOAT2NativeDev"]))
        #else
        XCTFail("This suite runs in DEBUG; the launch argument type must not exist without DEBUG")
        #endif
    }

    func testEveryPreviewDemoReferenceIsInsideIfDebug() throws {
        let sources = packageRoot.appendingPathComponent("Sources")
        let enumerator = try XCTUnwrap(FileManager.default.enumerator(at: sources, includingPropertiesForKeys: nil))
        var checkedFiles = 0
        var offenders: [String] = []
        for case let url as URL in enumerator where url.pathExtension == "swift" {
            let text = try String(contentsOf: url, encoding: .utf8)
            let isAppEntry = url.path.contains("/Sources/AppEntry/")
            var needles = ["goat-preview-demo", "GoatPreviewDemoLaunch"]
            if isAppEntry { needles.append("PreviewGoatCoreClient") }
            guard needles.contains(where: { text.contains($0) }) else { continue }
            checkedFiles += 1
            for (number, line, debugOnly) in Self.linesWithDebugState(text) where !debugOnly {
                if needles.contains(where: { line.contains($0) }) {
                    offenders.append("\(url.lastPathComponent):\(number): \(line.trimmingCharacters(in: .whitespaces))")
                }
            }
        }
        XCTAssertGreaterThanOrEqual(checkedFiles, 2, "Expected the launch type and the app entry to reference the demo path")
        XCTAssertEqual(offenders, [], "Preview demo references outside #if DEBUG would ship in Release")
    }

    func testGuardScannerRejectsAnUnguardedReference() {
        let unguarded = """
        #if canImport(UIKit)
        if GoatPreviewDemoLaunch.isRequested() {}
        #endif
        #if DEBUG
        let ok = GoatPreviewDemoLaunch.argument
        #else
        let leak = GoatPreviewDemoLaunch.argument
        #endif
        """
        let flagged = Self.linesWithDebugState(unguarded)
            .filter { !$0.debugOnly && $0.line.contains("GoatPreviewDemoLaunch") }
            .map(\.number)
        XCTAssertEqual(flagged, [2, 7])
    }

    /// Returns each non-directive line with whether it is compiled only when `DEBUG` is set.
    static func linesWithDebugState(_ text: String) -> [(number: Int, line: String, debugOnly: Bool)] {
        // Each frame: does this branch require DEBUG to be compiled?
        var frames: [(isDebugCondition: Bool, inElse: Bool)] = []
        var result: [(Int, String, Bool)] = []
        for (index, raw) in text.components(separatedBy: "\n").enumerated() {
            let line = raw.trimmingCharacters(in: .whitespaces)
            if line.hasPrefix("#if ") {
                let condition = line.dropFirst(4).trimmingCharacters(in: .whitespaces)
                frames.append((condition == "DEBUG", false))
                continue
            }
            if line.hasPrefix("#elseif") || line.hasPrefix("#else") {
                if !frames.isEmpty { frames[frames.count - 1].inElse = true }
                continue
            }
            if line.hasPrefix("#endif") {
                _ = frames.popLast()
                continue
            }
            let debugOnly = frames.contains { $0.isDebugCondition && !$0.inElse }
            result.append((index + 1, raw, debugOnly))
        }
        return result
    }
}
