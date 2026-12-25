import SwiftUI

/// How often the feed evaluated the body of each row. Only tests read it, and a release build does not count.
@MainActor
enum ThreadFeedRowProbe {
    #if DEBUG
    static var bodies: [String: Int] = [:]
    #endif

    static func note(_ rowID: String) {
        #if DEBUG
        bodies[rowID, default: 0] += 1
        #endif
    }
}
