import Foundation

#if os(iOS)
import AVFoundation

/// AVAudioApplication record permission, behind the page's protocol so tests and macOS builds do not link it.
public final class AVAudioSessionMicrophonePermission: SettingsMicrophonePermissionReading {
    public init() {}

    public func current() async -> SettingsMicrophonePermission {
        switch AVAudioApplication.shared.recordPermission {
        case .granted: .granted
        case .denied: .denied
        case .undetermined: .ask
        @unknown default: .ask
        }
    }

    public func request() async -> SettingsMicrophonePermission {
        await AVAudioApplication.requestRecordPermission() ? .granted : .denied
    }
}
#endif

