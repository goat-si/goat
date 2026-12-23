#if os(macOS)
import WebKit
import XCTest
@testable import GoatMobileiOSCore

/// The page itself, in the system's web view, with a made-up microphone in place of the real one.
extension Build26LiveVoiceWebRTCTests {
    /// Stands in for the microphone, and for the provider at the other end of the line.
    private static let stage = """
    navigator.mediaDevices.getUserMedia = async () => {
      window.mic = new AudioContext().createMediaStreamDestination().stream;
      return window.mic;
    };
    window.heard = new Promise(hear => { window.hear = hear; });
    window.line = new Promise(open => { window.opened = open; });
    window.answer = async offer => {
      const far = window.far = new RTCPeerConnection();
      far.ondatachannel = e => { window.opened(e.channel); e.channel.onmessage = m => window.hear(m.data); };
      await far.setRemoteDescription({type:'offer',sdp:offer});
      await far.setLocalDescription(await far.createAnswer());
      // A busy machine lists its addresses late, or never says that the list is complete. Each side gets them as they come.
      const late = [];
      far.onicecandidate = e => { if (e.candidate) late.push(e.candidate); };
      setInterval(() => {
        if (peer.remoteDescription) late.splice(0).forEach(c => peer.addIceCandidate(c).catch(() => {}));
      }, 20);
      peer.onicecandidate = e => { if (e.candidate) far.addIceCandidate(e.candidate).catch(() => {}); };
      return far.localDescription.sdp;
    };
    """

    /// What the page answers, as JSON. A script that throws fails the test with its own words.
    private func ask(_ view: WKWebView, _ script: String, _ arguments: [String: String] = [:], line: UInt = #line) async throws -> Any? {
        let answer: String = await withCheckedContinuation { next in
            view.callAsyncJavaScript(
                "try { return JSON.stringify([await (async () => { \(script) })() ?? null]); } catch (e) { return 'threw ' + e; }",
                arguments: arguments, in: nil, in: .page
            ) { result in
                switch result {
                case .success(let value): next.resume(returning: value as? String ?? "no answer")
                case .failure(let error): next.resume(returning: "failed \((error as NSError).userInfo)")
                }
            }
        }
        let list = try? JSONSerialization.jsonObject(with: Data(answer.utf8)) as? [Any]
        XCTAssertNotNil(list, answer, line: line)
        return list?.first
    }

    func testThePageTalksWebRTCWithTheSystemWebView() async throws {
        let peer = LiveVoiceRtcWebPeer(
            forwardsProviderEvents: true, userScripts: [WKUserScript(source: Self.stage, injectionTime: .atDocumentStart, forMainFrameOnly: true)]
        )
        var events: [LiveVoiceRtcEvent] = []
        peer.onEvent = { events.append($0) }
        peer.start()
        await wait("offer or refusal") { !events.isEmpty }
        guard case .offer(let sdp)? = events.first else { return XCTFail("\(events)") }
        XCTAssertTrue(sdp.contains("m=audio") && sdp.contains("m=application"), sdp)
        XCTAssertLessThanOrEqual(sdp.unicodeScalars.count, 65_536)
        let view = try XCTUnwrap(peer.webView)
        let enabledBefore = try await ask(view, "return window.mic.getAudioTracks()[0].enabled") as? Bool
        XCTAssertEqual(enabledBefore, false, "Nothing is sent before the call knows whether it is muted")

        let far = try await ask(view, "return await window.answer(offer)", ["offer": sdp]) as? String
        let answer = try XCTUnwrap(far)
        peer.send(LiveVoiceRtcCommand(answer: answer, mute: false, speaker: true))
        await wait("connected") { events.contains(.connected) && events.contains(.channelOpen) || events.contains(.failed(nil)) }
        XCTAssertFalse(events.contains(.failed(nil)), "\(events)")
        let enabled = try await ask(view, "return window.mic.getAudioTracks()[0].enabled") as? Bool
        XCTAssertEqual(enabled, true)

        _ = try await ask(view, "const line = await window.line; line.send(JSON.stringify({type:'rate_limits.updated'})); line.send(JSON.stringify({type:'response.created',response:{id:'r1'}}))")
        await wait("provider event") { events.contains { if case .provider = $0 { true } else { false } } }
        XCTAssertEqual(events.filter { if case .provider = $0 { true } else { false } }, [.provider(#"{"type":"response.created","response":{"id":"r1"}}"#)])
        peer.send(LiveVoiceRtcCommand(mute: true, speaker: false, channel: #"{"type":"response.cancel"}"#))
        let heard = try await ask(view, "return await window.heard") as? String
        XCTAssertEqual(heard, #"{"type":"response.cancel"}"#)
        let isSilent = try await ask(view, "return document.querySelector('audio').muted && !window.mic.getAudioTracks()[0].enabled") as? Bool
        XCTAssertEqual(isSilent, true)

        peer.stop()
        XCTAssertNil(peer.webView)
        let track = try await ask(view, "return window.mic.getAudioTracks()[0].readyState") as? String
        XCTAssertEqual(track, "ended")
    }

    func testAFinishedPeerIsReleasedWithItsWebView() async {
        weak var peer: LiveVoiceRtcWebPeer?
        weak var view: WKWebView?
        do {
            let made = LiveVoiceRtcWebPeer(
                forwardsProviderEvents: false, userScripts: [WKUserScript(source: Self.stage, injectionTime: .atDocumentStart, forMainFrameOnly: true)]
            )
            var hasAnswered = false
            made.onEvent = { _ in hasAnswered = true }
            made.start()
            (peer, view) = (made, made.webView)
            await wait { hasAnswered }
            made.stop()
        }
        XCTAssertNil(peer)
        await wait("The message handler kept the web view") { view == nil }
    }

    /// Nobody stopped this one. The page's message handler alone must not keep it.
    func testALostPeerIsReleased() async {
        weak var peer: LiveVoiceRtcWebPeer?
        do {
            let made = LiveVoiceRtcWebPeer(
                forwardsProviderEvents: false, userScripts: [WKUserScript(source: Self.stage, injectionTime: .atDocumentStart, forMainFrameOnly: true)]
            )
            var hasAnswered = false
            made.onEvent = { _ in hasAnswered = true }
            made.start()
            peer = made
            await wait { hasAnswered }
        }
        await wait("The message handler kept the peer") { peer == nil }
    }

    func testOnlyThePageItselfGetsTheMicrophone() {
        func grants(_ scheme: String = "https", _ host: String = "live-voice.invalid", main: Bool = true, micOnly: Bool = true) -> Bool {
            LiveVoiceRtcPage.grantsMicrophone(scheme: scheme, host: host, isMainFrame: main, isMicrophoneOnly: micOnly)
        }
        XCTAssertTrue(grants())
        XCTAssertFalse(grants("http") || grants("https", "evil.example") || grants(main: false) || grants(micOnly: false))
        XCTAssertTrue(LiveVoiceRtcPage.allowsNavigation(to: LiveVoiceRtcPage.origin))
        XCTAssertFalse(LiveVoiceRtcPage.allowsNavigation(to: URL(string: "https://live-voice.invalid/other")))
        XCTAssertFalse(LiveVoiceRtcPage.allowsNavigation(to: nil))
    }

    func testThePhoneTakesOnlyWhatThePageMaySay() {
        func read(_ object: [String: Any]) -> LiveVoiceRtcEvent? { LiveVoiceRtcEvent(LiveGoatCoreClientProjections.encodeJSON(object)) }
        XCTAssertEqual(read(["offer": String(repeating: "a", count: 65_536)]), .offer(String(repeating: "a", count: 65_536)))
        XCTAssertNil(read(["offer": String(repeating: "a", count: 65_537)]))
        XCTAssertNil(read(["offer": " "]))
        XCTAssertNil(read(["key": "secret"]))
        XCTAssertNil(LiveVoiceRtcEvent("not json"))
        XCTAssertEqual(read(["failed": true, "reason": "NotAllowedError"]), .failed(.micDenied))
        XCTAssertEqual(read(["rms": 7]), .level(1))
        XCTAssertEqual(read(["unsupported": true]), .unsupported)
    }
}
#endif
