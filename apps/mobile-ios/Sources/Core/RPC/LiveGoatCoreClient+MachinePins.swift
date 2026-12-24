import Foundation

/// How a pairing link reached the phone, and who answers when another computer takes a checked one's place.
public struct PenPairingContext: Sendable {
    public enum Source: Sendable, Equatable {
        /// This app's camera saw the code on the computer's screen.
        case camera
        /// Pasted, typed or opened from elsewhere. It can come from anyone, so it checks nothing.
        case link
    }

    public let source: Source
    /// True when the person agrees that the other computer replaces the checked one.
    let confirmReplacement: @Sendable (CheckedMachineReplacement) async -> Bool

    public static let link = PenPairingContext(source: .link) { _ in false }
}

/// A computer that says it is one this phone checked, with other keys.
public struct CheckedMachineReplacement: Sendable, Equatable {
    public let checkedName: String
    public let newName: String
}

enum CheckedMachineReplacementCopy {
    static func title(_ change: CheckedMachineReplacement) -> String {
        SecretVaultL10n.pick("다른 컴퓨터예요", "This is another computer")
    }
    static func message(_ change: CheckedMachineReplacement) -> String {
        SecretVaultL10n.pick(
            "\(SecretVaultL10n.particle(change.newName, "가", "이")) 확인해 둔 \(change.checkedName) 자리에 연결하려고 해요. 컴퓨터를 직접 바꾸거나 다시 설치한 경우에만 바꾸세요.",
            "\(change.newName) wants to take the place of \(change.checkedName), which you checked. Replace it only if you changed or reinstalled that computer yourself."
        )
    }
    static var keep: String { SecretVaultL10n.pick("그대로 두기", "Keep it") }
    static var replace: String { SecretVaultL10n.pick("바꾸기", "Replace") }
}

extension LiveGoatCoreClient {
    /// A checked computer keeps the name it was checked under. A camera scan is a new check, so it may bring a new name.
    func pairedName(of record: PersistedPairedMachineRecord, source: PenPairingContext.Source) -> String {
        guard source == .link, let pin = machinePins.pin(nodeID: record.nodeID), pin.environmentID == record.environmentID,
              pin.noisePubB64 == MachineKeys.canonicalKey(record.remoteNoisePubB64) else { return record.displayName }
        return pin.confirmedName
    }

    /// Stops a pairing in which another computer uses the environment of a checked one, until the person agrees.
    /// It runs on the pairing's own queue, which waits for the host as well.
    func askBeforeReplacingCheckedMachine(
        _ record: PersistedPairedMachineRecord, context: PenPairingContext, isCurrent: () -> Bool
    ) throws {
        guard let pin = machinePins.pin(environmentID: record.environmentID), Self.differs(pin, from: record) else { return }
        final class Answer: @unchecked Sendable { var isYes = false }
        let answer = Answer(), answered = DispatchSemaphore(value: 0)
        let question = CheckedMachineReplacement(checkedName: pin.confirmedName, newName: record.displayName)
        Task {
            answer.isYes = await context.confirmReplacement(question)
            answered.signal()
        }
        while answered.wait(timeout: .now() + .milliseconds(200)) == .timedOut {
            guard isCurrent() else { throw CancellationError() }
        }
        guard answer.isYes else {
            throw PenPairingFailure.message(SecretVaultL10n.pick(
                "연결하지 않았어요. \(SecretVaultL10n.particle(pin.confirmedName, "는", "은")) 그대로 있어요.", "Not paired. \(pin.confirmedName) stays as it was."
            ))
        }
    }

    /// After a pairing was committed: a camera scan pins the computer, a link never does.
    func notePairing(_ record: PersistedPairedMachineRecord, source: PenPairingContext.Source) {
        if let old = machinePins.pin(environmentID: record.environmentID), Self.differs(old, from: record) {
            machinePins.remove(nodeID: old.nodeID)
        }
        guard source == .camera, let keys = MachineKeys(record) else { return }
        machinePins.save(MachinePinEntry(keys: keys, source: .directPaired, confirmedName: record.displayName))
    }

    private static func differs(_ pin: MachinePinEntry, from record: PersistedPairedMachineRecord) -> Bool {
        pin.nodeID != record.nodeID || pin.noisePubB64 != MachineKeys.canonicalKey(record.remoteNoisePubB64)
    }
}
