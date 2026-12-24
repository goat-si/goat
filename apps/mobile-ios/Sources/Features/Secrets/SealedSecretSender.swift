import Foundation

/// The bytes that get sealed. They live in one place and are overwritten once they were used.
final class SecretPlainBytes: @unchecked Sendable, CustomStringConvertible, CustomReflectable {
    private let buffer: UnsafeMutableRawBufferPointer

    init(_ data: Data) {
        buffer = .allocate(byteCount: data.count, alignment: 1)
        data.copyBytes(to: buffer)
    }

    deinit {
        wipe()
        buffer.deallocate()
    }

    /// The data is only valid during the call.
    func read<T>(_ body: (Data) throws -> T) rethrows -> T {
        guard let base = buffer.baseAddress, buffer.count > 0 else { return try body(Data()) }
        return try body(Data(bytesNoCopy: base, count: buffer.count, deallocator: .none))
    }

    func wipe() {
        guard let base = buffer.baseAddress else { return }
        _ = memset_s(base, buffer.count, 0, buffer.count)
    }

    var isWiped: Bool { buffer.allSatisfy { $0 == 0 } }
    var description: String { "<redacted>" }
    var customMirror: Mirror { Mirror(self, children: [:]) }
}

/// Why a sealed answer did not go out, or is not known to have arrived.
enum SealedAnswerError: Error, Equatable {
    /// The person closed the Face ID or passcode prompt. Nothing was sent.
    case cancelled
    /// The phone could not check that it is its owner. Nothing was sent.
    case ownerNotConfirmed
    /// Sealing failed or took too long. Nothing was sent.
    case notSealed
    /// A saved item or an op:// reference cannot be sealed for another machine. Nothing was sent.
    case referenceRefused
    /// It went out, and no clear answer came back. It is never sent again.
    case unclear
}

/// Seals, asks the person, signs. Sending is the caller's part, and it happens once.
struct SealedSecretSender {
    let signer: any SecretApprovalSigning
    var nowMs: @Sendable () -> Int64 = { Int64(Date().timeIntervalSince1970 * 1000) }

    /// The same answer object that a direct connection sends. A reference stops here.
    static func plain(for submission: InboxSecretSubmission, kind: InboxSecretRequestKind) throws -> SecretPlainBytes {
        let typed = [submission.value, submission.username, submission.password, submission.authenticatorKey].compactMap { $0 } + submission.card.values
        guard !typed.contains(where: OnePasswordReference.looksLikeOne) else { throw SealedAnswerError.referenceRefused }
        guard let answer = try? LiveGoatCoreClient.encodeThreadSecretRequestAnswer(submission: submission, expectedKind: kind) as? [String: String],
              var encoded = try? JSONEncoder().encode(answer) else { throw SealedAnswerError.notSealed }
        defer { encoded.resetBytes(in: 0..<encoded.count) }
        return SecretPlainBytes(encoded)
    }

    /// While the prompt is open only ciphertext is left. `plain` is overwritten on every way out.
    func envelope(_ plain: SecretPlainBytes, ticket: SealedAnswerTicket) async throws -> String {
        defer { plain.wipe() }
        let prepared: any PreparedAnswer
        do {
            let signPub = try await signer.publicKey()
            prepared = try plain.read { try ticket.offer.prepare(deviceID: ticket.deviceID, signPub: signPub, plain: $0) }
        } catch { throw SealedAnswerError.notSealed }
        plain.wipe()
        do {
            let signature = try await signer.sign(prepared.bytesToSign())
            try Task.checkCancellation()
            return try prepared.finish(signature: signature, nowMs: nowMs())
        } catch {
            prepared.discard()
            switch error {
            case SecretApprovalError.cancelled, is CancellationError: throw SealedAnswerError.cancelled
            case SecretApprovalError.refused: throw SealedAnswerError.ownerNotConfirmed
            default: throw SealedAnswerError.notSealed
            }
        }
    }
}
