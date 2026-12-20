import Foundation
import XCTest

/// Shared source-scan helper for composer regression tests.
enum ComposerSourceScan {
    /// Concatenated source of every composer file under `Features/Thread` (bar, capsule style/layout, picker, rail).
    static func composerSources(filePath: String = #filePath) throws -> String {
        let threadDir = URL(fileURLWithPath: filePath)
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .appendingPathComponent("Sources/Features/Threads/Detail")
        let names = try FileManager.default.contentsOfDirectory(atPath: threadDir.path)
            .filter { ($0.hasPrefix("Composer") || $0.hasPrefix("ThreadComposer")) && $0.hasSuffix(".swift") }
            .sorted()
        XCTAssertFalse(names.isEmpty, "Composer sources must exist under Features/Thread")
        return try names
            .map { try String(contentsOf: threadDir.appendingPathComponent($0), encoding: .utf8) }
            .joined(separator: "\n")
    }
}
