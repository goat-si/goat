import Foundation

struct ThreadMcpAppViewState {
    private var crashes = 0
    static func height(_ value: Double) -> Double? {
        guard value.isFinite else { return nil }
        return min(420, max(80, value.rounded()))
    }
    mutating func processTerminated() -> Bool {
        crashes += 1
        return crashes == 1
    }
}
