import Foundation

/// Swift 6 smoke proof for the sleep ingress FFI (L2-C-wire, crates/goat2-client-ffi/src/pen_sleep_ffi.rs) against the
/// real compiled library: version, module owners, create, a signed envelope sealed to the handle, the nodeId-checked
/// pin, open, drain reserve/rollback/commit, withdraw, export/restore, owner close and the typed errors native maps to
/// JS codes.
extension SmokeMain {
  static func sleepIngressSmoke() throws {
    func b64url(_ data: Data) -> String {
      data.base64EncodedString().replacingOccurrences(of: "+", with: "-").replacingOccurrences(of: "/", with: "_")
        .replacingOccurrences(of: "=", with: "")
    }
    func text(_ value: String) -> String? {
      var base = value.replacingOccurrences(of: "-", with: "+").replacingOccurrences(of: "_", with: "/")
      base += String(repeating: "=", count: (4 - base.count % 4) % 4)
      return Data(base64Encoded: base).flatMap { String(data: $0, encoding: .utf8) }
    }
    func items(_ json: String) -> [String] {
      guard let data = json.data(using: .utf8),
        let object = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
        let list = object["items"] as? [String] else { return [] }
      return list.compactMap(text)
    }

    expect(penSleepFfiVersion() == 1, "sleep FFI version is 1 (GoatPenRs.Sleep.version())")
    let owner = try penSleepOwnerOpen()
    let created = try penSleepCreate(owner: owner, maxDepth: 64, maxPayload: 16384)
    expect(!created.handleId.isEmpty && !created.privateKey.isEmpty, "create returns a handle and its key")

    // The sender: the Go conformance vector pen/conformance-vectors/05-identity-login.json phoneFromNoiseKey (noise key
    // 0x7a x 32 and the nodeId and Ed25519 key Go derives from it), so sealing with it also checks Rust's derivation.
    let senderNoise = b64url(Data(repeating: 0x7a, count: 32))
    let sender = (nodeId: "36fkfqkovnvsdtyftii455b2ty", signPub: "FeODgH1Mp-OPwwJK5mMFPq9Jjgdbu2UNrSKmCN8qNYI")
    do {
      try penSleepPinSender(owner: owner, handleId: created.handleId, nodeId: "aaaaaaaaaaaaaaaaaaaaaaaaaa", signPubB64: sender.signPub)
      expect(false, "a nodeId that is not the hash of the key must not pin")
    } catch let PenSleepError.Refused(message) {
      expect(message.contains("nodeId"), "mismatched pin is refused: \(message)")
    }
    try penSleepPinSender(owner: owner, handleId: created.handleId, nodeId: sender.nodeId, signPubB64: sender.signPub)

    let seal = { (value: String) throws -> String in
      try penSleepSealSigned(recipientPubB64: created.publicKey, noiseKeyB64: senderNoise, plaintextB64: b64url(Data(value.utf8)))
    }
    let opened = try penSleepOpen(owner: owner, handleId: created.handleId, envelopeB64: try seal("hello"))
    expect(text(opened) == "hello", "a signed envelope opens")

    _ = try penSleepEnqueue(owner: owner, handleId: created.handleId, envelopeB64: try seal("a"))
    let stale = try penSleepEnqueue(owner: owner, handleId: created.handleId, envelopeB64: try seal("b"))
    expect(try penSleepWithdraw(owner: owner, handleId: created.handleId, seq: stale), "a stale enqueue is withdrawn")
    let first = try penSleepDrain(owner: owner, handleId: created.handleId)
    expect(items(first.json) == ["a"], "drain returns the queued item")
    expect(try penSleepSettleDrain(owner: owner, handleId: created.handleId, token: first.token, commit: false), "rollback")
    let again = try penSleepDrain(owner: owner, handleId: created.handleId)
    expect(items(again.json) == ["a"], "a rolled back drain is delivered again")
    expect(try penSleepSettleDrain(owner: owner, handleId: created.handleId, token: again.token, commit: true), "commit")

    let state = try penSleepExportState(owner: owner, handleId: created.handleId)
    let restored = try penSleepRestore(owner: owner, stateB64: state, maxDepth: 64, maxPayload: 16384)
    expect(restored.publicKey == created.publicKey, "export/restore keeps the key")

    let other = try penSleepOwnerOpen()
    do {
      _ = try penSleepExportState(owner: other, handleId: created.handleId)
      expect(false, "another owner must not reach the handle")
    } catch PenSleepError.UnknownHandle {}
    expect(try penSleepOwnerClose(owner: owner) == 2, "closing the owner stops both handles")
    do {
      _ = try penSleepCreate(owner: owner, maxDepth: 1, maxPayload: 1)
      expect(false, "a closed owner creates nothing")
    } catch PenSleepError.Stopped {}
    _ = try penSleepOwnerClose(owner: other)
  }
}
