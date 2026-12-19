import Foundation
#if os(iOS) && canImport(Speech)
import AVFoundation
import Speech
#endif

/// Builds the composer's dictation model. RN transcribes on this device with Apple's iOS 26 speech analyzer first
/// (`voiceTranscription.ios.ts:58-79`); without it (pre-iOS 26, macOS, unsupported locale) there is no
/// transcriber, `VoiceInputViewModel.isAvailable` is false and the mic is hidden (`ComposerDictationControl.tsx:446`).
@MainActor
enum ComposerDictationEngine {
    static func makeVoiceInput(locale: Locale = .current) -> VoiceInputViewModel {
        VoiceInputViewModel(transcriber: onDeviceTranscriber(locale: locale))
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
