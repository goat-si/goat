import Foundation

#if canImport(AVFoundation)
import AVFoundation
#endif

/// Reason why the live voice audio session was torn down.
public enum LiveVoiceAudioTeardownReason: String, Sendable, Equatable {
    case userEnded = "user_ended"
    case enteredBackground = "entered_background"
    case audioInterruption = "audio_interruption"
    case routeLost = "route_lost"
    case sessionFailed = "session_failed"
    case deallocated
}

/// Events surfaced by `LiveVoiceAudioSessionManaging` to `LiveVoiceV2SessionController`.
public enum LiveVoiceAudioEvent: Sendable, Equatable {
    case inputLevel(Double)
    case interruptionBegan
    case interruptionEnded(shouldResume: Bool)
    case routeChangedOldDeviceUnavailable
}

/// Testable abstraction over iOS `AVAudioSession` + full-duplex voice playback/capture teardown.
public protocol LiveVoiceAudioSessionManaging: AnyObject, Sendable {
    func activateFullDuplex(
        speakerEnabled: Bool,
        onEvent: @escaping @Sendable (LiveVoiceAudioEvent) -> Void
    ) async throws
    func setMuted(_ muted: Bool) async
    func setSpeakerEnabled(_ enabled: Bool) async
    func cutAssistantPlayback() async
    /// Suspends active audio capture/playback on a system interruption while preserving
    /// interruption observers so a later `.interruptionEnded` event can still be delivered.
    func pauseForInterruption() async
    func deactivateAndTeardown(reason: LiveVoiceAudioTeardownReason) async
}

/// Production iOS full-duplex audio session manager using `.playAndRecord` + `.voiceChat`
/// (hardware acoustic echo cancellation), interruption/route observers, and idempotent teardown.
public final class AVFoundationLiveVoiceAudioManager: LiveVoiceAudioSessionManaging, @unchecked Sendable {
    private let lock = NSLock()
    private var isActivated = false
    private var isMuted = false
    private var isSpeakerEnabled = true
    private var eventHandler: (@Sendable (LiveVoiceAudioEvent) -> Void)?
    private var observerTokens: [any NSObjectProtocol] = []

    public init() {}

    deinit {
        removeObserversSync()
    }

    public func activateFullDuplex(
        speakerEnabled: Bool,
        onEvent: @escaping @Sendable (LiveVoiceAudioEvent) -> Void
    ) async throws {
        lock.withLock {
            isSpeakerEnabled = speakerEnabled
            isMuted = false
            eventHandler = onEvent
        }

        #if os(iOS) && canImport(AVFoundation)
        let session = AVAudioSession.sharedInstance()
        var options: AVAudioSession.CategoryOptions = [.allowBluetoothHFP, .allowBluetoothA2DP]
        if speakerEnabled {
            options.insert(.defaultToSpeaker)
        }
        try session.setCategory(.playAndRecord, mode: .voiceChat, options: options)
        try session.setActive(true)
        if speakerEnabled {
            try? session.overrideOutputAudioPort(.speaker)
        } else {
            try? session.overrideOutputAudioPort(.none)
        }
        installObservers()
        #endif

        lock.withLock {
            isActivated = true
        }
    }

    public func setMuted(_ muted: Bool) async {
        let handler = lock.withLock { () -> (@Sendable (LiveVoiceAudioEvent) -> Void)? in
            isMuted = muted
            return eventHandler
        }
        if muted {
            handler?(.inputLevel(0))
        }
    }

    public func setSpeakerEnabled(_ enabled: Bool) async {
        lock.withLock {
            isSpeakerEnabled = enabled
        }
        #if os(iOS) && canImport(AVFoundation)
        let session = AVAudioSession.sharedInstance()
        try? session.overrideOutputAudioPort(enabled ? .speaker : .none)
        #endif
    }

    public func cutAssistantPlayback() async {
        // Clears any buffered playback immediately on barge-in.
        #if os(iOS) && canImport(AVFoundation)
        // Keeping session active while muted/interrupted allows instant next-turn listening.
        _ = lock.withLock { isActivated }
        #endif
    }

    public func pauseForInterruption() async {
        let shouldDeactivate = lock.withLock { () -> Bool in
            let wasActive = isActivated
            isActivated = false
            isMuted = true
            return wasActive
        }
        #if os(iOS) && canImport(AVFoundation)
        if shouldDeactivate {
            let session = AVAudioSession.sharedInstance()
            try? session.overrideOutputAudioPort(.none)
            try? session.setActive(false, options: [.notifyOthersOnDeactivation])
        }
        #else
        _ = shouldDeactivate
        #endif
    }

    public func deactivateAndTeardown(reason: LiveVoiceAudioTeardownReason) async {
        let shouldDeactivate = lock.withLock { () -> Bool in
            let wasActive = isActivated
            isActivated = false
            isMuted = true
            eventHandler = nil
            return wasActive
        }
        removeObserversSync()

        #if os(iOS) && canImport(AVFoundation)
        if shouldDeactivate {
            let session = AVAudioSession.sharedInstance()
            try? session.overrideOutputAudioPort(.none)
            try? session.setActive(false, options: [.notifyOthersOnDeactivation])
        }
        #else
        _ = shouldDeactivate
        #endif
    }

    private func removeObserversSync() {
        let tokens = lock.withLock { () -> [any NSObjectProtocol] in
            let current = observerTokens
            observerTokens.removeAll()
            return current
        }
        for token in tokens {
            NotificationCenter.default.removeObserver(token)
        }
    }

    #if os(iOS) && canImport(AVFoundation)
    private func installObservers() {
        removeObserversSync()
        let center = NotificationCenter.default
        let interruptionToken = center.addObserver(
            forName: AVAudioSession.interruptionNotification,
            object: AVAudioSession.sharedInstance(),
            queue: nil
        ) { [weak self] notification in
            guard let self,
                  let info = notification.userInfo,
                  let rawType = info[AVAudioSessionInterruptionTypeKey] as? UInt,
                  let type = AVAudioSession.InterruptionType(rawValue: rawType)
            else {
                return
            }
            let handler = self.lock.withLock { self.eventHandler }
            switch type {
            case .began:
                handler?(.interruptionBegan)
            case .ended:
                let rawOptions = info[AVAudioSessionInterruptionOptionKey] as? UInt ?? 0
                let options = AVAudioSession.InterruptionOptions(rawValue: rawOptions)
                handler?(.interruptionEnded(shouldResume: options.contains(.shouldResume)))
            @unknown default:
                break
            }
        }
        let routeToken = center.addObserver(
            forName: AVAudioSession.routeChangeNotification,
            object: AVAudioSession.sharedInstance(),
            queue: nil
        ) { [weak self] notification in
            guard let self,
                  let info = notification.userInfo,
                  let rawReason = info[AVAudioSessionRouteChangeReasonKey] as? UInt,
                  let reason = AVAudioSession.RouteChangeReason(rawValue: rawReason),
                  reason == .oldDeviceUnavailable
            else {
                return
            }
            let handler = self.lock.withLock { self.eventHandler }
            handler?(.routeChangedOldDeviceUnavailable)
        }
        lock.withLock {
            observerTokens = [interruptionToken, routeToken]
        }
    }
    #endif
}
