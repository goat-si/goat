import CryptoKit
import Foundation
import Observation
import SwiftUI

/// What "Save as artifact" writes: one of the store's kinds, a title and the text.
struct ArtifactSaveContent {
    /// The store refuses more (ARTIFACT_MAX_TEXT_BYTES, crates/goat2-contracts/src/artifact.rs).
    static let maxTextBytes = 1_048_576

    let kind: String
    let title: String
    /// What the conversation holds. It names the content, so a redraw never has to build the document below.
    let source: String
    private let document: (@MainActor () -> String?)?

    init(kind: String, title: String, text: String, document: (@MainActor () -> String?)? = nil) {
        self.kind = kind
        self.title = title
        source = text
        self.document = document
    }

    /// The text to save. Nil when the document could not be built. The bare source is not a page of its own.
    @MainActor var text: String? { if let document { document() } else { source } }

    /// A code block. A language with its own artifact kind keeps it, and any other is saved as code under a file name, because
    /// the viewer reads the language from the title's extension.
    init(code: String, language: String?) {
        let name = (language ?? "").trimmingCharacters(in: .whitespaces).lowercased()
        let kinds = ["html": "html", "htm": "html", "svg": "svg", "markdown": "markdown", "md": "markdown", "mermaid": "mermaid"]
        if let kind = kinds[name] {
            self.init(kind: kind, title: ArtifactsModel.kindLabel(kind), text: code)
        } else {
            self.init(kind: "code", title: "snippet" + (Self.fileExtension(for: name).map { "." + $0 } ?? ""), text: code)
        }
    }

    /// A title the store accepts: no control characters, at most 200 characters, never empty.
    func storedTitle(locale: Locale = GoatL10n.activeLocale) -> String {
        let clean = String(String.UnicodeScalarView(title.unicodeScalars.map {
            CharacterSet.controlCharacters.contains($0) ? " " : $0
        })).trimmingCharacters(in: .whitespacesAndNewlines)
        return clean.isEmpty ? ArtifactL10n.string(.untitled, locale: locale) : String(clean.prefix(200))
    }

    private static func fileExtension(for language: String) -> String? {
        let extensions = [
            "typescript": "ts", "ts": "ts", "tsx": "tsx", "javascript": "js", "js": "js", "jsx": "js", "python": "py", "py": "py",
            "rust": "rs", "rs": "rs", "go": "go", "golang": "go", "json": "json", "jsonc": "json", "swift": "swift", "kotlin": "kt",
            "kt": "kt", "bash": "sh", "sh": "sh", "shell": "sh", "zsh": "sh", "css": "css", "yaml": "yaml", "yml": "yaml", "sql": "sql",
        ]
        return extensions[language]
    }
}

/// Where a conversation's artifacts are saved. Nil when its machine keeps none for this phone.
@MainActor
struct ArtifactSaveTarget {
    let client: any GoatArtifactsClientProtocol
    let machineID: String
    let threadID: String
    let machineLabel: String

    init(client: any GoatArtifactsClientProtocol, machineID: String, threadID: String, machineLabel: String = "") {
        self.client = client
        self.machineID = machineID
        self.threadID = threadID
        self.machineLabel = machineLabel
    }

    /// A thread another machine runs behind this one is left out, as its artifact cards are (TurnArtifactCardsStackView).
    /// So is a thread of Demo Mode, whose sample data takes no new artifact.
    init?(context: ThreadMcpAppFeedContext?) {
        guard let context, !context.viewModel.isDemoMode, let machineID = context.environmentID, !machineID.isEmpty else { return nil }
        let client = GoatLibraryClientResolver.resolveArtifacts(context.viewModel.client)
        guard !(client is UnattachedArtifactsClient),
              !LiveSurfaceThreadIds.isRemoteMachineThread(context.viewModel.threadID) else { return nil }
        var label = ""
        if case .loaded(let detail) = context.viewModel.loadState { label = detail.summary.machineName }
        self.init(client: client, machineID: machineID, threadID: context.viewModel.threadID, machineLabel: label)
    }
}

/// The saves of this session. A row that scrolls away and comes back still shows its save, and a retry after a lost answer
/// sends the same request key, so the host answers it again and never writes a second artifact (SaveAsArtifactButton.tsx).
@MainActor
@Observable
final class ArtifactSaveLedger {
    enum State: Equatable { case idle, saving, saved(ArtifactRecord), failed(String) }

    static let shared = ArtifactSaveLedger()
    private var states: [String: State] = [:]
    @ObservationIgnored private var requestKeys: [String: String] = [:]

    init() {}

    static func key(_ content: ArtifactSaveContent, machineID: String, threadID: String) -> String {
        [machineID, threadID, content.kind, content.title, digest(content.source)].joined(separator: "\u{1F}")
    }

    private static func digest(_ text: String) -> String { Data(SHA256.hash(data: Data(text.utf8))).base64EncodedString() }

    func state(for key: String) -> State { states[key] ?? .idle }

    func dismissFailure(for key: String) {
        if case .failed = state(for: key) { states[key] = .idle }
    }

    @discardableResult
    func save(_ content: ArtifactSaveContent, to target: ArtifactSaveTarget, locale: Locale = GoatL10n.activeLocale) async -> ArtifactRecord? {
        let key = Self.key(content, machineID: target.machineID, threadID: target.threadID)
        switch state(for: key) {
        case .saving: return nil
        case .saved(let record): return record
        case .idle, .failed: break
        }
        guard let text = content.text else {
            states[key] = .failed(ArtifactL10n.string(.saveOffline, locale: locale))
            return nil
        }
        guard text.utf8.count <= ArtifactSaveContent.maxTextBytes else {
            states[key] = .failed(ArtifactL10n.string(.tooLarge, locale: locale))
            return nil
        }
        states[key] = .saving
        // A live visual's document follows Light and Dark. Another text is another request.
        let request = key + Self.digest(text)
        let requestKey = requestKeys[request] ?? "ios-save-\(UUID().uuidString)"
        requestKeys[request] = requestKey
        do {
            let write = try await target.client.createArtifact(
                machineID: target.machineID, title: content.storedTitle(locale: locale), kind: content.kind, text: text,
                projectID: nil, threadID: target.threadID, requestKey: requestKey
            )
            ArtifactRecordCache.shared.remember(write.artifact, machineID: target.machineID)
            states[key] = .saved(write.artifact)
            return write.artifact
        } catch {
            let message = ArtifactsClientError.classify(error).hostMessage
            states[key] = .failed(message.map { ArtifactL10n.format(.saveFailed, locale: locale, $0) }
                ?? ArtifactL10n.string(.saveOffline, locale: locale))
            return nil
        }
    }
}

/// "Save as artifact": saves on the first tap and opens the saved artifact on the next. Draws nothing where the conversation
/// cannot keep artifacts, so no control is ever dead.
struct ArtifactSaveButton: View {
    enum Style { case icon, labelled }

    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Environment(\.threadMcpAppContext) private var context
    @Environment(GoatNavigator.self) private var navigator: GoatNavigator?
    let style: Style
    let content: () -> ArtifactSaveContent
    var ledger = ArtifactSaveLedger.shared

    var body: some View {
        if let target = ArtifactSaveTarget(context: context) {
            let content = content()
            let key = ArtifactSaveLedger.key(content, machineID: target.machineID, threadID: target.threadID)
            let state = ledger.state(for: key)
            Button { act(state, content: content, target: target) } label: { label(state) }
                .buttonStyle(.plain)
                .disabled(state == .saving)
                .accessibilityLabel(title(state))
                .accessibilityIdentifier("artifact-save-as")
                .alert(title(.idle), isPresented: Binding(
                    get: { if case .failed = state { true } else { false } },
                    set: { if !$0 { ledger.dismissFailure(for: key) } }
                )) {
                    Button(GoatL10n.string(.actionRetry, locale: language)) { act(.idle, content: content, target: target) }
                    Button(GoatL10n.string(.actionCancel, locale: language), role: .cancel) {}
                } message: {
                    if case .failed(let message) = state { Text(message) }
                }
        }
    }

    private var language: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }

    private func title(_ state: ArtifactSaveLedger.State) -> String {
        switch state {
        case .idle, .failed: ArtifactL10n.string(.saveAs, locale: language)
        case .saving: ArtifactL10n.string(.saving, locale: language)
        case .saved: ArtifactL10n.string(.saved, locale: language)
        }
    }

    @ViewBuilder
    private func label(_ state: ArtifactSaveLedger.State) -> some View {
        let ink = ThreadRNFeedStyle.footerSecondaryInk(for: palette).color
        let symbol = Image(systemName: { if case .saved = state { "checkmark" } else { "bookmark" } }())
            .font(.system(size: 13, weight: .regular))
        switch style {
        case .icon:
            symbol.foregroundStyle(ink)
                .opacity(state == .saving ? 0.45 : 1)
                .frame(width: 22, height: 32)
                .contentShape(Rectangle().inset(by: -10))
        case .labelled:
            HStack(spacing: 6) {
                symbol
                Text(title(state)).font(.footnote)
            }
            .foregroundStyle(ink)
            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
            .contentShape(Rectangle())
        }
    }

    private func act(_ state: ArtifactSaveLedger.State, content: ArtifactSaveContent, target: ArtifactSaveTarget) {
        if case .saved(let record) = state {
            navigator?.navigate(ArtifactViewerDestination.route(for: ArtifactViewerRoute(
                machineID: target.machineID, machineLabel: target.machineLabel, artifactID: record.artifactId, record: record
            )))
            return
        }
        ledger.dismissFailure(for: ArtifactSaveLedger.key(content, machineID: target.machineID, threadID: target.threadID))
        Task { await ledger.save(content, to: target, locale: language) }
    }
}

/// Puts "Save as artifact" under a finished visual of a conversation.
struct ArtifactSaveable: ViewModifier {
    enum Visual: Equatable { case chart, liveHtml, mermaid }

    @Environment(\.goatPalette) private var palette
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.threadMcpAppContext) private var context
    let visual: Visual
    let source: String
    let title: String?
    let isFinal: Bool

    func body(content: Content) -> some View {
        VStack(alignment: .leading, spacing: 0) {
            content
            if isFinal, ArtifactSaveTarget(context: context) != nil {
                ArtifactSaveButton(style: .labelled) {
                    Self.content(visual, source: source, title: title, palette: palette, colorScheme: colorScheme)
                }
            }
        }
    }

    static func content(
        _ visual: Visual, source: String, title: String?, palette: GoatColorPalette, colorScheme: ColorScheme
    ) -> ArtifactSaveContent {
        switch visual {
        case .chart: ArtifactSaveContent(kind: "chart_json", title: title ?? ArtifactsModel.kindLabel("chart_json"), text: source)
        case .mermaid: ArtifactSaveContent(kind: "mermaid", title: title ?? ArtifactsModel.kindLabel("mermaid"), text: source)
        case .liveHtml:
            // A live visual is only a fragment. The artifact is a page of its own, drawn as the chat draws it
            // (apps/web/src/components/chat/liveVisualArtifact.ts).
            ArtifactSaveContent(kind: "html", title: title ?? ArtifactsModel.kindLabel("html"), text: source) {
                RustRichContentBridge.liveHtmlDocument(source, mode: .liveHtml, palette: palette, colorScheme: colorScheme, title: title).text
            }
        }
    }
}

extension View {
    /// Offers a chart, live visual or diagram of a conversation as an artifact once it is complete.
    func artifactSaveable(_ visual: ArtifactSaveable.Visual, source: String, title: String? = nil, isFinal: Bool = true) -> some View {
        modifier(ArtifactSaveable(visual: visual, source: source, title: title, isFinal: isFinal))
    }
}
