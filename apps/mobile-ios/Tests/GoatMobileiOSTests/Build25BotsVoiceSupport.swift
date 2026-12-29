import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// A computer that offers the given live voice connections and counts what a call asks for.
final class Build25VoiceComputer: @unchecked Sendable {
    let target = LiveVoiceV2Target(environmentID: "env-1", threadID: "thr-a", title: "Fix audio")
    private let client: Client
    private let microphone = Microphone()

    init(transports: [LiveVoiceV2Transport]) { client = Client(transports: transports) }

    var starts: Int { client.starts.value }
    var microphoneRequests: Int { microphone.requests.value }

    /// A device without WebRTC. On iOS the app has it through the system web view.
    @MainActor func makeController() -> LiveVoiceV2SessionController {
        LiveVoiceV2SessionController(
            client: client, audioManager: SilentAudio(), permissionAuthorizer: microphone, isMicrophoneTaken: { _ in false },
            parts: LiveVoiceCallParts(makeRtcPeer: { _ in nil })
        )
    }

    private final class Microphone: VoicePermissionAuthorizing, Sendable {
        let requests = Build24Box(0)
        func requestMicrophonePermission() async -> VoicePermissionStatus { requests.value += 1; return .granted }
    }

    private final class Client: GoatCoreLiveVoiceProviding, @unchecked Sendable {
        let starts = Build24Box(0)
        private let transports: [LiveVoiceV2Transport]
        private let rest = ThreadUnattachedLiveVoiceProvider()
        private let features = LiveVoiceV2Features(
            canType: true, canSaveSummary: false, workScopes: [.thread], playbackFeedback: false, observations: [.thread]
        )

        init(transports: [LiveVoiceV2Transport]) { self.transports = transports }

        func fetchLiveVoiceV2Capabilities(environmentID: String) async throws -> LiveVoiceV2Capabilities {
            LiveVoiceV2Capabilities(features: features, transports: transports, providers: [])
        }
        func createLiveVoiceV2Session(environmentID: String, request: LiveVoiceV2StartRequest) async throws -> LiveVoiceV2Started {
            starts.value += 1
            return LiveVoiceV2Started(
                sessionID: "s", epoch: "e", scopeRevision: 1, acceptedFeatures: features,
                media: .localStt(format: .pcm16, sampleRateHz: 16_000), expiresAt: 1_900_000_000_000
            )
        }
        func openLiveVoiceV2Socket(environmentID: String, sessionID: String) async throws -> any LiveVoiceSocketChannel { OpenSocket() }
        func fetchLiveVoiceCapabilities(environmentID: String) async throws -> LiveVoiceCapabilitiesSnapshot {
            try await rest.fetchLiveVoiceCapabilities(environmentID: environmentID)
        }
        func bargeInLiveVoiceSession(
            environmentID: String, sessionID: String, request: LiveVoiceBargeInRequest
        ) async throws -> LiveVoiceBargeInResponse {
            try await rest.bargeInLiveVoiceSession(environmentID: environmentID, sessionID: sessionID, request: request)
        }
        func stopLiveVoiceSession(environmentID: String, sessionID: String) async throws {}
        func fetchLiveVoiceByokProviders(environmentID: String) async throws -> LiveVoiceByokConfigSnapshot {
            try await rest.fetchLiveVoiceByokProviders(environmentID: environmentID)
        }
        func saveLiveVoiceByokProviderKey(
            environmentID: String, provider: LiveVoiceByokProvider, apiKey: String
        ) async throws -> LiveVoiceByokConfigSnapshot {
            try await rest.saveLiveVoiceByokProviderKey(environmentID: environmentID, provider: provider, apiKey: apiKey)
        }
        func removeLiveVoiceByokProviderKey(
            environmentID: String, provider: LiveVoiceByokProvider
        ) async throws -> LiveVoiceByokConfigSnapshot {
            try await rest.removeLiveVoiceByokProviderKey(environmentID: environmentID, provider: provider)
        }
        func updateLiveVoiceByokSettings(environmentID: String, settings: LiveVoiceSettings) async throws -> LiveVoiceByokConfigSnapshot {
            try await rest.updateLiveVoiceByokSettings(environmentID: environmentID, settings: settings)
        }
        func fetchLiveVoiceByokProviderVoices(
            environmentID: String, provider: LiveVoiceByokProvider
        ) async throws -> [LiveVoiceVoiceOption] { [] }
        func synthesizeLiveVoiceByokTts(environmentID: String, request: LiveVoiceTtsRequest) async throws -> Data { Data() }
    }

    private final class OpenSocket: LiveVoiceSocketChannel, Sendable {
        private let pair = AsyncStream<LiveVoiceSocketEvent>.makeStream()
        var events: AsyncStream<LiveVoiceSocketEvent> { pair.stream }
        func sendText(_ text: String) async throws {}
        func sendBinary(_ data: Data) async throws {}
        func close(reason: String) async { pair.continuation.finish() }
    }

    private final class SilentAudio: LiveVoiceAudioSessionManaging {
        func activateFullDuplex(speakerEnabled: Bool, onEvent: @escaping @Sendable (LiveVoiceAudioEvent) -> Void) async throws {}
        func setMuted(_ muted: Bool) async {}
        func setSpeakerEnabled(_ enabled: Bool) async {}
        func enqueueDownlinkPcm16(_ data: Data, sampleRateHz: Int) async {}
        func cutAssistantPlayback() async {}
        func pauseForInterruption() async {}
        func deactivateAndTeardown(reason: LiveVoiceAudioTeardownReason) async {}
    }
}

#if os(macOS)
/// A view in a real window: its picture and what VoiceOver reads.
@MainActor
final class Build25Screen {
    private let window: NSWindow
    private let host: NSView

    init(_ view: some View, size: CGSize) {
        _ = NSApplication.shared
        _ = Self.assistiveTechnology
        window = NSWindow(
            contentRect: CGRect(origin: CGPoint(x: -3000, y: -3000), size: size), styleMask: [.borderless], backing: .buffered, defer: false
        )
        window.isReleasedWhenClosed = false
        host = NSHostingView(rootView: view.frame(width: size.width, height: size.height, alignment: .top)
            .environment(\.goatPalette, .light).environment(\.scenePhase, .active).environment(\.locale, Locale(identifier: "en")))
        host.frame = CGRect(origin: .zero, size: size)
        window.contentView = host
        window.orderFront(nil)
        for _ in 0..<10 { RunLoop.main.run(until: Date().addingTimeInterval(0.01)) }
        host.layoutSubtreeIfNeeded()
    }

    var picture: Data? {
        guard let bitmap = host.bitmapImageRepForCachingDisplay(in: host.bounds) else { return nil }
        host.cacheDisplay(in: host.bounds, to: bitmap)
        return bitmap.tiffRepresentation
    }

    /// Labels, titles and values, in reading order.
    var labels: [String] {
        var found: [String] = []
        collect(host, into: &found, depth: 0)
        // SwiftUI builds the tree on the first question and fills it a turn later.
        for _ in 0..<20 where found.isEmpty {
            RunLoop.main.run(until: Date().addingTimeInterval(0.02))
            collect(host, into: &found, depth: 0)
        }
        return found
    }

    /// What the sheet over this screen says. Empty without one.
    var sheetLabels: [String] {
        guard let sheet = window.attachedSheet?.contentView else { return [] }
        var found: [String] = []
        collect(sheet, into: &found, depth: 0)
        return found
    }

    /// SwiftUI answers accessibility questions only while an assistive technology is on.
    private static let assistiveTechnology: Void = {
        NSApplication.shared.perform(
            NSSelectorFromString("accessibilitySetValue:forAttribute:"), with: NSNumber(value: true), with: "AXEnhancedUserInterface"
        )
        guard let handle = dlopen("/usr/lib/libAccessibility.dylib", RTLD_NOW),
              let symbol = dlsym(handle, "_AXSApplicationAccessibilitySetEnabled") else { return }
        typealias SetEnabled = @convention(c) (Bool) -> Void
        unsafeBitCast(symbol, to: SetEnabled.self)(true)
    }()

    private func collect(_ node: Any, into found: inout [String], depth: Int) {
        guard depth < 90, let element = node as? NSObject else { return }
        for name in ["accessibilityLabel", "accessibilityTitle", "accessibilityPlaceholderValue", "accessibilityValue"] {
            let selector = NSSelectorFromString(name)
            guard element.responds(to: selector),
                  let text = element.perform(selector)?.takeUnretainedValue() as? String, !text.isEmpty else { continue }
            found.append(text)
        }
        // A List is a table here, and a table answers with its rows only.
        if let table = element as? NSTableView {
            for row in 0..<table.numberOfRows {
                if let view = table.rowView(atRow: row, makeIfNecessary: true) { collect(view, into: &found, depth: depth + 1) }
            }
            return
        }
        let children = NSSelectorFromString("accessibilityChildren")
        guard element.responds(to: children), let list = element.perform(children)?.takeUnretainedValue() as? [Any] else { return }
        for child in list { collect(child, into: &found, depth: depth + 1) }
    }

    func close() { window.orderOut(nil); window.contentView = nil; window.close() }

    /// Where the elements with this label are, from the top left of the window. A field and its cell count once.
    func frames(_ label: String) -> [CGRect] {
        var found: [CGRect] = []
        for node in elements(label) {
            guard let frame = (node as AnyObject).accessibilityFrame?(), frame.width > 0 else { continue }
            let place = CGRect(x: frame.minX - window.frame.minX, y: window.frame.maxY - frame.maxY, width: frame.width, height: frame.height)
            if !found.contains(place) { found.append(place) }
        }
        return found
    }

    /// Presses a control as VoiceOver does, and lets the screen settle.
    @discardableResult
    func press(_ label: String) -> Bool {
        let pressed = elements(label).contains { ($0 as AnyObject).accessibilityPerformPress?() == true }
        settled()
        return pressed
    }

    @discardableResult
    func settled() -> Self {
        for _ in 0..<30 { RunLoop.main.run(until: Date().addingTimeInterval(0.02)) }
        host.layoutSubtreeIfNeeded()
        return self
    }

    private func elements(_ label: String) -> [NSObject] {
        _ = labels
        var found: [NSObject] = []
        func visit(_ node: Any, _ depth: Int) {
            guard depth < 90, let element = node as? NSObject else { return }
            if (element as AnyObject).accessibilityLabel?() == label { found.append(element) }
            for child in (element as AnyObject).accessibilityChildren?() ?? [] { visit(child, depth + 1) }
        }
        visit(host, 0)
        return found
    }

    /// The names of the actions VoiceOver offers on the first element whose label starts with this, once each.
    func customActions(_ prefix: String) -> [String] { rowElements(prefix).first.map { Self.actions($0).map(\.name) } ?? [] }

    @discardableResult
    func runCustomAction(_ name: String, on prefix: String) -> Bool {
        guard let action = rowElements(prefix).first.flatMap({ Self.actions($0).first { $0.name == name } }) else { return false }
        let done = action.handler?() ?? (action.target?.perform(action.selector, with: action) != nil)
        settled()
        return done
    }

    private static func actions(_ element: NSObject) -> [NSAccessibilityCustomAction] {
        (element as AnyObject).accessibilityCustomActions?() ?? []
    }

    private func rowElements(_ prefix: String) -> [NSObject] {
        _ = labels
        var found: [NSObject] = []
        func visit(_ node: Any, _ depth: Int) {
            guard depth < 90, let element = node as? NSObject else { return }
            if (element as AnyObject).accessibilityLabel?()?.hasPrefix(prefix) == true { found.append(element) }
            if let table = element as? NSTableView {
                for row in 0..<table.numberOfRows { table.rowView(atRow: row, makeIfNecessary: true).map { visit($0, depth + 1) } }
            } else {
                for child in (element as AnyObject).accessibilityChildren?() ?? [] { visit(child, depth + 1) }
            }
        }
        visit(host, 0)
        return found
    }

    /// The names of the buttons a swipe from the leading edge shows, for each row of the first list.
    var leadingSwipes: [[String]] {
        func table(_ view: NSView) -> NSTableView? { view as? NSTableView ?? view.subviews.lazy.compactMap(table).first }
        guard let table = table(host) else { return [] }
        return (0..<table.numberOfRows).map { row in
            (table.delegate?.tableView?(table, rowActionsForRow: row, edge: .leading) ?? []).map(\.title)
        }
    }
}
#endif
