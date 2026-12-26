import Observation
import SwiftUI

/// What this chat has learned about the artifacts on its cards by reading them from the bot's computer.
@Observable
@MainActor
final class GoatBotArtifactStates {
    enum State: Equatable {
        case reading
        case known(title: String, kind: String)
        /// The computer no longer has it.
        case gone
    }

    private(set) var states: [String: State] = [:]
    @ObservationIgnored private var reading: Set<String> = []
    @ObservationIgnored private var readAt: [String: Date] = [:]
    /// A card that scrolls away and back does not ask again within this time.
    private static let freshFor: TimeInterval = 60

    /// Reads the artifact's own title and kind. A failure other than "not there" changes nothing: the card can still be opened,
    /// and the viewer says what is wrong.
    func read(_ artifactID: String, machineID: String, client: any GoatArtifactsClientProtocol, now: Date = Date()) async {
        // The viewer forgets an artifact it finds deleted, and then the card asks at once.
        if case .known = states[artifactID], KnownArtifacts.shared[artifactID] != nil,
           let last = readAt[artifactID], now.timeIntervalSince(last) < Self.freshFor { return }
        guard reading.insert(artifactID).inserted else { return }
        defer { reading.remove(artifactID) }
        let before = states[artifactID]
        if before == nil { states[artifactID] = .reading }
        do {
            let record = try await client.getArtifact(machineID: machineID, artifactID: artifactID).artifact
            KnownArtifacts.shared.remember([record])
            readAt[artifactID] = now
            states[artifactID] = .known(title: record.title, kind: record.kind)
        } catch {
            if case .notFound = ArtifactsClientError.classify(error) { states[artifactID] = .gone } else { states[artifactID] = before }
        }
    }
}

/// An artifact of a bot chat: its kind, title and state. A tap opens it in the artifact viewer.
struct GoatBotArtifactCard: View {
    let artifact: GoatBotArtifactRef
    let viewModel: GoatBotFullViewModel

    /// The bot's computer, when it keeps the artifact. A link can name another one: drawing it asks that computer nothing, only a tap does.
    var machineID: String? {
        guard let host = artifact.host else { return artifact.machineID ?? viewModel.bot?.machineID }
        // A link names a computer by its mesh id, and this phone knows a paired one by another id.
        let named = (viewModel.liveVoiceClient as? any GoatCoreClientProtocol)
            .map { LiveGoatCoreClient.pairedEnvironmentID(forPushMachine: host, client: $0) } ?? host
        return named == viewModel.bot?.machineID ? named : nil
    }

    var body: some View {
        let isOnline = viewModel.isBotOnline
        GoatBotArtifactRowView(
            artifact: artifact, state: viewModel.artifactStates.states[artifact.artifactID], isOffline: machineID != nil && !isOnline
        ) { viewModel.openArtifact(artifact) }
            .task(id: isOnline ? machineID : nil) {
                guard isOnline, let machineID, let client = viewModel.liveVoiceClient as? any GoatCoreClientProtocol else { return }
                await viewModel.artifactStates.read(
                    artifact.artifactID, machineID: machineID, client: GoatLibraryClientResolver.resolveArtifacts(client)
                )
            }
    }
}

struct GoatBotArtifactRowView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let artifact: GoatBotArtifactRef
    var state: GoatBotArtifactStates.State?
    var isOffline = false
    let onOpen: () -> Void

    private static let maxWidth: CGFloat = 320
    private var copyLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }
    private var isGone: Bool { state == .gone }

    private var known: (title: String, kind: String)? {
        if case .known(let title, let kind) = state { return (title, kind) }
        return KnownArtifacts.shared[artifact.artifactID]
    }

    private var title: String {
        [known?.title, artifact.title].compactMap { $0 }.first { !$0.isEmpty } ?? GoatL10n.sourceText("Artifact", locale: copyLocale)
    }

    private var kind: String? { known?.kind ?? artifact.kind }

    private var subtitle: String {
        if isGone { return ArtifactL10n.string(.unavailable, locale: copyLocale) }
        if kind == nil, state == .reading { return GoatL10n.sourceText("Loading…", locale: copyLocale) }
        return [
            kind.map(ArtifactsModel.kindLabel) ?? GoatL10n.sourceText("Artifact", locale: copyLocale),
            isOffline ? GoatL10n.sourceText("Offline", locale: copyLocale) : nil,
        ].compactMap { $0 }.joined(separator: " · ")
    }

    var body: some View {
        Button(action: onOpen) {
            HStack(spacing: 12) {
                Image(systemName: ArtifactsModel.symbol(for: kind ?? "markdown"))
                    .font(.system(size: 18, weight: .regular))
                    .foregroundStyle(palette.iconMuted.color)
                    .frame(width: 40, height: 48)
                    .background(palette.groupedCard.color, in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                    .accessibilityHidden(true)
                VStack(alignment: .leading, spacing: 4) {
                    Text(title)
                        .font(.subheadline.weight(.medium))
                        .foregroundStyle((isGone ? palette.foregroundMuted : palette.foreground).color)
                        .multilineTextAlignment(.leading)
                        .lineLimit(2)
                    Text(subtitle)
                        .font(.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .lineLimit(isGone ? 2 : 1)
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                if !isGone {
                    Image(systemName: "chevron.right")
                        .font(.system(size: 12, weight: .semibold))
                        .foregroundStyle(palette.iconMuted.color)
                        .accessibilityHidden(true)
                }
            }
            .padding(12)
            .frame(maxWidth: Self.maxWidth, alignment: .leading)
            .background(palette.card.color)
            .clipShape(RoundedRectangle(cornerRadius: GoatBotFullMetrics.artifactRadius, style: .continuous))
            .overlay(
                RoundedRectangle(cornerRadius: GoatBotFullMetrics.artifactRadius, style: .continuous)
                    .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
            )
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .disabled(isGone)
        .accessibilityLabel(isGone ? title : BotL10n.openItem(title, copyLocale))
        .accessibilityValue(subtitle)
    }
}

extension GoatBotChatRow {
    /// The space above the row.
    func gap(at position: GoatBotGroupPosition) -> CGFloat {
        if case .artifact = kind { position.cardGap } else { position.rowGap }
    }
}

/// The time under the last artifact card of a reply, and the ellipsis menu of that reply.
struct GoatBotCardFooterModifier: ViewModifier {
    let row: GoatBotChatRow
    let position: GoatBotGroupPosition
    let viewModel: GoatBotFullViewModel

    func body(content: Content) -> some View {
        VStack(alignment: .leading, spacing: 0) {
            content
            if let reply = viewModel.replyFooters.cards[row.id] {
                let text = GoatBotBotReplyView.actionText(of: reply, in: viewModel)
                // The menu stands apart from the card, so VoiceOver does not offer to copy the reply on the card.
                Color.clear.frame(height: 0).accessibilityHidden(true)
                    .goatBotMessageActions(
                        text, of: reply.id,
                        actions: GoatBotMessageActionsResolver.actionsForBotMessage(
                            text: text, isStreaming: reply.isStreaming, canQuote: viewModel.canQuoteReply
                        ),
                        alignment: .leading, in: viewModel
                    ) { time }
            } else {
                time.padding(.top, 6)
            }
        }
    }

    @ViewBuilder
    private var time: some View {
        if position.showsTime {
            GoatBotTimeCaption(date: row.createdAt, clock: viewModel.clock).padding(.leading, 8)
        }
    }
}
