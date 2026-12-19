import Foundation
import Observation

@Observable
@MainActor
public final class PairingViewModel: Identifiable {
    public nonisolated var id: ObjectIdentifier { ObjectIdentifier(self) }
    public let client: any GoatCoreClientProtocol
    public let identity: GoatAppIdentity
    public let cutoverGate: BootstrapCutoverGate?

    public var migrator: LegacyExpoSecureStoreMigrator? {
        cutoverGate?.migrator
    }

    public var selectedInputTab: PairingInputTab = .qrScan
    public var qrPayloadText: String = ""
    public var pairingLinkText: String = ""
    public var manualCodeText: String = ""
    public private(set) var submissionState: PairingSubmissionState = .idle
    public private(set) var cutoverState: KeychainCutoverMigrationState

    private var submissionGeneration: UInt64 = 0

    public init(
        client: any GoatCoreClientProtocol,
        identity: GoatAppIdentity = .current(),
        cutoverGate: BootstrapCutoverGate? = nil,
        migrator: LegacyExpoSecureStoreMigrator? = nil,
        initialCutoverState: KeychainCutoverMigrationState = .idle
    ) {
        self.client = client
        self.identity = identity
        self.cutoverGate = cutoverGate ?? migrator.map { BootstrapCutoverGate(migrator: $0) }
        self.cutoverState = initialCutoverState
    }

    public var activeRoutePreview: PairingRoutePreview {
        switch selectedInputTab {
        case .qrScan:
            return PairingRoutePreview.infer(from: qrPayloadText)
        case .pairingLink:
            return PairingRoutePreview.infer(from: pairingLinkText)
        case .manualCode:
            return PairingRoutePreview(
                routeKind: .penRelay,
                detailText: "Manual code exchanges pairing ticket via Pen 2 relay"
            )
        }
    }

    public func submitQRPayload() async {
        let trimmed = qrPayloadText.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else {
            submissionState = .failed("Paste a GOAT QR payload before connecting.")
            return
        }
        await submit(.qrPayload(trimmed))
    }

    public func submitPairingLink() async {
        let trimmed = pairingLinkText.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else {
            submissionState = .failed("Paste a pairing link before connecting.")
            return
        }
        await submit(.pairingURI(trimmed))
    }

    public func submitManualCode() async {
        let trimmed = manualCodeText.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else {
            submissionState = .failed("Enter a pairing code before connecting.")
            return
        }
        await submit(.manualCode(trimmed))
    }

    public func reconnect(machine: MachineSummary) async -> MachineSummary? {
        guard !submissionState.isBusy else { return nil }
        submissionGeneration &+= 1
        let gen = submissionGeneration
        submissionState = .reconnecting(machineName: machine.name)
        do {
            let reconnected = try await client.reconnectMachine(id: machine.id)
            guard gen == submissionGeneration else { return nil }
            submissionState = .paired(reconnected)
            return reconnected
        } catch let error as GoatCoreError {
            guard gen == submissionGeneration else { return nil }
            apply(coreError: error)
            return nil
        } catch {
            guard gen == submissionGeneration else { return nil }
            submissionState = .failed(error.localizedDescription)
            return nil
        }
    }

    public func runCutoverMigration(waitForUnlock: Bool = false) async {
        guard let cutoverGate else { return }
        if !waitForUnlock && !cutoverGate.migrator.isProtectedDataAvailableNow {
            cutoverState = .waitingForDeviceUnlock
            return
        }
        cutoverState = .migrating
        cutoverState = await cutoverGate.awaitMigration(waitForUnlock: waitForUnlock).uiState
    }

    public func retryCutoverMigration() async {
        await runCutoverMigration(waitForUnlock: true)
    }

    public func resetState() {
        submissionGeneration &+= 1
        submissionState = .idle
    }

    private func submit(_ input: PairingMethodInput) async {
        guard !submissionState.isBusy else { return }
        submissionGeneration &+= 1
        let gen = submissionGeneration

        submissionState = .validating
        if let validationError = validate(input) {
            submissionState = .failed(validationError)
            return
        }
        submissionState = .submitting
        do {
            let machine = try await client.pairMachine(input: input)
            guard gen == submissionGeneration else { return }
            submissionState = .paired(machine)
        } catch let error as GoatCoreError {
            guard gen == submissionGeneration else { return }
            apply(coreError: error)
        } catch {
            guard gen == submissionGeneration else { return }
            submissionState = .failed(error.localizedDescription)
        }
    }

    private func validate(_ input: PairingMethodInput) -> String? {
        switch input {
        case .qrPayload(let raw):
            return raw.contains("://") ? nil : "QR payload must contain a valid pairing URL."
        case .pairingURI(let uri):
            return uri.contains("://")
                ? nil
                : "Enter a valid pairing link (e.g. \(identity.urlScheme)://pair/...)."
        case .manualCode(let code):
            return code.count >= 6 ? nil : "Pairing code must be at least 6 characters."
        }
    }

    private func apply(coreError: GoatCoreError) {
        switch coreError {
        case .environmentOffline(let env):
            submissionState = .offline("Host \(env) is unreachable. Verify it is awake and on network.")
        case .authExpired(let env):
            submissionState = .authExpired("Pairing credentials for \(env) expired. Paste a fresh QR payload or pairing link.")
        case .invalidPairingInput(let reason):
            submissionState = .failed(reason)
        case .coreBindingNotAttached, .rpcFailure:
            submissionState = .failed(coreError.localizedDescription)
        }
    }
}
