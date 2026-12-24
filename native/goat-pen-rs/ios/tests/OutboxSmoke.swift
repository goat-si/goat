import Foundation

/// Swift 6 smoke proof for the offline outbox v3 (L2-D-wire, `PenOutboxRegistry` in crates/goat2-client-ffi/src/pen_outbox_ffi.rs)
/// against the real library, with the Go vectors of L2-CD-core. Run from the repository root by generate-bindings.sh --check.
extension SmokeMain {
  static func outboxSmoke() throws {
    let path = "crates/goat2-mobile-transport/tests/fixtures/svc_l2cd/go_vectors.json"
    let root = try JSONSerialization.jsonObject(with: Data(contentsOf: URL(fileURLWithPath: path))) as? [String: Any]
    guard let v = root?["outbox"] as? [String: Any] else {
      expect(false, "outbox vectors")
      return
    }
    func str(_ key: String) -> String { v[key] as? String ?? "" }
    func num(_ key: String) -> Double { (v[key] as? NSNumber)?.doubleValue ?? .nan }
    func b64url(_ data: Data) -> String {
      data.base64EncodedString().replacingOccurrences(of: "+", with: "-").replacingOccurrences(of: "/", with: "_")
        .replacingOccurrences(of: "=", with: "")
    }
    func hexB64(_ key: String) -> String {
      let hex = Array(str(key).utf8)
      var bytes = Data()
      var i = 0
      while i + 1 < hex.count {
        bytes.append(UInt8(String(decoding: hex[i...i + 1], as: UTF8.self), radix: 16) ?? 0)
        i += 2
      }
      return b64url(bytes)
    }
    func code<T>(_ body: () throws -> T) -> String {
      do {
        _ = try body()
        return "ok"
      } catch let PenOutboxError.Failed(code, _) {
        return code
      } catch {
        return "unexpected \(error)"
      }
    }
    let identity = "{\"noiseKey\":\"\(b64url(Data(repeating: 0xf8, count: 32)))\",\"signKey\":\"\(b64url(Data(repeating: 7, count: 32)))\"}"
    let t0 = num("t0")
    let registry = PenOutboxRegistry()

    // a new outbox: grant, approval, lease, ack, sealed export, restore
    let options = "{\"identity\":\(identity),\"deviceId\":\"\(str("deviceId"))\",\"hostNodeId\":\"\(str("hostNodeId"))\","
      + "\"recipientKey\":\"\(hexB64("phoneScalar"))\",\"hostSignPub\":\"\(hexB64("hostPub"))\"}"
    let box = Double(try registry.create(optionsJson: options))
    expect(code { try registry.enqueueApproval(handle: box, requestId: "s-1", payload: "e30", ttlMs: 60_000, nowMs: t0) }
      == "ERR_OFFLINE_NO_UPLINK_KEY", "no uplink key before the grant")
    let grant = try registry.openDownlinkJson(handle: box, envelope: hexB64("hostCrateGrant"), nowMs: t0 + 1)
    expect(grant.contains("\"kind\":2"), "grant opened: \(grant)")
    expect(try registry.uplinkEpoch(handle: box) == 1, "epoch 1")
    expect(try registry.enqueueApproval(handle: box, requestId: "s-1", payload: "e30", ttlMs: 60_000, nowMs: t0 + 2) == 1, "seq 1")
    expect(code { try registry.enqueueApproval(handle: box, requestId: "s-1", payload: "e30", ttlMs: 60_000, nowMs: t0 + 2) }
      == "ERR_OFFLINE_ALREADY_ANSWERED", "first reply wins")
    let lease = try JSONSerialization.jsonObject(
      with: Data(try registry.leaseJson(handle: box, max: 8, leaseMs: 30_000, nowMs: t0 + 3).utf8)) as? [String: Any]
    let token = lease?["token"] as? String ?? ""
    expect((lease?["items"] as? [Any])?.count == 1, "one leased approval")
    expect(try registry.ack(handle: box, token: token, seqCsv: "1", nowMs: t0 + 4) == 1, "acked")
    let dek = String(repeating: "ab", count: 32)
    let sealed = try registry.exportSealedState(handle: box, dekHex: dek)
    expect(registry.close(handle: box) && !registry.close(handle: box), "closed once")
    let again = Double(try registry.restore(sealed: sealed, dekHex: dek, identityJson: identity))
    expect(try registry.pendingCount(handle: again) == 0 && registry.openCount() == 1, "restored empty queue")
    expect(code { try registry.pendingCount(handle: box) } == "ERR_OFFLINE_HANDLE", "a closed handle is gone")

    // Go's sealed state: restore, the fail-closed codes, revoke
    let goSealed = hexB64("sealedState")
    let go = Double(try registry.restore(sealed: goSealed, dekHex: str("dek"), identityJson: identity))
    expect(try registry.pendingCount(handle: go) == 2 && registry.uplinkEpoch(handle: go) == 2, "go state restored")
    expect(code { try registry.restore(sealed: goSealed, dekHex: dek, identityJson: identity) } == "ERR_SEALED_KEY_LOST",
      "a wrong data key is a lost key")
    expect(code { try registry.restore(sealed: goSealed, dekHex: str("dek"), identityJson: "{}") } == "ERR_OFFLINE_INVALID",
      "a bad identity is not a lost key")
    let tombstone = try registry.revoke(handle: go, reason: str("tombstoneReason"), nowMs: num("tombstoneAtMs"))
    expect(tombstone == str("tombstone"), "Go's tombstone bytes: \(tombstone)")
    expect(code { try registry.leaseJson(handle: go, max: 1, leaseMs: 1, nowMs: t0) } == "ERR_OFFLINE_REVOKED", "revoked")
    expect(registry.closeAll() == 2 && registry.openCount() == 0, "closeAll drops every outbox")
    print("smoke: outbox ok")
  }
}
