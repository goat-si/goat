import SwiftUI
#if canImport(AVFoundation)
@preconcurrency import AVFoundation
#endif

/// Live QR camera preview for the pairing scan card (RN expo-camera `CameraView` with `enableTorch`).
/// Every decoded QR string goes to `onScan`; Add Environment decides what it is.
public struct LiveQRScannerView: View {
    public let isRunning: Bool
    public let torchOn: Bool
    public let onScan: @MainActor (String) -> Void

    public init(isRunning: Bool, torchOn: Bool, onScan: @escaping @MainActor (String) -> Void) {
        self.isRunning = isRunning
        self.torchOn = torchOn
        self.onScan = onScan
    }

    public var body: some View {
        #if canImport(UIKit) && canImport(AVFoundation) && !os(macOS)
        QRCapturePreviewRepresentable(isRunning: isRunning, torchOn: torchOn, onDetectedQRCode: onScan)
            .accessibilityLabel(GoatL10n.sourceText("QR code scanner active. Point camera at GOAT Desktop."))
        #else
        Color.black
        #endif
    }

    /// Whether `NSCameraUsageDescription` is present and non-empty; without it iOS terminates the app on access.
    public nonisolated static func hasCameraUsageDescription(
        in infoDictionary: [String: Any]? = Bundle.main.infoDictionary
    ) -> Bool {
        guard let raw = infoDictionary?["NSCameraUsageDescription"] as? String else { return false }
        return !raw.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    public nonisolated static func resolveHardwarePermissionState(
        infoDictionary: [String: Any]? = Bundle.main.infoDictionary
    ) -> QRCameraPermissionState {
        #if canImport(UIKit) && canImport(AVFoundation) && !os(macOS)
        #if targetEnvironment(simulator)
        return .unavailable
        #else
        guard hasCameraUsageDescription(in: infoDictionary), AVCaptureDevice.default(for: .video) != nil else {
            return .unavailable
        }
        switch AVCaptureDevice.authorizationStatus(for: .video) {
        case .authorized: return .authorized
        case .notDetermined: return .notDetermined
        case .denied: return .denied
        case .restricted: return .restricted
        @unknown default: return .denied
        }
        #endif
        #else
        return .unavailable
        #endif
    }
}
