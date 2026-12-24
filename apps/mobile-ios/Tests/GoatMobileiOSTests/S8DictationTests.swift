import XCTest
@testable import GoatMobileiOSCore
#if os(iOS) && canImport(Speech)
import Speech
#endif

/// U3-13: composer mic phases, labels and availability (RN `ComposerDictationControl.tsx:391-461`,
/// `voiceInputPresentation.ts:47-96`).
final class S8DictationTests: XCTestCase {
    func testIdleShowsStartDictationOnlyWhenATranscriberExists() {
        let idle = ComposerDictationButtons.resolve(state: .idle, isAvailable: true)
        XCTAssertEqual(idle.primary, .mic(accessibilityLabel: "Start dictation", opensSettings: false))
        XCTAssertNil(idle.cancelAccessibilityLabel)
        XCTAssertTrue(idle.showsSend)
        XCTAssertFalse(idle.showsStopAndSend)
        XCTAssertNil(ComposerDictationButtons.resolve(state: .idle, isAvailable: false).primary, "Mic hidden when unavailable")
    }

    func testPreparingRecordingAndTranscribingMatchRN() {
        let preparing = ComposerDictationButtons.resolve(state: VoiceInputState(phase: .preparing), isAvailable: true)
        XCTAssertEqual(preparing.cancelAccessibilityLabel, "Cancel dictation")
        XCTAssertEqual(preparing.primary, .confirm(accessibilityLabel: "Preparing", enabled: false))
        XCTAssertFalse(preparing.showsSend)
        XCTAssertFalse(preparing.showsStopAndSend)

        let recording = ComposerDictationButtons.resolve(
            state: VoiceInputState(phase: .recording, location: .thisDevice),
            isAvailable: true,
            elapsedSeconds: 75
        )
        XCTAssertEqual(recording.primary, .confirm(accessibilityLabel: "Finish dictation", enabled: true))
        XCTAssertEqual(recording.cancelAccessibilityLabel, "Cancel dictation")
        XCTAssertFalse(recording.showsSend)
        XCTAssertTrue(recording.showsStopAndSend)
        XCTAssertEqual(
            VoiceComposerPresentation.resolve(state: VoiceInputState(phase: .recording, location: .thisDevice), elapsedSeconds: 75)
                .statusLabel,
            "Recording 1:15 · on this device"
        )

        let transcribing = ComposerDictationButtons.resolve(state: VoiceInputState(phase: .transcribing), isAvailable: true)
        XCTAssertEqual(transcribing.primary, .confirm(accessibilityLabel: "Transcribing", enabled: false))
        XCTAssertFalse(transcribing.showsSend)
        XCTAssertFalse(transcribing.showsStopAndSend)
    }

    func testPermanentMicDenialOffersSettingsAndRetryErrorsKeepStart() {
        let denied = ComposerDictationButtons.resolve(
            state: VoiceInputState(phase: .error, errorMessage: "Microphone access is required for voice input.", errorAction: .openSettings),
            isAvailable: true
        )
        XCTAssertEqual(denied.primary, .mic(accessibilityLabel: "Open microphone settings", opensSettings: true))
        XCTAssertTrue(denied.showsSend)
        let retry = ComposerDictationButtons.resolve(
            state: VoiceInputState(phase: .error, errorMessage: "Could not complete voice input.", errorAction: .retry),
            isAvailable: true
        )
        XCTAssertEqual(retry.primary, .mic(accessibilityLabel: "Start dictation", opensSettings: false))
    }

    @MainActor
    func testOnDeviceTranscriberOnlyOnIOS26WithSpeechAnalyzer() {
        let transcriber = ComposerDictationEngine.onDeviceTranscriber(locale: Locale(identifier: "en-US"))
        #if os(iOS) && canImport(Speech)
        if #available(iOS 26.0, *) {
            // Present exactly when Apple's on-device transcriber is (the iOS 26 Simulator reports it unavailable).
            XCTAssertEqual(transcriber != nil, SpeechTranscriber.isAvailable)
            if transcriber != nil { XCTAssertEqual(transcriber?.location, .thisDevice) }
            XCTAssertEqual(ComposerDictationEngine.makeVoiceInput().isAvailable, SpeechTranscriber.isAvailable)
        } else {
            XCTAssertNil(transcriber)
        }
        #else
        XCTAssertNil(transcriber, "macOS SwiftPM has no on-device composer transcriber, so the mic stays hidden")
        XCTAssertFalse(ComposerDictationEngine.makeVoiceInput().isAvailable)
        #endif
    }

    func testComposerSourcePlacesMicBeforeTheTrailingControlAndStopAndSend() throws {
        let source = try ComposerSourceScan.composerSources()
        let mic = try XCTUnwrap(source.range(of: "ComposerDictationControl(\n                        voice: voice,"))
        let trailing = try XCTUnwrap(source.range(of: "case .trailing:\n                        trailingActionButton"))
        XCTAssertLessThan(mic.lowerBound, trailing.lowerBound)
        XCTAssertTrue(source.contains(#".accessibilityLabel(GoatL10n.sourceText("Stop and send"))"#))
    }
}
