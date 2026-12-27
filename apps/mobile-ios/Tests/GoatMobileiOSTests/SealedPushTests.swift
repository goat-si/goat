import CryptoKit
import UserNotifications
import XCTest
@testable import GoatMobileiOSCore

/// The phone's half of goat.push.seal.v1, held to the fixture the host, both relays and Android use.
final class SealedPushTests: XCTestCase {
    private struct Fixture: Decodable {
        struct Vector: Decodable {
            let name, ikmHex, accountId, deviceId, op, structuralKey, kid, saltHex, cekHex, nonceHex, aadHex, collapseToken, ct: String
            let keyEpoch: UInt32, seq: UInt64, plaintext: String?, plaintextBytes: Int?
        }
        struct Tampered: Decodable {
            struct Change: Decodable { let accountId, deviceId, op, collapseToken, kid, ct: String?; let seq: UInt64?, keyEpoch: UInt32? }
            let name: String, change: Change
        }
        struct Trace: Decodable {
            struct Step: Decodable { let seq: UInt64, verdict: String, highestSeq: UInt64, windowBitmapHex: String }
            let name: String, steps: [Step]
        }
        let vectors, boundaries: [Vector], tampered: [Tampered], replayTraces: [Trace]
    }

    private final class MemoryKeys: SealedPushKeyStoring, @unchecked Sendable {
        var stored: [String: SealedPushKey] = [:]
        var locked = false
        func all() -> [SealedPushKey]? { locked ? nil : Array(stored.values) }
        func key(_ kid: String) -> SealedPushKey? { locked ? nil : stored[kid] }
        func save(_ key: SealedPushKey) -> Bool { stored[key.kid] = key; return !locked }
        func remove(_ kid: String) { stored[kid] = nil }
    }

    private var folder: URL!
    private var suite = ""

    override func setUpWithError() throws {
        folder = FileManager.default.temporaryDirectory.appendingPathComponent("sealed-push-\(UUID().uuidString)")
        suite = "sealed-push-tests-\(UUID().uuidString)"
    }

    override func tearDown() {
        try? FileManager.default.removeItem(at: folder)
        UserDefaults().removePersistentDomain(forName: suite)
    }

    private func fixture() throws -> Fixture {
        let root = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
            .deletingLastPathComponent().deletingLastPathComponent()
        return try JSONDecoder().decode(Fixture.self, from: Data(contentsOf: root.appendingPathComponent("crates/goat2-contracts/tests/fixtures/sealed_push_vectors_v1.json")))
    }

    private func bytes(_ hex: String) -> Data {
        var out = Data(), rest = Substring(hex)
        while !rest.isEmpty { out.append(UInt8(rest.prefix(2), radix: 16)!); rest = rest.dropFirst(2) }
        return out
    }

    private func key(_ v: Fixture.Vector, account: String? = nil, device: String? = nil, epoch: UInt32? = nil, environment: String = "env_1") -> SealedPushKey {
        SealedPushKey(accountID: account ?? v.accountId, deviceID: device ?? v.deviceId, environmentID: environment, pairedAs: "mac",
                      epoch: epoch ?? v.keyEpoch, root: bytes(v.ikmHex))
    }

    private func envelope(_ v: Fixture.Vector, _ change: Fixture.Tampered.Change? = nil) -> SealedPushEnvelope {
        SealedPushEnvelope(kid: change?.kid ?? v.kid, epoch: change?.keyEpoch ?? v.keyEpoch, sequence: change?.seq ?? v.seq,
                           op: SealedPushOp(rawValue: change?.op ?? v.op)!, collapseToken: change?.collapseToken ?? v.collapseToken, ciphertext: change?.ct ?? v.ct)
    }

    /// Seals as the host does, for payloads the fixture has none of.
    private func seal(_ payload: [String: Any], with key: SealedPushKey, sequence: UInt64) throws -> [String: Any] {
        let structuralKey = payload["structuralKey"] as! String
        var e = SealedPushEnvelope(kid: key.kid, epoch: key.epoch, sequence: sequence, op: SealedPushOp(rawValue: payload["op"] as! String)!,
                                   collapseToken: key.collapseToken(structuralKey), ciphertext: "")
        let (content, nonce) = key.derive(epoch: key.epoch, sequence: sequence)
        let box = try AES.GCM.seal(JSONSerialization.data(withJSONObject: payload), using: content, nonce: AES.GCM.Nonce(data: nonce), authenticating: key.associatedData(e))
        e.ciphertext = (box.ciphertext + box.tag).base64URL
        return userInfo(e)
    }

    private func userInfo(_ e: SealedPushEnvelope) -> [String: Any] {
        ["aps": ["mutable-content": 1], "goat_seal": ["v": e.version, "kid": e.kid, "ep": e.epoch, "seq": e.sequence, "op": e.op.rawValue, "c": e.collapseToken, "ct": e.ciphertext] as [String: Any]]
    }

    private func payload(_ op: String, _ structuralKey: String, kind: String = "needs_you", ts: Int64 = 1_797_925_200_000) -> [String: Any] {
        var p: [String: Any] = ["v": 1, "op": op, "eventId": "ev", "kind": op == "clear" ? "dismiss" : kind, "structuralKey": structuralKey,
                                "environmentId": "env_1", "threadId": "thr_abc", "tsMs": ts, "ttlSec": 3600, "badgeCount": 4]
        if op == "alert" { p["title"] = "Deploy"; p["body"] = "Ship build 42?"; p["requestId"] = "req_42" }
        return p
    }

    private func storage(_ keys: MemoryKeys = MemoryKeys()) -> SealedPushStorage {
        SealedPushStorage(keys: keys, ledgers: SealedPushLedgerStore(directory: folder, lockTimeout: 0.2), defaultsSuite: suite)
    }

    private static let iosRoot = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()

    private func catalog(_ path: String) throws -> [String: [String: String]] {
        struct Catalog: Decodable {
            struct Entry: Decodable { struct Text: Decodable { struct Unit: Decodable { let value: String }; let stringUnit: Unit? }; let localizations: [String: Text]? }
            let strings: [String: Entry]
        }
        return try JSONDecoder().decode(Catalog.self, from: Data(contentsOf: Self.iosRoot.appendingPathComponent(path))).strings
            .mapValues { ($0.localizations ?? [:]).compactMapValues { $0.stringUnit?.value } }
    }

    private func words(_ language: String) throws -> (String) -> String {
        let all = try catalog("Extensions/NotificationService/Localizable.xcstrings")
        return { all[$0]?[language] ?? $0 }
    }

    private func original(_ info: [String: Any]) -> UNNotificationContent {
        let c = UNMutableNotificationContent()
        c.title = "GOAT"; c.body = "New notification"; c.userInfo = info
        return c
    }

    func testAPushWithoutAnEnvelopeIsSaidInThePhonesLanguage() throws {
        let c = UNMutableNotificationContent()
        c.title = "GOAT"; c.body = "Needs your attention"; c.threadIdentifier = "env_1:thr_1"; c.badge = 3
        for (kind, korean, english) in [
            ("bot_reply", "새 답장이 있어요", "New reply"), ("needs_you", "확인이 필요해요", "Needs you"),
            ("turn_completed", "새 결과가 있어요", "New result"), ("turn_failed", "중단된 작업이 있어요", "A task stopped"),
        ] {
            c.userInfo = ["v": 1, "kind": kind, "eventId": "ev", "threadId": "thr_1", "environmentId": "env_1"]
            for (language, body) in [("ko", korean), ("en", english)] {
                let shown = SealedPushContent.unsealed(c, words: try words(language))
                XCTAssertEqual([shown.title, shown.subtitle, shown.body], ["GOAT", "", body], kind)
                XCTAssertEqual(shown.threadIdentifier, "env_1:thr_1")
                XCTAssertEqual(shown.badge, 3)
                XCTAssertEqual(shown.userInfo["threadId"] as? String, "thr_1", "a tap still opens the conversation")
                XCTAssertEqual(shown.interruptionLevel, kind == "needs_you" ? .timeSensitive : .active)
                XCTAssertTrue(["GOAT_UPDATE", "needs_you"].contains(shown.categoryIdentifier), "no buttons")
            }
            c.userInfo = ["v": 1, "kind": kind, "eventId": "ev"]
            XCTAssertTrue(["GOAT_UPDATE", "needs_you"].contains(SealedPushContent.unsealed(c, words: try words("en")).categoryIdentifier), "\(kind) without ids")
            let burst = SealedPushContent.unsealed(c, quietBurst: { true }, words: try words("en"))
            XCTAssertEqual(burst.sound == nil, kind != "needs_you", kind)
        }
        c.userInfo = ["kind": "something_new"]
        let unknown = SealedPushContent.unsealed(c, words: try words("ko"))
        XCTAssertEqual(unknown.title, "GOAT")
        XCTAssertEqual(unknown.body, try words("ko")("phone_alert_hidden_unopened"), "an unknown kind fails closed to neutral")
        XCTAssertEqual(unknown.categoryIdentifier, "")
    }

    func testVectorsDeriveAndOpen() throws {
        let f = try fixture()
        XCTAssertEqual(f.vectors.count, 2)
        for v in f.vectors + f.boundaries {
            let k = key(v), e = envelope(v), derived = k.derive(epoch: v.keyEpoch, sequence: v.seq)
            XCTAssertEqual(k.kid, v.kid, v.name)
            XCTAssertEqual(k.salt.hex, v.saltHex, v.name)
            XCTAssertEqual(derived.content.withUnsafeBytes { Data($0) }.hex, v.cekHex, v.name)
            XCTAssertEqual(derived.nonce.hex, v.nonceHex, v.name)
            XCTAssertEqual(k.associatedData(e).hex, v.aadHex, v.name)
            XCTAssertEqual(k.collapseToken(v.structuralKey), v.collapseToken, v.name)
            if let plaintext = v.plaintext {
                XCTAssertEqual(String(decoding: try k.openBytes(e), as: UTF8.self), plaintext, v.name)
                XCTAssertEqual(try k.open(e).structuralKey, v.structuralKey, v.name)
            }
        }
        let ok = try XCTUnwrap(f.boundaries.first { $0.plaintextBytes == 2048 })
        XCTAssertEqual(try key(ok).openBytes(envelope(ok)).count, 2048)
        let long = try XCTUnwrap(f.boundaries.first { $0.plaintextBytes == 2049 })
        XCTAssertThrowsError(try key(long).openBytes(envelope(long))) { XCTAssertEqual($0 as? SealedPushError, .envelope) }
    }

    func testAChangedEnvelopeDoesNotOpenAndLeavesTheLedgerAlone() throws {
        let f = try fixture(), v = f.vectors[0]
        XCTAssertEqual(f.tampered.count, 9)
        for t in f.tampered {
            let k = key(v, account: t.change.accountId, device: t.change.deviceId)
            XCTAssertThrowsError(try k.open(envelope(v, t.change)), t.name)
        }
        XCTAssertThrowsError(try key(v, environment: "env_2").open(envelope(v))) { XCTAssertEqual($0 as? SealedPushError, .payload) }

        let keys = MemoryKeys(), s = storage(keys), k = key(v)
        keys.stored[k.kid] = k
        XCTAssertTrue(s.ledgers.create(k.kid))
        let p = SealedPushProcessor(storage: s, nowMs: { 1_797_925_200_000 })
        let bad = try XCTUnwrap(f.tampered.first { $0.name == "tampered_ciphertext" })
        XCTAssertEqual(p.process(userInfo(envelope(v, bad.change))), .unopened)
        XCTAssertEqual(s.ledgers.update(k.kid) { $0 }, SealedPushLedger())
        guard case .show = p.process(userInfo(envelope(v))) else { return XCTFail("the untouched envelope opens") }
        XCTAssertEqual(p.process(userInfo(envelope(v))), .notNews, "a replay")
    }

    func testReplayTracesSurviveEveryReload() throws {
        for trace in try fixture().replayTraces {
            var window = SealedPushReplayWindow()
            for step in trace.steps {
                XCTAssertEqual(window.take(step.seq).rawValue, step.verdict, "\(trace.name) \(step.seq)")
                window = try JSONDecoder().decode(SealedPushReplayWindow.self, from: JSONEncoder().encode(window))
                XCTAssertEqual(window.highest, step.highestSeq, trace.name)
                XCTAssertEqual(window.bitmap, UInt128(step.windowBitmapHex, radix: 16), trace.name)
            }
        }
    }

    func testAClearCoversItsThreadAndStopsAnOlderAlert() throws {
        let v = try fixture().vectors[0], k = key(v), keys = MemoryKeys(), s = storage(keys)
        keys.stored[k.kid] = k
        XCTAssertTrue(s.ledgers.create(k.kid))
        let p = SealedPushProcessor(storage: s, nowMs: { 1_797_925_200_000 })
        let request = "env:env_1/thr:thr_abc/req:req_42", thread = "env:env_1/thr:thr_abc"
        let late = try seal(payload("alert", request), with: k, sequence: 5)
        guard case .clear(let cleared) = p.process(try seal(payload("clear", thread), with: k, sequence: 6)) else { return XCTFail("clear") }
        XCTAssertEqual(p.process(late), .notNews)
        guard case .show = p.process(try seal(payload("alert", request), with: k, sequence: 7)) else { return XCTFail("a newer alert shows") }
        let stale = try seal(payload("alert", request, ts: 1_797_925_200_000 - 3_600_000 - 600_001), with: k, sequence: 8)
        XCTAssertEqual(p.process(stale), .notNews)

        let token = k.collapseToken(thread), sent = Date(timeIntervalSince1970: 1_797_925_200)
        let clear = SealedPushClear(payload: cleared, envelope: try XCTUnwrap(SealedPushEnvelope(userInfo: seal(payload("clear", thread), with: k, sequence: 6))), pairedAs: "mac")
        func sealed(_ key: String, _ sequence: UInt64, kid: String? = nil) -> [String: Any] {
            [SealedPushContent.structuralKeyMember: key, "goat_seal": ["kid": kid ?? k.kid, "seq": sequence, "c": "x"] as [String: Any]]
        }
        for (info, seconds, gone) in [
            (sealed(request, 5), 60.0, true), (sealed(request, 7), -60, false),
            (sealed(request, 9, kid: "older"), -1, true), (sealed(request, 1, kid: "newer"), 1, false),
            (["goat_seal": ["kid": k.kid, "seq": 7, "c": token] as [String: Any]], -1, false),
        ] as [([String: Any], Double, Bool)] {
            XCTAssertEqual(clear.removes(info, deliveredAt: sent.addingTimeInterval(seconds)), gone, "a late clear and \(info)")
        }
        for (info, gone) in [
            ([SealedPushContent.structuralKeyMember: request], true),
            ([SealedPushContent.structuralKeyMember: "env:env_1/bot:main/thr:thr_abc"], true),
            ([SealedPushContent.structuralKeyMember: "env:env_1/thr:thr_other"], false),
            ([SealedPushContent.structuralKeyMember: "env:env_2/thr:thr_abc"], false),
            (["goat_seal": ["kid": k.kid, "c": token]], true),
            (["goat_seal": ["kid": k.kid, "c": k.collapseToken(request)]], false),
            (["threadId": "thr_abc"], false),
        ] as [([String: Any], Bool)] {
            XCTAssertEqual(clear.removes(info, deliveredAt: sent), gone, "\(info)")
        }

        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        let now = Int64(Date().timeIntervalSince1970 * 1000)
        let opened = SealedPushProvisioner(storage: s, defaults: defaults).openClear(try seal(payload("clear", thread, ts: now), with: k, sequence: 20))
        XCTAssertEqual(opened?.pairedAs, "mac", "the badge is counted under the paired id")
        XCTAssertEqual(opened?.payload.environmentId, "env_1")
    }

    func testWithoutAKeyOrLedgerTheNeutralAlertStays() throws {
        let v = try fixture().vectors[0], k = key(v), keys = MemoryKeys(), s = storage(keys), info = userInfo(envelope(v))
        let p = SealedPushProcessor(storage: s, nowMs: { 1_797_925_200_000 })
        XCTAssertEqual(p.process(info), .unopened, "no key")
        keys.stored[k.kid] = k
        XCTAssertEqual(p.process(info), .unopened, "no ledger")
        XCTAssertTrue(s.ledgers.create(k.kid))
        keys.locked = true
        XCTAssertEqual(p.process(info), .unopened, "locked keychain")
        keys.locked = false
        XCTAssertEqual(p.process(["goat_seal": ["v": 1]]), .unopened, "malformed")

        let shown = SealedPushContent.content(for: .unopened, original: original(info), privacy: .full, words: try words("en"))
        XCTAssertEqual([shown.title, shown.body], ["GOAT", "New notification"])
        XCTAssertNotNil(shown.sound)
        XCTAssertEqual(Set(shown.userInfo.keys), ["goat_seal"], "no routing")
        XCTAssertNil((shown.userInfo["goat_seal"] as? [String: Any])?["ct"])
        XCTAssertNil(SealedPushContent.content(for: .notNews, original: original(info), privacy: .full, words: try words("en")).sound)
    }

    func testAnotherProcessHoldingTheLockIsAFailure() throws {
        let s = storage()
        XCTAssertTrue(s.ledgers.create("k"))
        let fd = open(folder.appendingPathComponent("ledgers.lock").path, O_RDWR)
        defer { close(fd) }
        XCTAssertEqual(flock(fd, LOCK_EX), 0)
        XCTAssertNil(s.ledgers.update("k") { $0 })
        XCTAssertEqual(flock(fd, LOCK_UN), 0)
        XCTAssertNotNil(s.ledgers.update("k") { $0 })
        XCTAssertEqual(try folder.resourceValues(forKeys: [.isExcludedFromBackupKey]).isExcludedFromBackup, true)
    }

    func testAnOpenedAlertShowsWhatThePhoneAllows() throws {
        let k = key(try fixture().vectors[0])
        let info = try seal(payload("alert", "env:env_1/thr:thr_abc/req:req_42"), with: k, sequence: 1)
        let e = try XCTUnwrap(SealedPushEnvelope(userInfo: info))
        let opened = try k.open(e)
        for (privacy, language, title, body) in [
            (SealedPushPrivacy.generic, "en", "GOAT", "Needs you"), (.generic, "ko", "GOAT", "확인이 필요해요"),
            (.title, "en", "Deploy", "Needs you"), (.full, "en", "Deploy", "Ship build 42?"),
        ] {
            let c = SealedPushContent.content(for: .show(opened), original: original(info), privacy: privacy, words: try words(language))
            XCTAssertEqual([c.title, c.body], [title, body])
            XCTAssertEqual(c.badge, 4)
            XCTAssertEqual(c.interruptionLevel, .timeSensitive)
            XCTAssertEqual(c.threadIdentifier, "env_1:thr_abc")
            XCTAssertEqual((c.userInfo["goat_seal"] as? [String: Any])?["seq"] as? NSNumber, 1, "a clear can tell which came first")
            XCTAssertEqual(c.userInfo["requestId"] as? String, "req_42")
            guard case .detail(.thread) = GoatDeepLink.fromNotificationUserInfo(c.userInfo) else { return XCTFail("the tap opens the thread") }
        }
        XCTAssertEqual(storage().privacy, .generic, "unset shows the least")
    }

    // MARK: getting a key

    private func answer(_ ask: SealedPushProvisioner.Ask, epoch: Int, root: Data?, kid: String, confirmed: Bool) throws -> HostPushSealKeyAnswer {
        var frame: [String: Any] = ["type": "push_seal_key", "reqId": ask.reqID, "environmentId": "env_1", "accountId": ask.accountID,
                                    "deviceId": ask.deviceID, "keyEpoch": epoch, "kid": kid, "confirmed": confirmed]
        frame["pushSealKey"] = root?.base64URL
        return try XCTUnwrap(HostPushSealKeyAnswer(root: frame))
    }

    private func made(_ epoch: UInt32, _ byte: UInt8) -> SealedPushKey {
        SealedPushKey(accountID: "acct", deviceID: "dev", environmentID: "env_1", pairedAs: "mac", epoch: epoch, root: Data(repeating: byte, count: 32))
    }

    func testAKeyIsStoredWithItsLedgerBeforeItIsConfirmed() throws {
        let keys = MemoryKeys(), s = storage(keys), defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        let provisioner = SealedPushProvisioner(storage: s, defaults: defaults)
        let first = try XCTUnwrap(provisioner.begin(socketID: "s1", pairedAs: "mac", accountID: "acct", deviceID: "dev"))
        XCTAssertNil(first.knownKid)
        XCTAssertNil(provisioner.begin(socketID: "s1", pairedAs: "mac", accountID: "acct", deviceID: "dev"), "once per socket")
        let one = made(1, 1)
        XCTAssertNil(provisioner.receive(try answer(first, epoch: 1, root: one.root, kid: "AAAAAAAAAAAAAAAAAAAAAA", confirmed: false), socketID: "s1", pairedAs: "mac"), "a kid that is not the key's")
        XCTAssertTrue(keys.stored.isEmpty)
        let confirm = try XCTUnwrap(provisioner.receive(try answer(first, epoch: 1, root: one.root, kid: one.kid, confirmed: false), socketID: "s1", pairedAs: "mac"))
        XCTAssertEqual(confirm.knownKid, one.kid)
        XCTAssertTrue(s.ledgers.contains(one.kid))
        XCTAssertNil(provisioner.receive(try answer(confirm, epoch: 1, root: nil, kid: one.kid, confirmed: true), socketID: "s1", pairedAs: "mac"))

        // Rotation: two later keys leave the latest two.
        for (n, socket) in [(UInt32(2), "s2"), (3, "s3")] {
            let ask = try XCTUnwrap(provisioner.begin(socketID: socket, pairedAs: "mac", accountID: "acct", deviceID: "dev"))
            XCTAssertEqual(ask.knownKid, made(n - 1, UInt8(n - 1)).kid)
            let next = made(n, UInt8(n))
            let ok = try XCTUnwrap(provisioner.receive(try answer(ask, epoch: Int(n), root: next.root, kid: next.kid, confirmed: false), socketID: socket, pairedAs: "mac"))
            XCTAssertNil(provisioner.receive(try answer(ok, epoch: Int(n), root: nil, kid: next.kid, confirmed: true), socketID: socket, pairedAs: "mac"))
        }
        XCTAssertEqual(Set(keys.stored.values.map(\.epoch)), [2, 3])
        XCTAssertFalse(s.ledgers.contains(one.kid))

        // The computer lost its keys and starts over: its new first key replaces the later ones it does not know.
        let over = made(1, 9), again = try XCTUnwrap(provisioner.begin(socketID: "s9", pairedAs: "mac", accountID: "acct", deviceID: "dev"))
        let named = try XCTUnwrap(provisioner.receive(try answer(again, epoch: 1, root: over.root, kid: over.kid, confirmed: false), socketID: "s9", pairedAs: "mac"))
        XCTAssertNil(provisioner.receive(try answer(named, epoch: 1, root: nil, kid: over.kid, confirmed: true), socketID: "s9", pairedAs: "mac"))
        XCTAssertEqual(try XCTUnwrap(provisioner.begin(socketID: "s10", pairedAs: "mac", accountID: "acct", deviceID: "dev")).knownKid, over.kid)

        // A lost ledger means the key is not named again; an unreadable keychain means nothing is asked.
        s.ledgers.remove([over.kid])
        XCTAssertNil(try XCTUnwrap(provisioner.begin(socketID: "s4", pairedAs: "mac", accountID: "acct", deviceID: "dev")).knownKid)
        keys.locked = true
        XCTAssertNil(provisioner.begin(socketID: "s5", pairedAs: "mac", accountID: "acct", deviceID: "dev"))
        keys.locked = false
        provisioner.forget(pairedAs: "mac")
        XCTAssertTrue(keys.stored.isEmpty)
    }

    func testWithoutTheExtensionNoKeyIsAskedForAndAnOldOneIsTurnedOff() throws {
        XCTAssertFalse(SealedPushProvisioner.containsExtension(folder))
        let appex = folder.appendingPathComponent("N.appex")
        try FileManager.default.createDirectory(at: appex, withIntermediateDirectories: true)
        for (point, found) in [("com.apple.share-services", false), ("com.apple.usernotifications.service", true)] {
            let info: NSDictionary = ["NSExtension": ["NSExtensionPointIdentifier": point]]
            XCTAssertTrue(info.write(to: appex.appendingPathComponent("Info.plist"), atomically: true))
            XCTAssertEqual(SealedPushProvisioner.containsExtension(folder), found, point)
        }
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        let without = SealedPushProvisioner(storage: nil, defaults: defaults)
        XCTAssertNil(without.begin(socketID: "s1", pairedAs: "mac", accountID: "acct", deviceID: "dev"))

        let with = SealedPushProvisioner(storage: storage(), defaults: defaults), k = made(1, 1)
        let ask = try XCTUnwrap(with.begin(socketID: "s1", pairedAs: "mac", accountID: "acct", deviceID: "dev"))
        XCTAssertNotNil(with.receive(try answer(ask, epoch: 1, root: k.root, kid: k.kid, confirmed: false), socketID: "s1", pairedAs: "mac"))
        let off = try XCTUnwrap(without.begin(socketID: "s2", pairedAs: "mac", accountID: "acct", deviceID: "dev"))
        XCTAssertTrue(off.disable)
        XCTAssertTrue(off.json.contains(#""disable":true"#))
        XCTAssertNil(without.receive(try answer(off, epoch: 0, root: nil, kid: "", confirmed: false), socketID: "s2", pairedAs: "mac"))
        XCTAssertNil(without.begin(socketID: "s3", pairedAs: "mac", accountID: "acct", deviceID: "dev"))
    }

    func testTheNotificationServiceTargetSharesTheAppsGroups() throws {
        let root = Self.iosRoot
        func plist(_ name: String) throws -> [String: Any] {
            let data = try Data(contentsOf: root.appendingPathComponent("Extensions/NotificationService/\(name)"))
            return try XCTUnwrap(PropertyListSerialization.propertyList(from: data, format: nil) as? [String: Any])
        }
        let info = try plist("Info.plist"), entitlements = try plist("GOAT2NativeNotificationService.entitlements")
        XCTAssertEqual(info["GOATAppGroupIdentifier"] as? String, GoatAppIdentity.preview.appGroupIdentifier)
        XCTAssertEqual(info["GOATKeychainAccessGroup"] as? String, GoatAppIdentity.preview.keychainAccessGroup)
        XCTAssertEqual(entitlements["com.apple.security.application-groups"] as? [String], [GoatNativeExtensionIdentity.appGroupID])
        XCTAssertEqual(entitlements["keychain-access-groups"] as? [String], ["$(AppIdentifierPrefix)si.goat.goat2.native"])
        XCTAssertEqual((info["NSExtension"] as? [String: Any])?["NSExtensionPointIdentifier"] as? String, "com.apple.usernotifications.service")
        XCTAssertTrue(GoatNativeExtensionIdentity.validateIsolation())
        let own = try catalog("Extensions/NotificationService/Localizable.xcstrings"), app = try catalog("Resources/Localizable.xcstrings")
        XCTAssertGreaterThan(own.count, 15)
        for (key, texts) in own {
            XCTAssertEqual(texts, app[key], key)
            XCTAssertEqual(texts.count, 9, key)
        }
        let project = try String(contentsOf: root.appendingPathComponent("project.yml"), encoding: .utf8)
        XCTAssertTrue(project.contains(GoatNativeExtensionIdentity.notificationServiceBundleID))
    }
}
