import Foundation

/// The sequence numbers taken under one key: a 128-wide window behind the highest. Bit k stands for highest - k.
struct SealedPushReplayWindow: Equatable, Sendable {
    enum Verdict: String, Equatable, Sendable {
        case accept, duplicate, tooOld = "too_old", invalid
    }

    private(set) var highest: UInt64 = 0
    private(set) var bitmap: UInt128 = 0

    mutating func take(_ sequence: UInt64) -> Verdict {
        guard sequence > 0 else { return .invalid }
        if sequence > highest {
            let delta = sequence - highest
            bitmap = delta >= 128 ? 1 : (bitmap << delta) | 1
            highest = sequence
            return .accept
        }
        let offset = highest - sequence
        guard offset < 128 else { return .tooOld }
        let bit = UInt128(1) << offset
        guard bitmap & bit == 0 else { return .duplicate }
        bitmap |= bit
        return .accept
    }
}

extension SealedPushReplayWindow: Codable {
    private enum CodingKeys: String, CodingKey { case highest, bitmap }

    init(from decoder: any Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        highest = try c.decode(UInt64.self, forKey: .highest)
        guard let bits = UInt128(try c.decode(String.self, forKey: .bitmap), radix: 16) else {
            throw DecodingError.dataCorruptedError(forKey: .bitmap, in: c, debugDescription: "not hexadecimal")
        }
        bitmap = bits
    }

    func encode(to encoder: any Encoder) throws {
        var c = encoder.container(keyedBy: CodingKeys.self)
        try c.encode(highest, forKey: .highest)
        try c.encode(String(bitmap, radix: 16), forKey: .bitmap)
    }
}

/// What this phone remembers about one key. Only an envelope that authenticated may change it.
struct SealedPushLedger: Codable, Equatable, Sendable {
    enum Admission: Equatable, Sendable {
        case show, clear, alreadyCleared, stale
        case refused(SealedPushReplayWindow.Verdict)
    }

    static let maxClearedKeys = 256
    /// How long after its lifetime an alert may still show: clocks differ, and a relay must not be able to hold one
    /// back and ring it as new.
    static let staleSkewMs: Int64 = 10 * 60 * 1000

    private(set) var window = SealedPushReplayWindow()
    /// Structural key to the sequence number of its latest clear.
    private(set) var cleared: [String: UInt64] = [:]

    mutating func admit(_ payload: SealedPushPayload, sequence: UInt64, nowMs: Int64) -> Admission {
        let verdict = window.take(sequence)
        guard verdict == .accept else { return .refused(verdict) }
        if payload.op == .clear {
            cleared[payload.structuralKey] = max(cleared[payload.structuralKey] ?? 0, sequence)
            while cleared.count > Self.maxClearedKeys, let oldest = cleared.min(by: { $0.value < $1.value }) {
                cleared.removeValue(forKey: oldest.key)
            }
            return .clear
        }
        let keys = [payload.structuralKey, SealedPushKeys.threadLevel(payload.structuralKey)]
        if keys.contains(where: { (cleared[$0] ?? 0) > sequence }) { return .alreadyCleared }
        let (ends, overflow) = payload.tsMs.addingReportingOverflow(payload.ttlSec * 1000 + Self.staleSkewMs)
        return !overflow && nowMs > ends ? .stale : .show
    }
}

/// The ledgers of every key in one file of the App Group folder, shared by the app and its extension.
final class SealedPushLedgerStore: @unchecked Sendable {
    private let directory: URL
    private let lockTimeout: TimeInterval

    init(directory: URL, lockTimeout: TimeInterval = 2) {
        self.directory = directory
        self.lockTimeout = lockTimeout
    }

    private var file: URL { directory.appendingPathComponent("ledgers.json") }

    func contains(_ kid: String) -> Bool { exclusively { load()?[kid] != nil } ?? false }

    /// A new, empty ledger. Never call it for a key that may have been used before: its history would be lost.
    func create(_ kid: String) -> Bool {
        exclusively {
            var all = load() ?? [:]
            if all[kid] == nil { all[kid] = SealedPushLedger() }
            return save(all)
        } ?? false
    }

    /// Changes one ledger and stores it before the answer is used. Nil, with nothing changed, when the key has no
    /// ledger, it cannot be read or stored, or the other process holds the lock too long.
    func update<T>(_ kid: String, _ body: (inout SealedPushLedger) -> T) -> T? {
        exclusively { () -> T? in
            guard var all = load(), var ledger = all[kid] else { return nil }
            let answer = body(&ledger)
            all[kid] = ledger
            return save(all) ? answer : nil
        } ?? nil
    }

    func remove(_ kids: [String]) {
        _ = exclusively {
            guard var all = load() else { return false }
            kids.forEach { all.removeValue(forKey: $0) }
            return save(all)
        }
    }

    private func load() -> [String: SealedPushLedger]? {
        (try? Data(contentsOf: file)).flatMap { try? JSONDecoder().decode([String: SealedPushLedger].self, from: $0) }
    }

    private func save(_ all: [String: SealedPushLedger]) -> Bool {
        do {
            let data = try JSONEncoder().encode(all)
            #if os(iOS)
            // Pushes arrive while the phone is locked.
            try data.write(to: file, options: [.atomic, .completeFileProtectionUntilFirstUserAuthentication])
            #else
            try data.write(to: file, options: .atomic)
            #endif
            return true
        } catch { return false }
    }

    /// Runs body under a lock held by one process at a time and only for one read and write: iOS ends an app that is
    /// suspended while it holds a file lock in a shared folder.
    private func exclusively<T>(_ body: () -> T) -> T? {
        var folder = directory
        try? FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        // A restored ledger would accept old pushes again.
        var values = URLResourceValues()
        values.isExcludedFromBackup = true
        try? folder.setResourceValues(values)
        let fd = open(directory.appendingPathComponent("ledgers.lock").path, O_CREAT | O_RDWR | O_CLOEXEC, 0o600)
        guard fd >= 0 else { return nil }
        defer { close(fd) }
        let deadline = Date().addingTimeInterval(lockTimeout)
        while flock(fd, LOCK_EX | LOCK_NB) != 0 {
            guard errno == EWOULDBLOCK || errno == EINTR, Date() < deadline else { return nil }
            usleep(10_000)
        }
        defer { flock(fd, LOCK_UN) }
        return body()
    }
}
