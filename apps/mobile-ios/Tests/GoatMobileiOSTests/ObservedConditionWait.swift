import Foundation
import Observation
import XCTest

/// Waits until `condition` holds on an `@Observable` model. It re-checks only when a property the condition reads
/// changes (Observation's change event), never by counting `Task.yield` turns, so a loaded machine cannot run out of
/// turns and then index into state that has not arrived. If the change does not come within `timeout` it fails the
/// test with XCTFail and returns false, so callers stop before reading missing state.
@MainActor
@discardableResult
func waitUntilObserved(
    _ what: String,
    timeout: Duration = .seconds(10),
    file: StaticString = #filePath,
    line: UInt = #line,
    _ condition: @escaping @MainActor () -> Bool
) async -> Bool {
    let deadline = ContinuousClock.now.advanced(by: timeout)
    while !condition() {
        guard ContinuousClock.now < deadline else {
            XCTFail("\(what) did not happen within \(timeout)", file: file, line: line)
            return false
        }
        await withCheckedContinuation { (continuation: CheckedContinuation<Void, Never>) in
            let once = ObservedResumeOnce(continuation)
            let holds = withObservationTracking {
                condition()
            } onChange: {
                Task { @MainActor in once.resume() }
            }
            // The change may already have happened between the loop check and the registration above.
            if holds {
                once.resume()
                return
            }
            let timer = Task { @MainActor in
                // discipline-allow: test-fixed-sleep bounded safety deadline only; the wait ends on the observed change
                try? await Task.sleep(until: deadline)
                once.resume()
            }
            once.onResume = { timer.cancel() }
        }
    }
    return true
}

@MainActor
private final class ObservedResumeOnce {
    private var continuation: CheckedContinuation<Void, Never>?
    var onResume: (() -> Void)?

    init(_ continuation: CheckedContinuation<Void, Never>) {
        self.continuation = continuation
    }

    func resume() {
        guard let continuation else { return }
        self.continuation = nil
        onResume?()
        onResume = nil
        continuation.resume()
    }
}

/// Waits until `condition` holds when there is no Observation change to wait on (an actor's state, a plain fake).
/// It re-checks on a short interval and is bounded by wall time, never by a count of `Task.yield` turns, so a loaded
/// runner cannot run out of turns before the event arrives. If it does not hold within `timeout` it fails the test
/// with XCTFail and returns false. It runs on the caller's actor, so the condition may read main-actor state.
@discardableResult
func waitUntilPolled(
    _ what: String,
    timeout: Duration = .seconds(10),
    isolation: isolated (any Actor)? = #isolation,
    file: StaticString = #filePath,
    line: UInt = #line,
    _ condition: () async -> Bool
) async -> Bool {
    let deadline = ContinuousClock.now.advanced(by: timeout)
    while !(await condition()) {
        guard ContinuousClock.now < deadline else {
            XCTFail("\(what) did not happen within \(timeout)", file: file, line: line)
            return false
        }
        // discipline-allow: test-fixed-sleep poll interval only; the wait ends when the condition holds or at the deadline
        try? await Task.sleep(for: .milliseconds(5))
    }
    return true
}
