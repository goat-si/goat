import Foundation
#if canImport(AVFoundation)
import AVFoundation
#endif

#if canImport(AVFoundation)
private final class AVAudioRecorderDelegateBridge: NSObject, AVAudioRecorderDelegate, @unchecked Sendable {
    private let lock = NSLock()
    private weak var expectedRecorder: AVAudioRecorder?
    private let sessionID: UUID
    private let recordingURL: URL
    private var handler: (@Sendable (VoiceRecordingEvent) -> Void)?
    private var isActive = true

    init(expectedRecorder: AVAudioRecorder, sessionID: UUID, recordingURL: URL, handler: (@Sendable (VoiceRecordingEvent) -> Void)?) {
        self.expectedRecorder = expectedRecorder; self.sessionID = sessionID; self.recordingURL = recordingURL; self.handler = handler
    }

    func invalidate() { lock.withLock { isActive = false; handler = nil } }

    func audioRecorderDidFinishRecording(_ recorder: AVAudioRecorder, successfully flag: Bool) {
        let (active, expected, callback) = lock.withLock { () -> (Bool, AVAudioRecorder?, (@Sendable (VoiceRecordingEvent) -> Void)?) in
            defer { isActive = false }
            return (isActive, expectedRecorder, handler)
        }
        guard active, let expected, recorder === expected, let callback else { return }
        callback(.didFinish(sessionID: sessionID, audioURL: recordingURL, successfully: flag))
    }

    func audioRecorderEncodeErrorDidOccur(_ recorder: AVAudioRecorder, error: (any Error)?) {
        let (active, expected, callback) = lock.withLock { () -> (Bool, AVAudioRecorder?, (@Sendable (VoiceRecordingEvent) -> Void)?) in
            defer { isActive = false }
            return (isActive, expectedRecorder, handler)
        }
        guard active, let expected, recorder === expected, let callback else { return }
        callback(.encodeError(sessionID: sessionID, message: error?.localizedDescription ?? GoatL10n.sourceText("Voice recording was interrupted.")))
    }
}
#endif

/// AVFoundation audio recorder actor guarded by `#if canImport(AVFoundation)` so macOS SwiftPM
/// and iOS targets compile cleanly with zero platform bleed.
public actor AVFoundationVoiceRecorder: VoiceAudioRecording {
    #if canImport(AVFoundation)
    private var recorder: AVAudioRecorder?
    private var activeDelegate: AVAudioRecorderDelegateBridge?
    #endif
    private var recordingURL: URL?
    private var eventHandler: (@Sendable (VoiceRecordingEvent) -> Void)?
    private let preferredMicrophoneOrder: @Sendable () async -> [SettingsMicrophoneEntry]

    public init(
        preferredMicrophoneOrder: @escaping @Sendable () async -> [SettingsMicrophoneEntry] = {
            await MainActor.run { SettingsPreferences.app.document.resolvedMicrophones }
        }
    ) {
        self.preferredMicrophoneOrder = preferredMicrophoneOrder
    }

    public func setEventHandler(_ handler: (@Sendable (VoiceRecordingEvent) -> Void)?) async { eventHandler = handler }

    public func prepareToRecord() async throws {
        #if canImport(AVFoundation)
        activeDelegate?.invalidate(); activeDelegate = nil
        #if os(iOS)
        let session = AVAudioSession.sharedInstance()
        try session.setCategory(.playAndRecord, mode: .default, options: [.defaultToSpeaker, .allowBluetoothHFP])
        try session.setActive(true)
        let preferredOrder = await preferredMicrophoneOrder()
        if let availablePorts = session.availableInputs, !availablePorts.isEmpty {
            let descriptors = availablePorts.map { VoiceAudioInputDescriptor(uid: $0.uid, name: $0.portName, kind: Self.microphoneKind(for: $0.portType)) }
            if let chosen = VoiceMicrophonePriority.selectPreferredInput(available: descriptors, preferredOrder: preferredOrder),
               let port = availablePorts.first(where: { $0.uid == chosen.uid }) {
                try? session.setPreferredInput(port)
            }
        }
        #endif
        let fileURL = FileManager.default.temporaryDirectory.appendingPathComponent("goat-voice-\(UUID().uuidString).wav")
        let settings: [String: Any] = [
            AVFormatIDKey: Int(kAudioFormatLinearPCM), AVSampleRateKey: 16_000.0, AVNumberOfChannelsKey: 1,
            AVLinearPCMBitDepthKey: 16, AVLinearPCMIsFloatKey: false, AVLinearPCMIsBigEndianKey: false,
        ]
        let audioRecorder = try AVAudioRecorder(url: fileURL, settings: settings)
        audioRecorder.isMeteringEnabled = true
        guard audioRecorder.prepareToRecord() else { throw VoiceInputError.recorderUnavailable }
        self.recordingURL = fileURL; self.recorder = audioRecorder
        #else
        throw VoiceInputError.recorderUnavailable
        #endif
    }

    public func startRecording(maxDurationSeconds: Int) async throws {
        try await startRecording(sessionID: UUID(), maxDurationSeconds: maxDurationSeconds)
    }

    public func startRecording(sessionID: UUID, maxDurationSeconds: Int) async throws {
        #if canImport(AVFoundation)
        guard let recorder, let recordingURL else { throw VoiceInputError.recorderUnavailable }
        activeDelegate?.invalidate()
        let bridge = AVAudioRecorderDelegateBridge(expectedRecorder: recorder, sessionID: sessionID, recordingURL: recordingURL, handler: eventHandler)
        activeDelegate = bridge; recorder.delegate = bridge
        guard recorder.record(forDuration: TimeInterval(max(1, maxDurationSeconds))) else {
            bridge.invalidate(); activeDelegate = nil
            throw VoiceInputError.recorderUnavailable
        }
        #else
        _ = sessionID; _ = maxDurationSeconds; throw VoiceInputError.recorderUnavailable
        #endif
    }

    public func stopRecording() async throws -> URL? {
        #if canImport(AVFoundation)
        activeDelegate?.invalidate(); activeDelegate = nil
        recorder?.delegate = nil; recorder?.stop(); recorder = nil
        #if os(iOS)
        try? AVAudioSession.sharedInstance().setActive(false, options: .notifyOthersOnDeactivation)
        #endif
        let finishedURL = recordingURL; recordingURL = nil
        return finishedURL
        #else
        return nil
        #endif
    }

    public func cancelRecording() async {
        #if canImport(AVFoundation)
        activeDelegate?.invalidate(); activeDelegate = nil
        recorder?.delegate = nil; recorder?.stop(); recorder?.deleteRecording(); recorder = nil
        #if os(iOS)
        try? AVAudioSession.sharedInstance().setActive(false, options: .notifyOthersOnDeactivation)
        #endif
        #endif
        if let url = recordingURL { try? FileManager.default.removeItem(at: url); recordingURL = nil }
    }

    public func releaseAudioSession() async {
        #if canImport(AVFoundation)
        activeDelegate?.invalidate(); activeDelegate = nil; recorder?.delegate = nil; recorder = nil
        #if os(iOS)
        try? AVAudioSession.sharedInstance().setActive(false, options: .notifyOthersOnDeactivation)
        #endif
        #endif
        recordingURL = nil
    }

    public func sampleDecibels() async -> Double? {
        #if canImport(AVFoundation)
        guard let recorder, recorder.isRecording else { return nil }
        recorder.updateMeters()
        return Double(recorder.averagePower(forChannel: 0))
        #else
        return nil
        #endif
    }

    #if os(iOS) && canImport(AVFoundation)
    private static func microphoneKind(for portType: AVAudioSession.Port) -> SettingsMicrophoneKind {
        switch portType {
        case .bluetoothHFP, .bluetoothA2DP, .bluetoothLE: return .bluetooth
        case .carAudio: return .carPlay
        case .headsetMic, .usbAudio, .lineIn: return .wired
        default: return .builtIn
        }
    }
    #endif
}
