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

// discardUnclaimed (mobile Pen L3-A): deletes the file and its temporary siblings only while nobody owns them.
let hintDir = FileManager.default.temporaryDirectory.appendingPathComponent("pen-hint-discard-\(UUID().uuidString)")
try! FileManager.default.createDirectory(at: hintDir, withIntermediateDirectories: true)
defer { try? FileManager.default.removeItem(at: hintDir) }
let hintFile = hintDir.appendingPathComponent("goat-pen-direct-addrs.json")
func writeHintFiles() {
  for name in ["goat-pen-direct-addrs.json", ".direct-addrs-AbC", "other.json"] {
    try! Data("{}".utf8).write(to: hintDir.appendingPathComponent(name))
  }
}
writeHintFiles()
let unowned = PenDirectHintOwnership()
precondition(try! unowned.discardUnclaimed(path: hintFile.path))
precondition(!FileManager.default.fileExists(atPath: hintFile.path))
precondition(!FileManager.default.fileExists(atPath: hintDir.appendingPathComponent(".direct-addrs-AbC").path))
precondition(FileManager.default.fileExists(atPath: hintDir.appendingPathComponent("other.json").path))
precondition(try! unowned.discardUnclaimed(path: hintFile.path), "an absent file is already discarded")
precondition(unowned.owner == .undecided, "a discard never decides the owner")
precondition(unowned.claimRust { provider } === provider, "a later claim still works")
writeHintFiles()
precondition(try! !unowned.discardUnclaimed(path: hintFile.path), "a claimed file is never discarded")
precondition(FileManager.default.fileExists(atPath: hintFile.path))
let goOwned = PenDirectHintOwnership()
_ = goOwned.resolveForGo()
precondition(try! !goOwned.discardUnclaimed(path: hintFile.path))
precondition(FileManager.default.fileExists(atPath: hintFile.path))
print("PASS discardUnclaimed deletes only an unowned file and its temporary siblings")

// PenGoUse: the process record of Go Pen use the Go-free shell answers for JS (mobile Pen L1-E).
let use = PenGoUse()
precondition(!use.transportUsed && use.entries.isEmpty)
use.note("relayList", transport: false)
use.note("directAddrOwner", transport: false)
precondition(!use.transportUsed, "startup entries are not transport use")
use.note("dial", transport: true)
use.note("dial", transport: true)
precondition(use.transportUsed)
precondition(use.entries == ["relayList", "directAddrOwner", "dial x2"], "\(use.entries)")
print("PASS PenGoUse records entries in order and transport use")

// PenTailnet: the same addresses as pen/mobile magicnames.go isTailnetAddr.
precondition(PenTailnet.isTailnetAddress([100, 64, 0, 1]))
precondition(PenTailnet.isTailnetAddress([100, 127, 255, 254]))
precondition(!PenTailnet.isTailnetAddress([100, 63, 255, 255]))
precondition(!PenTailnet.isTailnetAddress([100, 128, 0, 0]))
precondition(!PenTailnet.isTailnetAddress([192, 168, 1, 2]))
let mapped: [UInt8] = [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xff, 0xff, 100, 100, 1, 2]
precondition(PenTailnet.isTailnetAddress(mapped), "IPv4-mapped tailnet address is unmapped")
let tailnet6: [UInt8] = [0xfd, 0x7a, 0x11, 0x5c, 0xa1, 0xe0, 0xab, 0xcd, 0, 0, 0, 0, 0, 0, 0, 1]
precondition(PenTailnet.isTailnetAddress(tailnet6))
var other6 = tailnet6
other6[5] = 0xe1
precondition(!PenTailnet.isTailnetAddress(other6))
precondition(!PenTailnet.isTailnetAddress([1, 2, 3]))
_ = PenTailnet.localTailnet()
print("PASS PenTailnet matches 100.64.0.0/10 and fd7a:115c:a1e0::/48, unmapping IPv4-mapped IPv6")

// PenShellListeners: one shell, many module instances; a module's teardown removes only its own listeners.
final class Seen: @unchecked Sendable {
  private let lock = NSLock()
  private var values: [String] = []
  func add(_ value: String) { lock.withLock { values.append(value) } }
  var all: [String] { lock.withLock { values } }
}
let fan = PenShellListeners<String>()
let first = Seen()
let second = Seen()
let firstToken = fan.add { first.add($0) }
let secondToken = fan.add { second.add($0) }
fan.emit("a")
fan.remove(firstToken)
fan.emit("b")
precondition(first.all == ["a"] && second.all == ["a", "b"], "\(first.all) \(second.all)")
precondition(fan.count == 1)
var removedInside = false
let selfRemoving = fan.add { _ in removedInside = true }
_ = fan.add { _ in fan.remove(selfRemoving) }
fan.emit("c")
precondition(removedInside && fan.count == 2, "a listener may remove another while events go out")
fan.remove(secondToken)
print("PASS PenShellListeners fan-out and per-module removal")
