import Foundation
import Network
#if canImport(AVFoundation)
@preconcurrency import AVFoundation
#endif
#if canImport(UIKit) && !os(macOS)
import UIKit
#endif

/// Camera permission through AVFoundation. Reading the status never prompts; only `requestAccess` does
/// (RN asks on the scanner tap, ConnectionsNewRouteScreen.tsx:665-683).
@MainActor
public final class SystemPairingCameraAccess: PairingCameraAccess {
    public init() {}

    public var isCameraAvailable: Bool {
        #if canImport(AVFoundation) && os(iOS)
        // Without NSCameraUsageDescription iOS terminates the app on access, so the card offers paste instead.
        return LiveQRScannerView.hasCameraUsageDescription() && AVCaptureDevice.default(for: .video) != nil
        #else
        return false
        #endif
    }

    public func currentStatus() -> CameraPermissionState {
        #if canImport(AVFoundation)
        switch AVCaptureDevice.authorizationStatus(for: .video) {
        case .authorized: return .granted
        case .denied: return .denied
        case .restricted: return .restricted
        case .notDetermined: return .undetermined
        @unknown default: return .undetermined
        }
        #else
        return .restricted
        #endif
    }

    public func requestAccess() async -> CameraPermissionResult {
        #if canImport(AVFoundation)
        switch currentStatus() {
        case .granted:
            return CameraPermissionResult(granted: true, canAskAgain: true)
        case .denied, .restricted:
            return CameraPermissionResult(granted: false, canAskAgain: false)
        case .undetermined:
            let granted = await AVCaptureDevice.requestAccess(for: .video)
            // iOS asks once; after a refusal only Settings can turn it on.
            return CameraPermissionResult(granted: granted, canAskAgain: false)
        }
        #else
        return CameraPermissionResult(granted: false, canAskAgain: false)
        #endif
    }
}

/// Reads the system pasteboard. iOS shows its own Allow Paste prompt; a refusal reads as no text.
@MainActor
public final class SystemPairingClipboard: PairingClipboard {
    public init() {}

    public func readText() async -> PairingClipboardResult {
        #if canImport(UIKit) && !os(macOS)
        guard UIPasteboard.general.hasStrings else { return .text("") }
        guard let text = UIPasteboard.general.string else { return .notPasted }
        return .text(text)
        #else
        return .failed
        #endif
    }
}

/// Whether the phone has any network path (RN networkStatus "offline").
@MainActor
public final class PairingNetworkMonitor {
    public static let shared = PairingNetworkMonitor()
    private let monitor = NWPathMonitor()
    private var offline = false

    private init() {
        monitor.pathUpdateHandler = { [weak self] path in
            let isOffline = path.status == .unsatisfied
            Task { @MainActor in self?.offline = isOffline }
        }
        monitor.start(queue: DispatchQueue(label: "goat.pairing.network"))
    }

    public func isOffline() -> Bool { offline }
}
