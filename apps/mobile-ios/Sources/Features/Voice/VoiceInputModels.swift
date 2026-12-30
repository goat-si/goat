import Foundation

#if canImport(AVFoundation)
import AVFoundation
#endif

/// Lifecycle phases of native iOS voice dictation, aligned 1:1 with
/// `packages/client-runtime/src/voice-input/controller.ts` plus explicit cancelled and
/// microphone permission-denied recovery states.
public enum VoiceInputPhase: String, Sendable, Equatable, Codable {
    case idle
    case preparing
    case recording
    case transcribing
    case cancelled
    case permissionDenied
    case error
}

/// Names the device performing speech transcription (on-device vs connected GOAT environment).
public enum VoiceTranscriptionLocation: Sendable, Equatable, Hashable {
    case thisDevice
    case remote(label: String)

    public var destinationLabel: String {
        switch self {
        case .thisDevice:
            return GoatL10n.sourceText("on this device")
        case .remote(let label):
            let trimmed = label.trimmingCharacters(in: .whitespacesAndNewlines)
            return trimmed.isEmpty ? GoatL10n.sourceText("on remote host") : GoatL10n.sourceTextInContext("dictation", "on \(trimmed)")
        }
    }
}

/// Actionable recovery path when voice dictation stops due to an error or permission denial.
public enum VoiceErrorAction: String, Sendable, Equatable, Codable {
    case retry
    case openSettings
}

/// Microphone authorization outcome matching RN `requestPermission`.
public struct VoicePermissionStatus: Sendable, Equatable {
    public let granted: Bool
    public let canAskAgain: Bool
    public let reason: String?

    public init(granted: Bool, canAskAgain: Bool, reason: String? = nil) {
        self.granted = granted
        self.canAskAgain = canAskAgain
        self.reason = reason
    }

    public static let granted = VoicePermissionStatus(granted: true, canAskAgain: true)
    public static let deniedCanRetry = VoicePermissionStatus(granted: false, canAskAgain: true)
    public static let deniedPermanently = VoicePermissionStatus(granted: false, canAskAgain: false)
}

/// Snapshot of the composer draft when voice dictation began, guarding against stale commits.
///
/// `selectionStart` and `selectionEnd` are extended grapheme cluster offsets (`String.count` units)
/// within `text`. Use `fromUTF16Selection(...)` when bridging from `UITextView`/`NSRange` UTF-16
/// offsets so emoji and combining scalars never split grapheme clusters.
public struct VoiceDraftSnapshot: Sendable, Equatable {
    public let ownerKey: String
    public let text: String
    public let selectionStart: Int
    public let selectionEnd: Int
    public let revision: Int

    public init(
        ownerKey: String,
        text: String,
        selectionStart: Int,
        selectionEnd: Int,
        revision: Int
    ) {
        self.ownerKey = ownerKey
        self.text = text
        self.selectionStart = selectionStart
        self.selectionEnd = selectionEnd
        self.revision = revision
    }

    /// Converts UTF-16 offsets (such as `NSRange` from `UITextView`) safely into grapheme offsets.
    public static func fromUTF16Selection(
        ownerKey: String,
        text: String,
        utf16Start: Int,
        utf16End: Int,
        revision: Int
    ) -> VoiceDraftSnapshot {
        let utf16 = text.utf16
        let clampedStart = min(max(0, utf16Start), utf16.count)
        let clampedEnd = min(max(clampedStart, utf16End), utf16.count)
        let startUTF16Index = utf16.index(utf16.startIndex, offsetBy: clampedStart)
        let endUTF16Index = utf16.index(utf16.startIndex, offsetBy: clampedEnd)
        let startIndex = String.Index(startUTF16Index, within: text) ?? text.endIndex
        let endIndex = String.Index(endUTF16Index, within: text) ?? text.endIndex
        let graphemeStart = text.distance(from: text.startIndex, to: startIndex)
        let graphemeEnd = text.distance(from: text.startIndex, to: endIndex)
        return VoiceDraftSnapshot(
            ownerKey: ownerKey,
            text: text,
            selectionStart: graphemeStart,
            selectionEnd: max(graphemeStart, graphemeEnd),
            revision: revision
        )
    }
}

/// Outcome of inserting a transcript into the captured composer draft.
public enum VoiceTranscriptCommitResult: Sendable, Equatable {
    case commit(text: String, cursor: Int)
    case stale
    case empty
}

/// Immutable state value emitted by `VoiceInputViewModel`.
public struct VoiceInputState: Sendable, Equatable {
    public let phase: VoiceInputPhase
    public let errorMessage: String?
    public let errorAction: VoiceErrorAction?
    public let location: VoiceTranscriptionLocation?
    public let lastTranscript: String?

    public init(
        phase: VoiceInputPhase,
        errorMessage: String? = nil,
        errorAction: VoiceErrorAction? = nil,
        location: VoiceTranscriptionLocation? = nil,
        lastTranscript: String? = nil
    ) {
        self.phase = phase
        self.errorMessage = errorMessage
        self.errorAction = errorAction
        self.location = location
        self.lastTranscript = lastTranscript
    }

    public static let idle = VoiceInputState(phase: .idle)

    /// True while voice input owns the composer session and blocks message submission.
    public var blocksSubmission: Bool {
        switch phase {
        case .preparing, .recording, .transcribing:
            return true
        case .idle, .cancelled, .permissionDenied, .error:
            return false
        }
    }
}

/// Leading chrome action for the voice dictation bar.
public enum VoiceLeadingAction: String, Sendable, Equatable {
    case cancel
}

/// Trailing primary chrome action for the voice dictation bar.
public enum VoiceTrailingAction: String, Sendable, Equatable {
    case mic
    case confirm
    case openSettings
}

/// Visual status category for the voice bar body.
public enum VoiceStatusKind: String, Sendable, Equatable {
    case active
    case permissionDenied
    case error
}

/// Derived presentation model matching RN `resolveVoiceComposerPresentation`.
public struct VoiceComposerPresentation: Sendable, Equatable {
    public let leadingAction: VoiceLeadingAction?
    public let trailingAction: VoiceTrailingAction
    public let showsSend: Bool
    public let statusKind: VoiceStatusKind?
    public let statusLabel: String?
    public let confirmationEnabled: Bool
    public let destination: String?

    public init(
        leadingAction: VoiceLeadingAction?,
        trailingAction: VoiceTrailingAction,
        showsSend: Bool,
        statusKind: VoiceStatusKind?,
        statusLabel: String?,
        confirmationEnabled: Bool,
        destination: String?
    ) {
        self.leadingAction = leadingAction
        self.trailingAction = trailingAction
        self.showsSend = showsSend
        self.statusKind = statusKind
        self.statusLabel = statusLabel
        self.confirmationEnabled = confirmationEnabled
        self.destination = destination
    }

    public static func formatElapsed(_ seconds: Int) -> String {
        let clamped = max(0, seconds)
        let minutes = clamped / 60
        let remainder = clamped % 60
        return "\(minutes):\(remainder < 10 ? "0" : "")\(remainder)"
    }

    public static func resolve(
        state: VoiceInputState,
        elapsedSeconds: Int
    ) -> VoiceComposerPresentation {
        let destination = state.location?.destinationLabel
        let destinationSuffix = destination.map { " · \($0)" } ?? ""

        switch state.phase {
        case .idle:
            return VoiceComposerPresentation(
                leadingAction: nil,
                trailingAction: .mic,
                showsSend: true,
                statusKind: nil,
                statusLabel: nil,
                confirmationEnabled: false,
                destination: destination
            )
        case .cancelled:
            return VoiceComposerPresentation(
                leadingAction: nil,
                trailingAction: .mic,
                showsSend: true,
                statusKind: nil,
                statusLabel: GoatL10n.sourceText("Dictation cancelled"),
                confirmationEnabled: false,
                destination: nil
            )
        case .permissionDenied:
            return VoiceComposerPresentation(
                leadingAction: nil,
                trailingAction: state.errorAction == .openSettings ? .openSettings : .mic,
                showsSend: true,
                statusKind: .permissionDenied,
                statusLabel: state.errorMessage ?? GoatL10n.sourceText("Microphone access is required for voice input."),
                confirmationEnabled: false,
                destination: nil
            )
        case .error:
            return VoiceComposerPresentation(
                leadingAction: nil,
                trailingAction: state.errorAction == .openSettings ? .openSettings : .mic,
                showsSend: true,
                statusKind: .error,
                statusLabel: state.errorMessage ?? GoatL10n.sourceText("Could not complete voice input."),
                confirmationEnabled: false,
                destination: nil
            )
        case .preparing:
            return VoiceComposerPresentation(
                leadingAction: .cancel,
                trailingAction: .confirm,
                showsSend: false,
                statusKind: .active,
                statusLabel: GoatL10n.sourceText("Preparing"),
                confirmationEnabled: false,
                destination: destination
            )
        case .recording:
            let time = formatElapsed(elapsedSeconds)
            return VoiceComposerPresentation(
                leadingAction: .cancel,
                trailingAction: .confirm,
                showsSend: false,
                statusKind: .active,
                statusLabel: GoatL10n.sourceText("Recording \(time)") + destinationSuffix,
                confirmationEnabled: true,
                destination: destination
            )
        case .transcribing:
            return VoiceComposerPresentation(
                leadingAction: .cancel,
                trailingAction: .confirm,
                showsSend: false,
                statusKind: .active,
                statusLabel: GoatL10n.sourceText("Transcribing") + destinationSuffix,
                confirmationEnabled: false,
                destination: destination
            )
        }
    }
}

/// Pure audio metering and waveform normalization matching `voiceInputMetering.ts`.
public enum VoiceInputMetering {
    public static let waveformSampleCount: Int = 64
    public static let compactWaveformBarCount: Int = 8
    public static let recordingLimitSeconds: Int = 5 * 60
    public static let noiseFloorDecibels: Double = -60.0
    public static let noiseFloorAmplitude: Double = pow(10.0, noiseFloorDecibels / 20.0)

    /// Converts dBFS metering values (`-60...0`) into perceptual `0...1` bar heights.
    public static func normalizeDecibels(_ decibels: Double?) -> Double {
        guard let decibels, decibels.isFinite else { return 0 }
        if decibels <= noiseFloorDecibels { return 0 }
        if decibels >= 0 { return 1 }

        let amplitude = pow(10.0, decibels / 20.0)
        let scaled = (amplitude - noiseFloorAmplitude) / (1.0 - noiseFloorAmplitude)
        guard scaled > 0 else { return 0 }
        return min(1.0, max(0.0, sqrt(scaled)))
    }

    /// Appends one normalized `0...1` sample into a fixed-length rolling waveform buffer.
    public static func appendNormalizedLevel(
        _ level: Double,
        to samples: [Double],
        capacity: Int = waveformSampleCount
    ) -> [Double] {
        guard capacity > 0 else { return [] }
        let clamped = level.isFinite ? min(1.0, max(0.0, level)) : 0
        var next: [Double]
        if samples.count >= capacity {
            next = Array(samples.suffix(capacity - 1))
        } else {
            next = Array(repeating: 0, count: capacity - 1 - samples.count) + samples
        }
        next.append(clamped)
        return next
    }
}

/// Pure transcript-into-draft insertion matching RN `resolveTranscriptCommit`
/// (`packages/client-runtime/src/voice-input/controller.ts:74-126`).
public enum VoiceTranscriptInserter {
    private static let spacelessLanguages: Set<String> = [
        "ja", "zh", "cmn", "yue", "th", "lo", "km", "my",
    ]
    private static let leftPunctuation: Set<Character> = [".", "!", "?", ",", ":", ";", ")", "]", "}", "'", "\""]
    private static let rightPunctuation: Set<Character> = ["(", "[", "{", "'", "\""]

    public static func resolveCommit(
        captured: VoiceDraftSnapshot,
        current: VoiceDraftSnapshot?,
        transcript: String,
        locale: String = "en-US"
    ) -> VoiceTranscriptCommitResult {
        guard let current,
              current.ownerKey == captured.ownerKey,
              current.text == captured.text,
              current.revision == captured.revision
        else {
            return .stale
        }

        let replacement = transcript.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !replacement.isEmpty else {
            return .empty
        }

        let characters = Array(captured.text)
        let start = min(max(0, captured.selectionStart), characters.count)
        let end = min(max(start, captured.selectionEnd), characters.count)
        let isEmptySelection = start == end
        let language = locale
            .split(whereSeparator: { $0 == "-" || $0 == "_" })
            .first?
            .lowercased() ?? ""

        var insertion = replacement
        if isEmptySelection && !spacelessLanguages.contains(language) {
            let isAuto = language == "auto"
            let leftChar = start > 0 ? characters[start - 1] : nil
            let rightChar = start < characters.count ? characters[start] : nil
            let firstReplacement = replacement.first
            let lastReplacement = replacement.last

            let leftMatchesEdge: Bool = leftChar.map { char in
                if isAuto {
                    return isASCIILetterOrDigit(char) || leftPunctuation.contains(char)
                }
                return char.isLetter || char.isNumber || leftPunctuation.contains(char)
            } ?? false

            let rightMatchesEdge: Bool = rightChar.map { char in
                if isAuto {
                    return isASCIILetterOrDigit(char) || rightPunctuation.contains(char)
                }
                return char.isLetter || char.isNumber || rightPunctuation.contains(char)
            } ?? false

            let autoLeftAllows = !isAuto || firstReplacement.map(isLatinOrDigit) ?? false
            let autoRightAllows = !isAuto || lastReplacement.map(isLatinOrDigit) ?? false

            let leftNeedsBoundary = autoLeftAllows
                && leftMatchesEdge
                && (rightChar.map(\.isWhitespace) ?? true)
            let rightNeedsBoundary = autoRightAllows
                && rightMatchesEdge
                && (leftChar.map(\.isWhitespace) ?? true)
            insertion = "\(leftNeedsBoundary ? " " : "")\(replacement)\(rightNeedsBoundary ? " " : "")"
        }

        let prefix = String(characters[0..<start])
        let suffix = String(characters[end..<characters.count])
        let merged = prefix + insertion + suffix
        let cursor = start + insertion.count
        return .commit(text: merged, cursor: cursor)
    }

    private static func isASCIILetterOrDigit(_ character: Character) -> Bool {
        guard let scalar = character.unicodeScalars.first, character.unicodeScalars.count == 1 else {
            return false
        }
        return (scalar >= "A" && scalar <= "Z")
            || (scalar >= "a" && scalar <= "z")
            || (scalar >= "0" && scalar <= "9")
    }

    private static func isLatinOrDigit(_ character: Character) -> Bool {
        if character.isNumber { return true }
        for scalar in character.unicodeScalars {
            let v = scalar.value
            if (0x0041...0x005A).contains(v)
                || (0x0061...0x007A).contains(v)
                || (0x00C0...0x024F).contains(v)
                || (0x1E00...0x1EFF).contains(v) {
                return true
            }
        }
        return false
    }
}

/// Domain errors thrown by voice recorder or transcriber implementations.
public enum VoiceInputError: Error, LocalizedError, Sendable, Equatable {
    case recorderUnavailable
    case transcriberUnavailable
    case unsupportedLocale
    case operationBusy
    case recordingInterrupted(String)
    case transcriptionFailed(String)

    public var errorDescription: String? {
        switch self {
        case .recorderUnavailable:
            return GoatL10n.sourceText("Could not start voice recording.")
        case .transcriberUnavailable:
            return GoatL10n.sourceText("Voice transcription is not available.")
        case .unsupportedLocale:
            return GoatL10n.sourceText("Voice transcription is not available for this language.")
        case .operationBusy:
            return GoatL10n.sourceText("Voice transcription is still finishing. Try again shortly.")
        case .recordingInterrupted(let message):
            return message.isEmpty ? GoatL10n.sourceText("Voice recording was interrupted.") : message
        case .transcriptionFailed(let message):
            return message.isEmpty ? GoatL10n.sourceText("Could not transcribe this recording.") : message
        }
    }
}

/// Dependency protocol for requesting microphone permission.
public protocol VoicePermissionAuthorizing: Sendable {
    func requestMicrophonePermission() async -> VoicePermissionStatus
}

/// Lifecycle callback emitted by an audio recorder (completion at duration limit or encode failure).
public enum VoiceRecordingEvent: Sendable, Equatable {
    case didFinish(sessionID: UUID, audioURL: URL?, successfully: Bool)
    case encodeError(sessionID: UUID, message: String)
}

/// Dependency protocol for audio capture and live dBFS metering.
public protocol VoiceAudioRecording: Sendable {
    func prepareToRecord() async throws
    func startRecording(maxDurationSeconds: Int) async throws
    func startRecording(sessionID: UUID, maxDurationSeconds: Int) async throws
    func stopRecording() async throws -> URL?
    func cancelRecording() async
    func releaseAudioSession() async
    func sampleDecibels() async -> Double?
    func setEventHandler(_ handler: (@Sendable (VoiceRecordingEvent) -> Void)?) async
}

public extension VoiceAudioRecording {
    func startRecording(sessionID: UUID, maxDurationSeconds: Int) async throws {
        _ = sessionID
        try await startRecording(maxDurationSeconds: maxDurationSeconds)
    }

    func releaseAudioSession() async {}

    func setEventHandler(_ handler: (@Sendable (VoiceRecordingEvent) -> Void)?) async {
        _ = handler
    }
}

/// Dependency protocol for turning recorded audio into text.
public protocol VoiceAudioTranscribing: Sendable {
    var location: VoiceTranscriptionLocation { get }
    var locale: String { get }
    /// When true, `prepare()` (e.g. remote `/api/voice/prewarm`) runs non-blocking in parallel with mic startup.
    var preparesInBackground: Bool { get }
    func prepare() async throws
    func transcribe(audioURL: URL) async throws -> String
}

public extension VoiceAudioTranscribing {
    var preparesInBackground: Bool { false }
}

/// System microphone permission adapter guarded by `#if canImport(AVFoundation)`.
///
/// Fails closed if `NSMicrophoneUsageDescription` is absent from `Info.plist` so invoking
/// microphone capture before integration wiring can never trigger an Apple TCC termination.
public struct SystemVoicePermissionAuthorizer: VoicePermissionAuthorizing {
    private let hasUsageDescription: @Sendable () -> Bool

    public init(
        hasUsageDescription: @escaping @Sendable () -> Bool = {
            let value = Bundle.main.object(forInfoDictionaryKey: "NSMicrophoneUsageDescription") as? String
            return value?.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty == false
        }
    ) {
        self.hasUsageDescription = hasUsageDescription
    }

    public func requestMicrophonePermission() async -> VoicePermissionStatus {
        guard hasUsageDescription() else {
            return VoicePermissionStatus(
                granted: false,
                canAskAgain: false,
                reason: "Microphone usage description is not configured in this build."
            )
        }
        #if canImport(AVFoundation)
        let current = AVAudioApplication.shared.recordPermission
        switch current {
        case .granted:
            return .granted
        case .denied:
            return .deniedPermanently
        case .undetermined:
            let granted = await AVAudioApplication.requestRecordPermission()
            return granted ? .granted : .deniedPermanently
        @unknown default:
            return .deniedPermanently
        }
        #else
        return .deniedPermanently
        #endif
    }
}

/// One available audio input port abstracted for testable preferred-microphone ordering (`P1-09`,
/// RN `apps/mobile/src/lib/microphonePriority.ts`).
public struct VoiceAudioInputDescriptor: Sendable, Equatable, Hashable {
    public let uid: String
    public let name: String
    public let kind: SettingsMicrophoneKind

    public init(uid: String, name: String, kind: SettingsMicrophoneKind) {
        self.uid = uid
        self.name = name
        self.kind = kind
    }
}

/// Pure microphone priority resolver matching `apps/mobile/src/lib/microphonePriority.ts`.
public enum VoiceMicrophonePriority {
    /// Picks the highest-ranked available input according to `preferredOrder` (exact device UID
    /// entries first in user order, then kind wildcards `.wired`/`.bluetooth`/`.carPlay`/`.builtIn`).
    public static func selectPreferredInput(
        available: [VoiceAudioInputDescriptor],
        preferredOrder: [SettingsMicrophoneEntry]
    ) -> VoiceAudioInputDescriptor? {
        guard !available.isEmpty else { return nil }
        let listedUIDs = Set(preferredOrder.compactMap { $0.isDevice ? $0.uid : nil })
        for entry in preferredOrder {
            if entry.isDevice, let uid = entry.uid {
                if let exact = available.first(where: { $0.uid == uid }) { return exact }
            } else if let byKind = available.first(where: { $0.kind == entry.kind && !listedUIDs.contains($0.uid) }) {
                return byKind
            }
        }
        return available.first
    }
}

/// Explicit fallback when no speech transcriber is wired for the current environment.
public struct UnavailableVoiceTranscriber: VoiceAudioTranscribing {
    public let location: VoiceTranscriptionLocation
    public let locale: String

    public init(location: VoiceTranscriptionLocation = .thisDevice, locale: String = "en-US") {
        self.location = location
        self.locale = locale
    }

    public func prepare() async throws {
        throw VoiceInputError.transcriberUnavailable
    }

    public func transcribe(audioURL: URL) async throws -> String {
        _ = audioURL
        throw VoiceInputError.transcriberUnavailable
    }
}
