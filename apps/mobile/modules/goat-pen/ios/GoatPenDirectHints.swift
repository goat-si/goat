import Foundation
import GoatNativeControls
import GoatPen

/// Registration is lazy. Only the first hint use commits the process to a writer. GoatPen installs the adapter right
/// before its first Go hint use (ensureDirectAddrOwner), once per process.
final class GoatPenDirectHints: NSObject, PenbridgeDirectAddrOwnerProtocol {
  private static let installed: Void = {
    PenGoUse.shared.note("directAddrOwner", transport: false)
    PenbridgeSetDirectAddrOwner(GoatPenDirectHints())
  }()

  static func installOnce() {
    _ = installed
  }

  func cacheFilePath() -> String { PenDirectHintOwnership.shared.cacheFilePath ?? "" }

  func rustStore() -> PenbridgeDirectAddrStoreProtocol? {
    PenDirectHintOwnership.shared.resolveForGo().map(Store.init)
  }

  private final class Store: NSObject, PenbridgeDirectAddrStoreProtocol {
    let provider: PenDirectHintProvider
    init(_ provider: PenDirectHintProvider) { self.provider = provider }

    func dialToken(_ nodeID: String?) -> String { provider.dialToken(nodeId: nodeID ?? "") }
    func sharedHints(_ token: String?, nodeID: String?, noisePub: String?) -> String {
      provider.sharedHints(token: token ?? "", nodeId: nodeID ?? "", noisePubB64: noisePub ?? "")
    }
    func observeShared(_ token: String?, nodeID: String?, noisePub: String?, phone: String?, winner: String?, raced: String?, refused: Bool) -> String {
      provider.observeShared(token: token ?? "", nodeId: nodeID ?? "", noisePubB64: noisePub ?? "",
        phonePubB64: phone ?? "", winner: winner ?? "", raced: raced ?? "", refused: refused)
    }
    func completeShared(_ reservation: String?, token: String?, nodeID: String?, noisePub: String?, phone: String?, answered: Bool, direct: String?, relays: String?) {
      provider.completeShared(reservation: reservation ?? "", token: token ?? "", nodeId: nodeID ?? "",
        noisePubB64: noisePub ?? "", phonePubB64: phone ?? "", answered: answered, direct: direct ?? "", relays: relays ?? "")
    }
    func forget(_ nodeID: String?) { cleanup { try provider.forget(nodeId: nodeID ?? "") } }
    func forgetStored(before nodeID: String?, atMs: Int64) {
      cleanup { try provider.forgetStoredBefore(nodeId: nodeID ?? "", atMs: atMs) }
    }
    func clear() { cleanup { try provider.clear() } }

    // gomobile callbacks have no error return. JS calls the throwing provider directly for durable cleanup.
    private func cleanup(_ work: () throws -> Void) {
      do { try work() } catch { NSLog("GoatPen direct hint cleanup could not be persisted") }
    }
  }
}
