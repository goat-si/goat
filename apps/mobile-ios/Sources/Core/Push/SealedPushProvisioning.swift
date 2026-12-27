import Foundation

/// The answer to push_seal_key (capability push_seal/1).
struct HostPushSealKeyAnswer: Equatable, Sendable {
    let reqID: String
    let environmentID: String
    let accountID: String
    let deviceID: String
    let epoch: UInt32
    let kid: String
    let root: Data?
    let confirmed: Bool

    init?(root frame: [String: Any]) {
        guard let reqID = frame["reqId"] as? String, let environmentID = frame["environmentId"] as? String,
              let accountID = frame["accountId"] as? String, let deviceID = frame["deviceId"] as? String,
              let epoch = (frame["keyEpoch"] as? NSNumber).flatMap({ UInt32(exactly: $0) }),
              let kid = frame["kid"] as? String, let confirmed = frame["confirmed"] as? Bool
        else { return nil }
        self.reqID = reqID
        self.environmentID = environmentID
        self.accountID = accountID
        self.deviceID = deviceID
        self.epoch = epoch
        self.kid = kid
        self.confirmed = confirmed
        root = (frame["pushSealKey"] as? String).flatMap { Data(base64URL: $0) }
    }
}

/// Gets this phone its push keys, one per paired computer. A computer seals with a key only after the phone has stored
/// it with an empty replay ledger and named it back, so a phone that cannot open sealed pushes never gets one.
final class SealedPushProvisioner: @unchecked Sendable {
    static let capability = "push_seal/1"
    /// Enough for a new key and its confirmation, and for one rotation on top.
    private static let maxAsksPerSocket = 4
    private static let sealingKey = "goat.push-seal.environments"

    struct Ask: Equatable, Sendable {
        let reqID: String
        let accountID: String
        let deviceID: String
        var knownKid: String?
        var disable = false

        var json: String {
            var frame: [String: Any] = ["type": "push_seal_key", "reqId": reqID, "accountId": accountID, "deviceId": deviceID]
            frame["knownKid"] = knownKid
            if disable { frame["disable"] = true }
            let data = try? JSONSerialization.data(withJSONObject: frame, options: [.sortedKeys])
            return data.map { String(decoding: $0, as: UTF8.self) } ?? ""
        }
    }

    private let lock = NSLock()
    /// Nil when this build cannot open sealed pushes: without the extension inside the app, a sealed alert would only
    /// ever say "New notification".
    private let storage: SealedPushStorage?
    private let defaults: UserDefaults
    private let localReceiptFallback: ApprovalAlertReceiptLedger
    private var asked: [String: (ask: Ask, count: Int)] = [:]

    init(
        storage: SealedPushStorage?,
        defaults: UserDefaults = .standard,
        localReceiptFallback: ApprovalAlertReceiptLedger? = nil
    ) {
        self.storage = storage
        self.defaults = defaults
        if let localReceiptFallback {
            self.localReceiptFallback = localReceiptFallback
        } else if let appSupport = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask).first {
            let dir = appSupport.appendingPathComponent("GOAT2/PushSeal", isDirectory: true)
            self.localReceiptFallback = ApprovalAlertReceiptLedger(directory: dir)
        } else {
            self.localReceiptFallback = ApprovalAlertReceiptLedger(inMemory: true)
        }
    }

    /// Durable App-Group receipt ledger when sealed-push storage is available, or process-local ledger
    /// for local host alerts when the extension is not embedded.
    var receiptLedger: ApprovalAlertReceiptLedger {
        storage?.receipts ?? localReceiptFallback
    }

    /// True when this phone expects sealed remote notifications (sealed storage active and either
    /// at least one sealed key is provisioned or the Keychain cannot be read / is corrupt).
    func shouldRejectUnsealedRemoteNotification() -> Bool {
        guard let storage else { return false }
        guard let keys = storage.keys.all() else { return true }
        return !keys.isEmpty
    }

    static func live(identity: GoatAppIdentity, bundle: Bundle = .main) -> SealedPushProvisioner {
        SealedPushProvisioner(storage: containsExtension(bundle.builtInPlugInsURL)
            ? SealedPushStorage(appGroup: identity.appGroupIdentifier, keychainGroup: identity.keychainAccessGroup) : nil)
    }

    static func containsExtension(_ plugIns: URL?) -> Bool {
        let found = plugIns.flatMap { try? FileManager.default.contentsOfDirectory(at: $0, includingPropertiesForKeys: nil) } ?? []
        return found.contains { url in
            guard url.pathExtension == "appex",
                  let info = NSDictionary(contentsOf: url.appendingPathComponent("Info.plist")),
                  let point = (info["NSExtension"] as? [String: Any])?["NSExtensionPointIdentifier"] as? String else { return false }
            return point == "com.apple.usernotifications.service"
        }
    }

    /// Computers that may seal pushes for this phone.
    private var sealing: Set<String> {
        get { Set(defaults.stringArray(forKey: Self.sealingKey) ?? []) }
        set { defaults.set(newValue.sorted(), forKey: Self.sealingKey) }
    }

    /// The first request on a socket. Nil when there is nothing to ask or it was asked already.
    func begin(socketID: String, pairedAs: String, accountID: String, deviceID: String) -> Ask? {
        lock.withLock {
            if let last = asked[socketID]?.ask, last.accountID == accountID, last.deviceID == deviceID { return nil }
            var ask = Ask(reqID: "push-seal-\(UUID().uuidString.lowercased())", accountID: accountID, deviceID: deviceID)
            if let storage {
                // Before the first unlock nothing can be read. Asking then would throw a good key away.
                guard let keys = storage.keys.all() else { return nil }
                ask.knownKid = keys.filter { $0.pairedAs == pairedAs && $0.accountID == accountID && $0.deviceID == deviceID }
                    .sorted { $0.epoch > $1.epoch }.first { storage.ledgers.contains($0.kid) }?.kid
            } else {
                guard sealing.contains(pairedAs) else { return nil }
                ask.disable = true
            }
            asked[socketID] = (ask, 1)
            return ask
        }
    }

    /// Takes a computer's answer; returns the confirmation it needs.
    func receive(_ answer: HostPushSealKeyAnswer, socketID: String, pairedAs: String) -> Ask? {
        lock.withLock {
            guard let (ask, count) = asked[socketID], ask.reqID == answer.reqID, ask.accountID == answer.accountID,
                  ask.deviceID == answer.deviceID else { return nil }
            if ask.disable {
                if answer.epoch == 0 { sealing.remove(pairedAs) }
                return nil
            }
            guard let storage else { return nil }
            if answer.confirmed {
                // Other keys of the same or a later epoch are from before the computer started over.
                drop(in: storage) { $0.pairedAs == pairedAs && $0.kid != answer.kid && $0.epoch >= answer.epoch }
                // An alert sealed with the key before this one may still be on its way.
                keep(2, of: pairedAs, upTo: answer.epoch, in: storage)
                return nil
            }
            guard count < Self.maxAsksPerSocket, let root = answer.root, root.count == 32 else { return nil }
            let key = SealedPushKey(accountID: answer.accountID, deviceID: answer.deviceID, environmentID: answer.environmentID,
                                    pairedAs: pairedAs, epoch: answer.epoch, root: root)
            // The ledger comes first: a key is never named back without one.
            guard key.kid == answer.kid, storage.ledgers.create(key.kid), storage.keys.save(key) else { return nil }
            sealing.insert(pairedAs)
            let next = Ask(reqID: "push-seal-\(UUID().uuidString.lowercased())", accountID: ask.accountID, deviceID: ask.deviceID, knownKid: key.kid)
            asked[socketID] = (next, count + 1)
            return next
        }
    }

    func forgetSocket(_ socketID: String) { lock.withLock { _ = asked.removeValue(forKey: socketID) } }

    /// The computer is no longer paired.
    func forget(pairedAs: String) {
        lock.withLock {
            sealing.remove(pairedAs)
            if let storage { keep(0, of: pairedAs, upTo: .max, in: storage) }
        }
    }

    func setPrivacy(_ mode: NotificationPrivacyMode) {
        storage?.privacy = mode.sealed
    }

    /// The newest key a paired computer gave this phone.
    func key(pairedAs: String) -> SealedPushKey? {
        storage?.keys.all()?.filter { $0.pairedAs == pairedAs }.max { $0.epoch < $1.epoch }
    }

    /// Where the app and the extension count alerts for a quiet burst.
    var sharedDefaults: UserDefaults { storage.flatMap { UserDefaults(suiteName: $0.defaultsSuite) } ?? defaults }

    /// The clear the app was woken for.
    func openClear(_ userInfo: [AnyHashable: Any]) -> SealedPushClear? {
        guard let storage, let envelope = SealedPushEnvelope(userInfo: userInfo), envelope.op == .clear,
              let key = storage.keys.key(envelope.kid),
              case .clear(let payload) = SealedPushProcessor(storage: storage).process(userInfo) else { return nil }
        return SealedPushClear(payload: payload, envelope: envelope, pairedAs: key.pairedAs)
    }

    private func keep(_ count: Int, of pairedAs: String, upTo epoch: UInt32, in storage: SealedPushStorage) {
        let old = Set((storage.keys.all() ?? []).filter { $0.pairedAs == pairedAs && $0.epoch <= epoch }
            .sorted { $0.epoch > $1.epoch }.dropFirst(count).map(\.kid))
        drop(in: storage) { old.contains($0.kid) }
    }

    private func drop(in storage: SealedPushStorage, where stale: (SealedPushKey) -> Bool) {
        let kids = (storage.keys.all() ?? []).filter(stale).map(\.kid)
        guard !kids.isEmpty else { return }
        kids.forEach(storage.keys.remove)
        storage.ledgers.remove(kids)
    }
}
