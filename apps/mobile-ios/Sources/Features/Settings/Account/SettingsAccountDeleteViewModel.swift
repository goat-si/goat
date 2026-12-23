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
    public private(set) var inFlight = false
    public private(set) var error: String?
    public private(set) var finishedNotice: SettingsAccountDeletedNotice?
    public private(set) var steps: [SettingsAccountStep] = []

    @ObservationIgnored private let machine: SettingsMachineRecord
    @ObservationIgnored private let service: any SettingsAccountServing
    @ObservationIgnored private let onCompleted: (@MainActor (SettingsAccountDeletedNotice) -> Void)?
    private var status: SettingsAccountStatus

    public init(
        machine: SettingsMachineRecord,
        status: SettingsAccountStatus,
        service: any SettingsAccountServing,
        onCompleted: (@MainActor (SettingsAccountDeletedNotice) -> Void)? = nil
    ) {
        self.machine = machine
        self.status = status
        self.service = service
        self.onCompleted = onCompleted
    }

    public var isCompletingDeletion: Bool { status.deletionPending }
    public var title: String { isCompletingDeletion ? SettingsAccountCopy.completeTitle : SettingsAccountCopy.deleteTitle }
    public var expectedEmail: String { (status.account?.email ?? "").trimmingCharacters(in: .whitespacesAndNewlines) }
    public var requiresEmail: Bool { !status.deletionPending && !expectedEmail.isEmpty }
    public var activeRunsNote: String? {
        guard let count = status.activeRunsCount, count > 0 else { return nil }
        return count == 1
            ? GoatL10n.sourceText("1 active agent run on this computer")
            : GoatL10n.sourceText("\(count) active agent runs on this computer")
    }

    public var controlsDisabled: Bool { busy || inFlight }

    public var canSubmit: Bool {
        !busy && !inFlight && acknowledged && phraseMatches && emailMatches
    }

    public var submitButtonLabel: String {
        if inFlight { return GoatL10n.sourceText("Checking deletion status…") }
        if busy { return GoatL10n.sourceText("Deleting account…") }
        return isCompletingDeletion ? GoatL10n.sourceText("Retry completing deletion") : GoatL10n.sourceText("Permanently delete account")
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
                let notice = SettingsAccountDeletedNotice(
                    partialWarnings: outcome.partialWarnings,
                    meshStillBound: outcome.status?.meshBound == true
                )
                finishedNotice = notice
                onCompleted?(notice)
            } else if outcome.inFlight {
                inFlight = true
                error = outcome.message ?? SettingsAccountCopy.stillFinishing
                await pollUntilSettled()
            } else {
                error = outcome.message ?? SettingsAccountCopy.couldNotFinish
            }
        } catch let failure {
            error = SettingsHostErrorText.message(failure, fallback: SettingsAccountCopy.reachComputer)
        }
    }

    private func pollUntilSettled() async {
        defer { inFlight = false }
        for _ in 0..<5 {
            try? await Task.sleep(for: .seconds(2))
            if Task.isCancelled { return }
            guard let refreshed = try? await service.loadStatus(machineID: machine.id) else { continue }
            status = refreshed
            if !refreshed.authenticated && !refreshed.deletionPending {
                let notice = SettingsAccountDeletedNotice(
                    partialWarnings: [],
                    meshStillBound: refreshed.meshBound
                )
                finishedNotice = notice
                onCompleted?(notice)
                error = nil
                return
            }
        }
    }

    private var phraseMatches: Bool { typedPhrase == SettingsAccountCopy.deletePhrase }
    private var emailMatches: Bool {
        guard requiresEmail else { return true }
        return typedEmail.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() == expectedEmail.lowercased()
    }
}
