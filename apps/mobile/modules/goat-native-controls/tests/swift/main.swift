import Foundation

final class Provider: PenDirectHintProvider, Sendable {
  func dialToken(nodeId: String) -> String { nodeId }
  func sharedHints(token: String, nodeId: String, noisePubB64: String) -> String { token }
  func observeShared(token: String, nodeId: String, noisePubB64: String, phonePubB64: String, winner: String, raced: String, refused: Bool) -> String { token }
  func completeShared(reservation: String, token: String, nodeId: String, noisePubB64: String, phonePubB64: String, answered: Bool, direct: String, relays: String) {}
  func forget(nodeId: String) throws {}
  func forgetStoredBefore(nodeId: String, atMs: Int64) throws {}
  func clear() throws {}
  func noteNetworkChanged() {}
}

let provider = Provider()
let registry = PenDirectHintOwnership()
precondition(registry.owner == .undecided)
precondition(registry.claimRust { throw CocoaError(.fileReadUnknown) } == nil)
precondition(registry.owner == .undecided)
precondition(registry.claimRust { provider } === provider)
precondition(registry.claimRust { fatalError("reopened") } === provider)
precondition(registry.resolveForGo() === provider)
precondition(registry.rustProvider === provider && registry.owner == .rust)
let go = PenDirectHintOwnership()
precondition(go.resolveForGo() == nil)
precondition(go.claimRust { fatalError("second writer") } == nil)
precondition(go.owner == .go && go.rustProvider == nil)

let concurrent = PenDirectHintOwnership()
let started = DispatchSemaphore(value: 0)
let resolving = DispatchSemaphore(value: 0)
let group = DispatchGroup()
DispatchQueue.global().async(group: group) {
  precondition(concurrent.claimRust {
    started.signal()
    precondition(resolving.wait(timeout: .now() + 5) == .success)
    return provider
  } === provider)
}
precondition(started.wait(timeout: .now() + 5) == .success)
resolving.signal()
precondition(concurrent.resolveForGo() === provider)
precondition(group.wait(timeout: .now() + 5) == .success)
print("PASS throwing make, claim-first, repeated claim, Go-first and concurrent resolution")
