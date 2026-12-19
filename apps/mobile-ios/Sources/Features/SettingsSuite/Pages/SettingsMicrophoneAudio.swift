import Foundation

#if os(iOS)
import AVFoundation

/// AVAudioSession record permission, behind the page's protocol so tests and macOS builds do not link it.
public final class AVAudioSessionMicrophonePermission: SettingsMicrophonePermissionReading {
    public init() {}

    public func current() async -> SettingsMicrophonePermission {
        switch AVAudioSession.sharedInstance().recordPermission {
        case .granted: .granted
        case .denied: .denied
        case .undetermined: .ask
        @unknown default: .ask
        }
    }

    public func request() async -> SettingsMicrophonePermission {
        let granted = await withCheckedContinuation { (continuation: CheckedContinuation<Bool, Never>) in
            AVAudioSession.sharedInstance().requestRecordPermission { continuation.resume(returning: $0) }
        }
        return granted ? .granted : .denied
    }
}
#endif

