// Sealed pushes, "goat.push.seal.v1": the phone's half. The wire format and every derivation string are those of
// crates/goat2-contracts/src/sealed_push.rs; both read tests/fixtures/sealed_push_vectors_v1.json.
//
// The files of this folder are compiled into the app and into the notification service extension, so they use nothing
// but system frameworks.

import CryptoKit
import Foundation

enum SealedPushOp: String, Codable, Sendable {
    case alert, clear
}

/// What the relay carried: readable by anyone, trusted by nobody until it opens.
struct SealedPushEnvelope: Equatable, Sendable {
    /// The userInfo member it travels in.
    static let userInfoKey = "goat_seal"
    static let maxCiphertextCharacters = 2752

    var version: Int
    var kid: String
    var epoch: UInt32
    var sequence: UInt64
    var op: SealedPushOp
    var collapseToken: String
    var ciphertext: String

    init(version: Int = 1, kid: String, epoch: UInt32, sequence: UInt64, op: SealedPushOp, collapseToken: String, ciphertext: String) {
        self.version = version
        self.kid = kid
        self.epoch = epoch
        self.sequence = sequence
        self.op = op
        self.collapseToken = collapseToken
        self.ciphertext = ciphertext
    }

    /// Nil when a push carries no envelope or one that cannot be read.
    init?(userInfo: [AnyHashable: Any]) {
        guard let seal = userInfo[Self.userInfoKey] as? [String: Any],
              let version = seal["v"] as? Int,
              let kid = seal["kid"] as? String,
              let epoch = (seal["ep"] as? NSNumber).flatMap({ UInt32(exactly: $0) }),
              let sequence = (seal["seq"] as? NSNumber).flatMap({ UInt64(exactly: $0) }),
              let op = (seal["op"] as? String).flatMap(SealedPushOp.init(rawValue:)),
              let collapseToken = seal["c"] as? String,
              let ciphertext = seal["ct"] as? String, ciphertext.utf8.count <= Self.maxCiphertextCharacters
        else { return nil }
        self.init(version: version, kid: kid, epoch: epoch, sequence: sequence, op: op, collapseToken: collapseToken, ciphertext: ciphertext)
    }

    static func isPresent(in userInfo: [AnyHashable: Any]) -> Bool { userInfo[userInfoKey] != nil }
}

/// The sealed plaintext. Unknown members are refused: a change of meaning needs a new version.
struct SealedPushPayload: Decodable, Equatable, Sendable {
    let v: Int
    let op: SealedPushOp
    let eventId: String
    let kind: String
    let structuralKey: String
    let environmentId: String
    let threadId: String
    let botId: String?
    let requestId: String?
    let title: String?
    let subtitle: String?
    let body: String?
    let detail: String?
    let bodyCut: Bool?
    let badgeCount: Int?
    let tsMs: Int64
    let ttlSec: Int64

    private static let members: Set<String> = [
        "v", "op", "eventId", "kind", "structuralKey", "environmentId", "threadId", "botId", "requestId",
        "title", "subtitle", "body", "detail", "bodyCut", "badgeCount", "tsMs", "ttlSec",
    ]

    static func read(_ data: Data) -> SealedPushPayload? {
        guard let object = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
              members.isSuperset(of: object.keys),
              let payload = try? JSONDecoder().decode(SealedPushPayload.self, from: data),
              payload.isValid
        else { return nil }
        return payload
    }

    private var isValid: Bool {
        func id(_ s: String) -> Bool {
            !s.isEmpty && s.utf8.count <= 256 && !s.unicodeScalars.contains { $0.properties.generalCategory == .control }
        }
        func text(_ s: String?, _ max: Int) -> Bool { (s?.utf8.count ?? 0) <= max }
        return v == 1 && [eventId, kind, environmentId, threadId].allSatisfy(id) && [botId, requestId, detail].allSatisfy { $0.map(id) ?? true }
            && SealedPushKeys.isValid(structuralKey)
            && structuralKey.hasPrefix(SealedPushKeys.environmentPart(environmentId) + "/")
            && text(title, 120) && text(subtitle, 120) && text(body, 240)
            && (badgeCount.map { (0...1_000_000).contains($0) } ?? true)
            && tsMs > 0 && (1...Int64(UInt32.max)).contains(ttlSec)
            && (op == .alert || (title == nil && subtitle == nil && body == nil && detail == nil && bodyCut != true))
    }
}

/// Structural keys name what an alert is about: env:E/thr:T, env:E/thr:T/req:R or env:E/bot:B/thr:T.
enum SealedPushKeys {
    static func isValid(_ key: String) -> Bool {
        (1...256).contains(key.utf8.count) && key.utf8.allSatisfy { isWord($0) || $0 == UInt8(ascii: ":") || $0 == UInt8(ascii: "/") }
    }

    static func environmentPart(_ id: String) -> String { "env:" + component(id) }

    /// The key of an alert, as the computer builds it.
    static func of(environment: String, kind: String, thread: String, bot: String?, request: String?) -> String {
        let base = environmentPart(environment), thr = "/thr:" + component(thread)
        if kind == "needs_you", let request { return base + thr + "/req:" + component(request) }
        if kind == "bot_reply", let bot { return base + "/bot:" + component(bot) + thr }
        return base + thr
    }

    /// The thread's own key; clearing it clears every alert of the thread.
    static func threadLevel(_ key: String) -> String {
        let parts = key.split(separator: "/")
        guard let env = parts.first(where: { $0.hasPrefix("env:") }), let thread = parts.first(where: { $0.hasPrefix("thr:") }) else { return key }
        return "\(env)/\(thread)"
    }

    static func clear(_ cleared: String, covers alert: String) -> Bool { cleared == alert || cleared == threadLevel(alert) }

    private static func component(_ id: String) -> String {
        let fits = (1...72).contains(id.utf8.count) && !id.hasPrefix("h.") && id.utf8.allSatisfy(isWord)
        return fits ? id : "h." + SHA256.hash(data: Data(id.utf8)).prefix(16).hex
    }

    private static func isWord(_ c: UInt8) -> Bool {
        switch c {
        case UInt8(ascii: "a")...UInt8(ascii: "z"), UInt8(ascii: "A")...UInt8(ascii: "Z"), UInt8(ascii: "0")...UInt8(ascii: "9"),
             UInt8(ascii: "."), UInt8(ascii: "_"), UInt8(ascii: "-"): true
        default: false
        }
    }
}

enum SealedPushError: Error, Equatable {
    case key, envelope, authentication, payload
}

/// A key one paired computer seals this phone's pushes with, and the address it is good for.
struct SealedPushKey: Codable, Equatable, Sendable {
    let accountID: String
    let deviceID: String
    /// The computer's own environment id, as its payloads carry it.
    let environmentID: String
    /// The id this app keeps the computer under.
    let pairedAs: String
    let epoch: UInt32
    let root: Data

    var kid: String { Data(SHA256.hash(data: Self.domain("kid") + root).prefix(16)).base64URL }

    private static func domain(_ name: String) -> Data { Data("goat.push.seal.v1.\(name)\0".utf8) }

    func collapseToken(_ structuralKey: String) -> String {
        SHA256.hash(data: Self.domain("collapse") + root + Data([0]) + Data(structuralKey.utf8)).prefix(16).hex
    }

    var salt: Data { Data(SHA256.hash(data: Self.domain("salt") + Data(accountID.utf8) + Data([0]) + Data(deviceID.utf8))) }

    func derive(epoch: UInt32, sequence: UInt64) -> (content: SymmetricKey, nonce: Data) {
        let counter = withUnsafeBytes(of: epoch.bigEndian) { Data($0) } + withUnsafeBytes(of: sequence.bigEndian) { Data($0) }
        let extracted = HKDF<SHA256>.extract(inputKeyMaterial: SymmetricKey(data: root), salt: salt)
        let content = HKDF<SHA256>.expand(pseudoRandomKey: extracted, info: Self.domain("cek") + counter, outputByteCount: 32)
        let nonce = HKDF<SHA256>.expand(pseudoRandomKey: extracted, info: Self.domain("nonce") + counter, outputByteCount: 12)
        return (content, nonce.withUnsafeBytes { Data($0) })
    }

    func associatedData(_ e: SealedPushEnvelope) -> Data {
        let fields = [accountID, deviceID, String(e.epoch), String(e.sequence), e.op.rawValue, e.collapseToken]
        return Self.domain("aad") + Data(fields.joined(separator: "\0").utf8)
    }

    /// The authenticated plaintext, before it is read as a payload.
    func openBytes(_ e: SealedPushEnvelope) throws -> Data {
        guard e.version == 1, e.kid == kid, e.epoch == epoch else { throw SealedPushError.key }
        guard let data = Data(base64URL: e.ciphertext), data.count > 16, data.count <= 2048 + 16 else { throw SealedPushError.envelope }
        let (content, nonce) = derive(epoch: e.epoch, sequence: e.sequence)
        do {
            let box = try AES.GCM.SealedBox(nonce: AES.GCM.Nonce(data: nonce), ciphertext: data.dropLast(16), tag: data.suffix(16))
            return try AES.GCM.open(box, using: content, authenticating: associatedData(e))
        } catch { throw SealedPushError.authentication }
    }

    /// The payload, when it authenticates and says what its envelope says, from the computer this key belongs to: one
    /// computer cannot speak for another.
    func open(_ e: SealedPushEnvelope) throws -> SealedPushPayload {
        guard let payload = SealedPushPayload.read(try openBytes(e)), payload.op == e.op, payload.environmentId == environmentID,
              collapseToken(payload.structuralKey) == e.collapseToken
        else { throw SealedPushError.payload }
        return payload
    }
}

extension Sequence<UInt8> {
    var hex: String {
        reduce(into: "") { out, byte in
            out += byte < 16 ? "0" : ""
            out += String(byte, radix: 16)
        }
    }
}

extension Data {
    /// base64url without padding.
    var base64URL: String {
        base64EncodedString().replacingOccurrences(of: "+", with: "-").replacingOccurrences(of: "/", with: "_").replacingOccurrences(of: "=", with: "")
    }

    init?(base64URL text: String) {
        guard !text.contains(where: { "+/=".contains($0) }) else { return nil }
        let standard = text.replacingOccurrences(of: "-", with: "+").replacingOccurrences(of: "_", with: "/")
        self.init(base64Encoded: standard + String(repeating: "=", count: (4 - standard.count % 4) % 4))
    }
}
