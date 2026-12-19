import Foundation
import Observation

/// Delete account gate (SettingsAccountDeleteRouteScreen.tsx:71-212).
/// Phrase must equal DELETE ACCOUNT (goat2AccountClient.ts:13). Email matches case-insensitively when the account has one
/// and this is not a pending-deletion retry (SettingsAccountDeleteRouteScreen.tsx:108-116).
@Observable
@MainActor
public final class SettingsAccountDeleteViewModel {
    public var acknowledged = false
    public var typedEmail = ""
    public var typedPhrase = ""
    public private(set) var busy = false
    public private(set) var error: String?
    public private(set) var finishedNotice: SettingsAccountDeletedNotice?
    public private(set) var steps: [SettingsAccountStep] = []

    @ObservationIgnored private let machine: SettingsMachineRecord
    @ObservationIgnored private let service: any SettingsAccountServing
    private var status: SettingsAccountStatus

    public init(machine: SettingsMachineRecord, status: SettingsAccountStatus, service: any SettingsAccountServing) {
        self.machine = machine
        self.status = status
        self.service = service
    }

    public var title: String { status.deletionPending ? SettingsAccountCopy.completeTitle : SettingsAccountCopy.deleteTitle }
    public var expectedEmail: String { (status.account?.email ?? "").trimmingCharacters(in: .whitespacesAndNewlines) }
    public var requiresEmail: Bool { !status.deletionPending && !expectedEmail.isEmpty }
    public var activeRunsNote: String? {
        guard let count = status.activeRunsCount, count > 0 else { return nil }
        return "\(count) active agent run(s) on this computer"
    }

    public var canSubmit: Bool {
        !busy && acknowledged && phraseMatches && emailMatches
    }

    public func submit() async {
        guard canSubmit else { return }
        busy = true
        error = nil
        defer { busy = false }
        let email = requiresEmail ? typedEmail.trimmingCharacters(in: .whitespacesAndNewlines) : nil
        do {
            let outcome = try await service.deleteAccount(machineID: machine.id, phrase: typedPhrase, email: email)
            if !outcome.steps.isEmpty { steps = outcome.steps }
            if let next = outcome.status { status = next }
            if outcome.deleted {
                finishedNotice = SettingsAccountDeletedNotice(
                    partialWarnings: outcome.partialWarnings,
                    meshStillBound: outcome.status?.meshBound == true
                )
            } else if outcome.inFlight {
                error = outcome.message ?? SettingsAccountCopy.stillFinishing
            } else {
                error = outcome.message ?? SettingsAccountCopy.couldNotFinish
            }
        } catch let failure {
            error = SettingsHostErrorText.message(failure, fallback: SettingsAccountCopy.reachComputer)
        }
    }

    private var phraseMatches: Bool { typedPhrase == SettingsAccountCopy.deletePhrase }
    private var emailMatches: Bool {
        guard requiresEmail else { return true }
        return typedEmail.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() == expectedEmail.lowercased()
    }
}
