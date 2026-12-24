import Foundation

extension SettingsScheduledTaskEditorModel {
    /// Formats a webhook secret rotation error without leaking raw Swift/NSError dumps, internal bridge text,
    /// stack frames, or secret material (RN `settingsErrorCopy.ts` + `scheduled_tasks_rotate_signing_secret_failed`).
    public static func formatRotationError(_ error: any Error) -> String {
        let fallback = GoatL10n.string(.scheduledTasksRotateSigningSecretFailed)
        let candidateRaw: String?
        if let coreError = error as? GoatCoreError {
            switch coreError {
            case let .rpcFailure(message):
                candidateRaw = message
            case .environmentOffline, .authExpired, .remoteOutdated, .transportBackpressure:
                candidateRaw = coreError.errorDescription
            case .coreBindingNotAttached, .invalidPairingInput, .mcpAppRefused:
                return fallback
            }
        } else {
            // Never read raw `error.localizedDescription` for arbitrary Error/NSError types.
            candidateRaw = (error as? any LocalizedError)?.errorDescription
        }
        guard let raw = candidateRaw else { return fallback }
        let sanitized = ReviewAndDecisionsFormatting.settingsErrorMessage(raw: raw, fallback: fallback)
        guard sanitized != fallback else { return fallback }
        let rawRuntimeOrSecret = #"(?i)(The\s+operation\s+couldn[’']t\s+be\s+completed|Error\s+Domain=|NSURLError|NSCocoaError|POSIXError|CFNetwork|whsec_|Bearer\s+\S|secret\s*=|token\s*=)"#
        if sanitized.range(of: rawRuntimeOrSecret, options: .regularExpression) != nil {
            return fallback
        }
        return sanitized
    }
}
