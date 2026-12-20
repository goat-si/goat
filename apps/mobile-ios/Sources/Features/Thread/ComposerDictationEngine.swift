import Foundation
#if os(iOS) && canImport(Speech)
import AVFoundation
import Speech
#endif

/// Builds the composer's dictation model with Settings > Microphone environment selection,
/// on-device Apple iOS 26 `SpeechTranscriber`, and Pen HTTP `/api/voice/transcribe` fallback (`P1-09`).
@MainActor
enum ComposerDictationEngine {
    /// Lazily registered workspace client so composers outside Settings can resolve connected
    /// remote voice transcription targets without touching SQLite/Keychain pre-cutover.
    private static var sharedClientProvider: (@MainActor () -> (any GoatCoreClientProtocol)?)?

    static func registerClientProvider(_ provider: (@MainActor () -> (any GoatCoreClientProtocol)?)?) {
        sharedClientProvider = provider
    }

    static func makeVoiceInput(
        client: (any GoatCoreClientProtocol)? = nil,
        preferences: SettingsPreferences = .app,
        locale: Locale = .current,
        onDeviceFactory: @escaping @MainActor (Locale) -> (any VoiceAudioTranscribing)? = { onDeviceTranscriber(locale: $0) }
    ) -> VoiceInputViewModel {
        VoiceInputViewModel(
            recorder: AVFoundationVoiceRecorder(preferredMicrophoneOrder: {
                await MainActor.run { preferences.document.resolvedMicrophones }
            }),
            transcriberResolver: {
                resolveTranscriber(
                    client: client ?? sharedClientProvider?(),
                    preferences: preferences,
                    locale: locale,
                    onDeviceFactory: onDeviceFactory
                )
            }
        )
    }

    /// Resolves the active transcriber in RN priority order (`SettingsMicrophonePageModel.swift:41-47`,
    /// `voiceTranscription.ios.ts`, `mobileSpeechRequest.ts`):
    /// 1. Explicit Settings > Microphone `voiceTranscriptionEnvironmentId` when connected.
    /// 2. On-device iOS 26 `SpeechTranscriber` when available.
    /// 3. Connected host advertising `"speech"` via Pen HTTP `/api/voice/transcribe`.
    static func resolveTranscriber(
        client: (any GoatCoreClientProtocol)?,
        preferences: SettingsPreferences = .app,
        locale: Locale = .current,
        onDeviceFactory: @MainActor (Locale) -> (any VoiceAudioTranscribing)? = { onDeviceTranscriber(locale: $0) }
    ) -> (any VoiceAudioTranscribing)? {
        let voiceClient = client as? any GoatCoreVoiceTranscribing
        let targets = voiceClient?.availableVoiceTranscriptionTargets() ?? []
        let selectedEnvID = preferences.document.voiceTranscriptionEnvironmentId?
            .trimmingCharacters(in: .whitespacesAndNewlines)

        if let voiceClient, let selectedEnvID, !selectedEnvID.isEmpty,
           let matched = targets.first(where: { $0.id == selectedEnvID }) {
            return RemoteEnvironmentVoiceTranscriber(
                environmentID: matched.id,
                label: matched.label,
                locale: locale.identifier,
                client: voiceClient
            )
        }

        if let onDevice = onDeviceFactory(locale) {
            return onDevice
        }

        if let voiceClient, let fallback = targets.first(where: \.speechAvailable) {
            return RemoteEnvironmentVoiceTranscriber(
                environmentID: fallback.id,
                label: fallback.label,
                locale: locale.identifier,
                client: voiceClient
            )
        }
        return nil
    }

    static func onDeviceTranscriber(locale: Locale) -> (any VoiceAudioTranscribing)? {
        #if os(iOS) && canImport(Speech)
        if #available(iOS 26.0, *), SpeechTranscriber.isAvailable {
            return AppleOnDeviceVoiceTranscriber(locale: locale.identifier)
        }
        #endif
        return nil
    }
}

#if os(iOS) && canImport(Speech)
/// On-device transcription with `SpeechAnalyzer` + `SpeechTranscriber` (iOS 26), the native counterpart of RN's
/// `AppleTranscription` this-device path. Audio comes from the 11C recorder as a finished file.
@available(iOS 26.0, *)
struct AppleOnDeviceVoiceTranscriber: VoiceAudioTranscribing {
    let location: VoiceTranscriptionLocation = .thisDevice
    let locale: String

    func prepare() async throws {
        let transcriber = try await makeTranscriber()
        if let request = try await AssetInventory.assetInstallationRequest(supporting: [transcriber]) {
            try await request.downloadAndInstall()
        }
    }

    func transcribe(audioURL: URL) async throws -> String {
        let transcriber = try await makeTranscriber()
        let analyzer = SpeechAnalyzer(modules: [transcriber])
        let file = try AVAudioFile(forReading: audioURL)
        async let text: String = transcriber.results.reduce(into: "") { partial, result in
            partial += String(result.text.characters)
        }
        if let lastSample = try await analyzer.analyzeSequence(from: file) {
            try await analyzer.finalizeAndFinish(through: lastSample)
        } else {
            await analyzer.cancelAndFinishNow()
        }
        return try await text.trimmingCharacters(in: .whitespacesAndNewlines)
    }

    private func makeTranscriber() async throws -> SpeechTranscriber {
        guard let supported = await SpeechTranscriber.supportedLocale(equivalentTo: Locale(identifier: locale)) else {
            throw VoiceInputError.transcriberUnavailable
        }
        return SpeechTranscriber(locale: supported, preset: .transcription)
    }
}
#endif
