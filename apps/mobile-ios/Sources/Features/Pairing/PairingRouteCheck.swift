import Foundation

/// Add route for one computer takes only that computer's invite (RN penHubPairing.ts verifyPenRoute).
public enum PairingRouteCheck {
    /// The node ID a Pen invite carries. A damaged or expired invite throws the reason the pairing itself would give.
    @MainActor
    public static func nodeID(in payload: String) throws -> String {
        let parsed: ParsedPairingInput
        do {
            parsed = try PairingLinkParser.parse(payload)
        } catch {
            throw PairingFailureReason.classify(error, direct: [], inviteVersion: PairingFailureReason.inviteVersion(in: payload)) ?? .codeDamaged
        }
        guard case .penQR(let invite) = parsed else { throw PenPairingFailure.decode(.link) }
        return invite.nodeID
    }

    /// Why this invite must not be dialled for `target`, or nil when it is that computer's own.
    static func refusal(target: String, inviteNodeID: String, paired: [PenPairedMachine], label: String?) -> String? {
        if let machine = paired.first(where: { $0.environmentId == target }) {
            return machine.nodeId == inviteNodeID ? nil : different(label ?? machine.label ?? machine.nodeId)
        }
        // A computer this phone knows only through the hub is listed under its node ID.
        if target == inviteNodeID { return nil }
        let isNodeID = target.range(of: "^[a-z2-7]{26}$", options: .regularExpression) != nil
        return isNodeID ? different(label ?? target) : cannotVerify()
    }

    private static func different(_ machine: String) -> String {
        SettingsL10n.pair(
            en: "This QR code is for a different machine. Scan the code shown on \(machine).",
            ko: "다른 기기의 QR 코드예요. \(machine)에 표시된 코드를 스캔하세요."
        )
    }

    private static func cannotVerify() -> String {
        SettingsL10n.pair(
            en: "GOAT cannot verify this machine. Pair it separately before adding a route.",
            ko: "이 기기를 확인할 수 없어요. 먼저 기기를 따로 연결한 뒤 경로를 추가하세요."
        )
    }
}
