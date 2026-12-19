import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Regression test for the parallel `swift test -j 4` SIGSEGV (signal 11) data race where
/// a test thread mutated `FakeNativeClientBridge.rpcResponder` (and other handler closures)
/// without holding `bridge.lock` while `refreshBotsAsync` concurrently read `rpcResponder`
/// from `sendRpcRequest`.
final class M3IntiOSTestBridgeThreadSafetyTests: XCTestCase {
    func testConcurrentResponderMutationAndRpcDispatchDoesNotCrash() async throws {
        let bridge = FakeNativeClientBridge()
        await withTaskGroup(of: Void.self) { group in
            for writer in 0..<4 {
                group.addTask {
                    for i in 0..<250 {
                        let tag = "w\(writer)-\(i)"
                        bridge.rpcResponder = { _, _ in (true, "{\"tag\":\"\(tag)\"}", nil) }
                        if i.isMultiple(of: 10) {
                            bridge.rpcResponder = nil
                        }
                    }
                }
            }
            for reader in 0..<4 {
                group.addTask {
                    for i in 0..<250 {
                        _ = try? bridge.sendRpcRequest(
                            socketID: "sock-\(reader)",
                            environmentID: "env-\(reader)",
                            method: "list_bots",
                            paramsJSON: "{}",
                            clientRequestID: "cid-\(reader)-\(i)",
                            timeoutMs: 1_000
                        )
                        _ = bridge.recordedRPCs.count
                    }
                }
            }
        }
        XCTAssertEqual(bridge.recordedRPCs.count, 1_000)
    }
}
