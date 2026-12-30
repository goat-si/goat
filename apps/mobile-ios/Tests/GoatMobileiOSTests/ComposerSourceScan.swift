import Foundation
import XCTest

/// Shared source-scan helper for composer regression tests.
enum ComposerSourceScan {
    private static func threadDirectory(filePath: String) -> URL {
        URL(fileURLWithPath: filePath)
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .appendingPathComponent("Sources/Features/Threads/Detail")
    }

    static func threadDetailFile(_ name: String, filePath: String = #filePath) throws -> String {
        try String(contentsOf: threadDirectory(filePath: filePath).appendingPathComponent(name), encoding: .utf8)
    }

    /// Concatenated source of every composer file under `Features/Thread` (bar, capsule style/layout, picker, rail).
    static func composerSources(filePath: String = #filePath) throws -> String {
        let threadDir = threadDirectory(filePath: filePath)
        let names = try FileManager.default.contentsOfDirectory(atPath: threadDir.path)
            .filter { ($0.hasPrefix("Composer") || $0.hasPrefix("ThreadComposer")) && $0.hasSuffix(".swift") }
            .sorted()
        XCTAssertFalse(names.isEmpty, "Composer sources must exist under Features/Thread")
        return try names
            .map { try String(contentsOf: threadDir.appendingPathComponent($0), encoding: .utf8) }
            .joined(separator: "\n")
    }
}
