import Foundation
#if canImport(os)
import os
#endif

/// Cross-platform `os_log` wrapper for M3-INT startup, Pen transport, and real-hub diagnostics.
///
/// Emits single-line structured messages under subsystem `"si.goat.native"` / category
/// `"GoatNativeCore"` with ZERO secret material (never logs Noise keys, invite secrets, tokens,
/// or message bodies). Supports an optional test sink for deterministic unit verification.
public enum GoatCoreLog {
    private static let lock = NSLock()
    private nonisolated(unsafe) static var sink: (@Sendable (String, String) -> Void)?

    #if canImport(os)
    private static let logger = Logger(subsystem: "si.goat.native", category: "GoatNativeCore")
    #endif

    public static func setTestSink(_ handler: (@Sendable (String, String) -> Void)?) {
        lock.withLock { sink = handler }
    }

    public static func info(_ message: String) {
        let testSink = lock.withLock { sink }
        testSink?("INFO", message)
        #if canImport(os)
        logger.info("\(message, privacy: .public)")
        #endif
    }

    public static func warning(_ message: String) {
        let testSink = lock.withLock { sink }
        testSink?("WARN", message)
        #if canImport(os)
        logger.warning("\(message, privacy: .public)")
        #endif
    }

    public static func error(_ message: String) {
        let testSink = lock.withLock { sink }
        testSink?("ERROR", message)
        #if canImport(os)
        logger.error("\(message, privacy: .public)")
        #endif
    }
}
