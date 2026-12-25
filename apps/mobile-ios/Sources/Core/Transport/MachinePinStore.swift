import Foundation
import Security

/// How this phone checked a machine's keys. Account data has no case here, so it can never be stored as a check.
enum MachinePinSource: String, Codable, Sendable, CaseIterable {
    /// The camera scanned the code on the machine's screen, and pairing completed.
    case directPaired = "direct_paired"
    /// A person compared six digits on both screens.
    case sasVerified = "sas_verified"
}

/// The keys of a paired machine, in one spelling. Records hold the Noise key in different base64 forms.
struct MachineKeys: Sendable, Equatable {
    let environmentID: String
    let nodeID: String
    let noisePubB64: String

    /// Nil when a part is missing or the key is not a key.
    init?(environmentID: String, nodeID: String, noisePubB64: String) {
        guard !environmentID.isEmpty, !nodeID.isEmpty, let noise = Self.canonicalKey(noisePubB64) else { return nil }
        self.environmentID = environmentID
        self.nodeID = nodeID
        self.noisePubB64 = noise
    }

    init?(_ record: PersistedPairedMachineRecord) {
        self.init(environmentID: record.environmentID, nodeID: record.nodeID, noisePubB64: record.remoteNoisePubB64)
    }

    static func canonicalKey(_ text: String) -> String? {
        let bare = text.trimmingCharacters(in: .whitespacesAndNewlines).replacingOccurrences(of: "=", with: "")
        guard let raw = QrApprovalCrypto.decodeBase64URL(bare), raw.count == 32 else { return nil }
        return QrApprovalCrypto.encodeBase64URL(raw)
    }
}

/// A machine that a person checked from this phone.
struct MachinePinEntry: Codable, Sendable, Equatable {
    let environmentID: String
    let nodeID: String
    let noisePubB64: String
    let source: MachinePinSource
    let confirmedName: String
    let pinnedAt: Date

    init(keys: MachineKeys, source: MachinePinSource, confirmedName: String, pinnedAt: Date = Date()) {
        environmentID = keys.environmentID
        nodeID = keys.nodeID
        noisePubB64 = keys.noisePubB64
        self.source = source
        self.confirmedName = confirmedName
        self.pinnedAt = pinnedAt
    }
}

/// One Keychain entry per Pen node id. It is apart from the machine list, which account data and restores rewrite, and it
/// stays on this device, so a phone restored from a backup starts without any check.
final class MachinePinStore: @unchecked Sendable {
    static let keyPrefix = "goat.native.ios.machine-pin.v1."
    static let indexKey = "goat.native.ios.machine-pin-index.v1"

    private let backend: any KeychainStorageBackend
    private let accessGroup: String?
    private let service: String
    private let lock = NSLock()

    init(backend: any KeychainStorageBackend, accessGroup: String? = nil, service: String = LegacyExpoSecureStoreReader.defaultNativeService) {
        self.backend = backend
        self.accessGroup = accessGroup
        self.service = service
    }

    func pin(nodeID: String) -> MachinePinEntry? {
        lock.withLock { read(nodeID) }
    }

    /// The pin that names this environment, whatever node it is for.
    func pin(environmentID: String) -> MachinePinEntry? {
        lock.withLock { (index() ?? []).lazy.compactMap { self.read($0) }.first { $0.environmentID == environmentID } }
    }

    /// False when the Keychain refused, and then the machine counts as unchecked.
    @discardableResult
    func save(_ entry: MachinePinEntry) -> Bool {
        lock.withLock {
            guard let data = try? JSONEncoder().encode(entry) else { return false }
            guard let nodes = index() else { return false }
            // The index goes first: a pin that no index names could not be found when its machine is removed.
            if !nodes.contains(entry.nodeID), !write(Self.indexKey, (try? JSONEncoder().encode(nodes + [entry.nodeID])) ?? Data()) { return false }
            return write(Self.keyPrefix + entry.nodeID, data)
        }
    }

    /// False when a pin may still be there.
    @discardableResult
    func remove(nodeID: String) -> Bool {
        lock.withLock {
            let status = delete(Self.keyPrefix + nodeID)
            guard status == errSecSuccess || status == errSecItemNotFound else { return false }
            if let nodes = index(), nodes.contains(nodeID) {
                _ = write(Self.indexKey, (try? JSONEncoder().encode(nodes.filter { $0 != nodeID })) ?? Data())
            }
            return true
        }
    }

    /// Forgets every pin of a machine that is removed, by its node and by its environment.
    @discardableResult
    func remove(environmentID: String, nodeID: String?) -> Bool {
        guard let nodes = lock.withLock({ index()?.filter { read($0)?.environmentID == environmentID } }) else { return false }
        return Set(nodes + [nodeID].compactMap { $0 }).allSatisfy { remove(nodeID: $0) }
    }

    private func read(_ nodeID: String) -> MachinePinEntry? {
        guard case .found(let data) = lookup(Self.keyPrefix + nodeID),
              let entry = try? JSONDecoder().decode(MachinePinEntry.self, from: data), entry.nodeID == nodeID else { return nil }
        return entry
    }

    /// Nil when the Keychain could not be read. Taking that for an empty list would lose the other pins.
    private func index() -> [String]? {
        switch lookup(Self.indexKey) {
        case .found(let data): (try? JSONDecoder().decode([String].self, from: data)) ?? []
        case .notFound: []
        default: nil
        }
    }

    /// The app may lack the shared group, as `NativePairedMachineStore` allows for.
    private var groups: [String?] { accessGroup == nil ? [nil] : [accessGroup, nil] }

    private func lookup(_ key: String) -> KeychainLookupOutcome {
        for group in groups {
            let outcome = backend.copyMatching(LegacyKeychainLookupQuery(service: service, logicalKey: key, accessGroup: group))
            if outcome != .osError(errSecMissingEntitlement) { return outcome }
        }
        return .notFound
    }

    private func write(_ key: String, _ data: Data) -> Bool {
        for group in groups {
            let status = backend.upsert(NativeKeychainWriteItem(
                service: service, logicalKey: key, valueData: data, accessGroup: group, accessibility: .whenUnlockedThisDeviceOnly
            ))
            if status != errSecMissingEntitlement { return status == errSecSuccess }
        }
        return false
    }

    private func delete(_ key: String) -> OSStatus {
        for group in groups {
            let status = backend.delete(LegacyKeychainLookupQuery(service: service, logicalKey: key, accessGroup: group))
            if status != errSecMissingEntitlement { return status }
        }
        return errSecMissingEntitlement
    }
}

/// The Noise key each open connection was dialled with. A record can change while its connection stays open.
final class SocketKeyBook: @unchecked Sendable {
    private static let limit = 64
    private let lock = NSLock()
    private var keys: [(socketID: String, noisePubB64: String)] = []

    func note(socketID: String, noisePubB64: String) {
        lock.withLock {
            keys.removeAll { $0.socketID == socketID }
            keys.append((socketID, noisePubB64))
            if keys.count > Self.limit { keys.removeFirst(keys.count - Self.limit) }
        }
    }

    func key(socketID: String) -> String? { lock.withLock { keys.last { $0.socketID == socketID }?.noisePubB64 } }
}
