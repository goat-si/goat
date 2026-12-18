import Foundation
import Observation
#if canImport(UIKit)
import UIKit
#endif

/// Presentation ViewModel for the M4-C Diagnostics surface handling health inspection,
/// fail-closed redacted copy/export, and confirmed volatile cache clearing.
@Observable
@MainActor
public final class DiagnosticsViewModel {
    public let service: any DiagnosticsServiceProtocol
    public let identity: GoatAppIdentity
    private let copyToClipboard: @Sendable (String) -> Void

    public private(set) var loadState: DiagnosticsLoadState = .idle
    public var pendingConfirmation: PendingDiagnosticsConfirmation?
    public private(set) var lastExportedBundle: RedactedDiagnosticsExport?
    public private(set) var isPerformingAction: Bool = false
    public private(set) var statusBannerMessage: String?
    public private(set) var actionErrorMessage: String?

    private var loadGeneration: UInt64 = 0

    public init(
        service: any DiagnosticsServiceProtocol,
        identity: GoatAppIdentity = .preview,
        copyToClipboard: (@Sendable (String) -> Void)? = nil
    ) {
        self.service = service
        self.identity = identity
        if let copyToClipboard {
            self.copyToClipboard = copyToClipboard
        } else {
            self.copyToClipboard = { text in
                #if canImport(UIKit)
                Task { @MainActor in
                    UIPasteboard.general.string = text
                }
                #else
                _ = text
                #endif
            }
        }
    }

    public var snapshot: DiagnosticsBundleSnapshot? {
        if case .loaded(let snap) = loadState { return snap }
        return nil
    }

    public func load(preserveBanner: Bool = false) async {
        loadGeneration &+= 1
        let gen = loadGeneration
        loadState = .loading
        actionErrorMessage = nil
        if !preserveBanner {
            statusBannerMessage = nil
        }
        do {
            let loaded = try await service.loadDiagnostics(identity: identity)
            guard gen == loadGeneration else { return }
            loadState = .loaded(loaded)
        } catch {
            guard gen == loadGeneration else { return }
            loadState = .failed(error.localizedDescription)
        }
    }

    /// Generates a fail-closed redacted bundle and copies it to the clipboard.
    @discardableResult
    public func copyRedactedBundle() async -> RedactedDiagnosticsExport? {
        guard !isPerformingAction else { return nil }
        isPerformingAction = true
        actionErrorMessage = nil
        defer { isPerformingAction = false }

        do {
            let rawExport = try await service.buildRedactedExport(identity: identity)
            let verifiedPayload = try DiagnosticsRedactor.safeRedactedExport(rawExport.payload)
            let safeExport = RedactedDiagnosticsExport(filename: rawExport.filename, payload: verifiedPayload)
            copyToClipboard(safeExport.payload)
            lastExportedBundle = safeExport
            statusBannerMessage = "Copied redacted bundle (\(safeExport.lineCount) lines; secrets scrubbed)."
            return safeExport
        } catch {
            actionErrorMessage = error.localizedDescription
            return nil
        }
    }

    /// Prepares a verified redacted bundle for file export / share sheet without touching raw secrets.
    @discardableResult
    public func exportRedactedBundle() async -> RedactedDiagnosticsExport? {
        guard !isPerformingAction else { return nil }
        isPerformingAction = true
        actionErrorMessage = nil
        defer { isPerformingAction = false }

        do {
            let rawExport = try await service.buildRedactedExport(identity: identity)
            let verifiedPayload = try DiagnosticsRedactor.safeRedactedExport(rawExport.payload)
            let safeExport = RedactedDiagnosticsExport(filename: rawExport.filename, payload: verifiedPayload)
            lastExportedBundle = safeExport
            statusBannerMessage = "Prepared redacted export \(safeExport.filename)."
            return safeExport
        } catch {
            actionErrorMessage = error.localizedDescription
            return nil
        }
    }

    public func requestClearVolatileCacheConfirmation() {
        guard let storage = snapshot?.storage else { return }
        pendingConfirmation = .clearVolatileCache(
            volatileFormattedSize: storage.formattedTotalVolatile,
            preservedCredentialsCount: storage.pairedMachineCredentialsCount
        )
    }

    public func cancelConfirmation() {
        pendingConfirmation = nil
    }

    public func confirmClearVolatileCache() async {
        guard pendingConfirmation != nil, !isPerformingAction else { return }
        pendingConfirmation = nil
        isPerformingAction = true
        actionErrorMessage = nil
        defer { isPerformingAction = false }

        do {
            let updatedStorage = try await service.clearVolatileCache()
            if case .loaded(let existing) = loadState {
                loadState = .loaded(existing.updatingStorage(updatedStorage))
            }
            statusBannerMessage = "Cleared volatile cache. Preserved \(updatedStorage.pairedMachineCredentialsCount) paired host credential(s)."
        } catch {
            actionErrorMessage = error.localizedDescription
        }
    }
}
