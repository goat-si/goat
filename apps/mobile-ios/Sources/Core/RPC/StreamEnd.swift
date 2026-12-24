import Foundation

/// Where a stream's end is handled when its writer holds a lock while it yields, which keeps the values in order. Swift calls
/// `onTermination` under the reader's task lock, and a yield that wakes the reader takes that lock as well. Waiting for the
/// writer's lock there can stop both threads for good.
enum StreamEnd {
    private static let queue = DispatchQueue(label: "si.goat.stream-end", qos: .userInitiated)

    static func handle(_ work: @escaping @Sendable () -> Void) { queue.async(execute: work) }
}
