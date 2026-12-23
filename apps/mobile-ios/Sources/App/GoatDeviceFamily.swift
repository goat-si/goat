import Foundation
#if canImport(UIKit) && os(iOS)
import UIKit
#endif

/// Whether this is an iPad, readable from any thread. UIKit answers only on the main one, and pairing runs off it.
enum GoatDeviceFamily {
    static var isPad: Bool {
        #if canImport(UIKit) && os(iOS)
        if let known = lock.withLock({ cached }) { return known }
        let isPad = Thread.isMainThread ? MainActor.assumeIsolated { read() } : DispatchQueue.main.sync { MainActor.assumeIsolated { read() } }
        lock.withLock { cached = isPad }
        return isPad
        #else
        return false
        #endif
    }

    #if canImport(UIKit) && os(iOS)
    private static let lock = NSLock()
    nonisolated(unsafe) private static var cached: Bool?

    @MainActor
    private static func read() -> Bool { UIDevice.current.userInterfaceIdiom == .pad }
    #endif
}
