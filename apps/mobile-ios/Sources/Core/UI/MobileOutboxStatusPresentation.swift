import SwiftUI

/// What the phone knows about a message that its host has not taken yet, for a bot chat and a thread alike.
struct MobileOutboxFacts: Equatable, Sendable {
    enum Standing: Equatable, Sendable {
        /// In line on this phone, or in the host's own queue.
        case waiting
        case inFlight
        case failed
        /// It left this phone and nobody answered, so it may have arrived.
        case unconfirmed
    }

    var standing: Standing
    /// False for a message in the host's own queue. The host has it, so the phone's connection does not hold it back.
    var isOnPhone = true
    var isMachineOffline = false
    /// An earlier message of the same conversation has to go out, or be settled, first.
    var isBehindEarlier = false
    var machine: String?
}

/// The words and the look of an unsent message.
struct MobileOutboxStatusPresentation: Equatable, Sendable {
    enum State: Equatable, Sendable {
        /// Sent a moment ago. Most messages arrive before there is anything to say.
        case quiet
        case sending
        case waitingForMachine
        case waitingForEarlier
        case queued
        case failed
        case unconfirmed
    }

    /// A message says nothing about its delivery for this long.
    static let quietWindow: TimeInterval = 1.2
    static let waitingOpacity: Double = 0.62

    let state: State
    let caption: String?

    init(_ facts: MobileOutboxFacts, isQuiet: Bool, locale: Locale) {
        state = Self.state(facts, isQuiet: isQuiet)
        let copy = MobileOutboxCopy(locale: locale)
        caption = switch state {
        case .quiet: nil
        case .sending: BotL10n.chatReceiptSending(locale)
        case .waitingForMachine: copy.sendsWhenBack(facts.machine)
        case .waitingForEarlier: copy.waitingForEarlier
        case .queued: copy.queued
        case .failed: copy.notDelivered
        case .unconfirmed: copy.notConfirmed
        }
    }

    private static func state(_ facts: MobileOutboxFacts, isQuiet: Bool) -> State {
        switch facts.standing {
        case .failed: return .failed
        case .unconfirmed: return .unconfirmed
        case .inFlight: return isQuiet ? .quiet : .sending
        case .waiting:
            if isQuiet { return .quiet }
            guard facts.isOnPhone else { return .queued }
            // Back online, a message behind a failed one still does not go. So the earlier message is named before the computer.
            if facts.isBehindEarlier { return .waitingForEarlier }
            return facts.isMachineOffline ? .waitingForMachine : .queued
        }
    }

    var opacity: Double {
        switch state {
        case .quiet, .failed, .unconfirmed: 1
        case .sending, .waitingForMachine, .waitingForEarlier, .queued: Self.waitingOpacity
        }
    }

    var symbolName: String? {
        switch state {
        case .failed: "exclamationmark.circle"
        case .unconfirmed: "questionmark.circle"
        case .quiet, .sending, .waitingForMachine, .waitingForEarlier, .queued: nil
        }
    }

    /// How much of the quiet window is left. A clock that was set back never makes it longer than the window.
    static func quietTimeLeft(since start: Date, now: Date) -> TimeInterval {
        min(quietWindow, max(0, quietWindow - now.timeIntervalSince(start)))
    }
}

struct MobileOutboxCopy {
    let locale: Locale

    func sendsWhenBack(_ machine: String?) -> String {
        guard let name = machine?.trimmingCharacters(in: .whitespacesAndNewlines), !name.isEmpty else {
            return BotL10n.text(
                locale, en: "Will send when back online", de: "Wird gesendet, sobald wieder online", es: "Se enviará al recuperar la conexión",
                fr: "Envoi au retour de la connexion", ja: "オンラインに戻ると送信されます", ko: "다시 연결되면 보내요",
                ptBR: "Envia quando voltar a ficar online", ru: "Отправится после восстановления связи", zh: "恢复在线后发送"
            )
        }
        return BotL10n.text(
            locale, en: "Will send when \(name) reconnects", de: "Wird gesendet, sobald \(name) wieder verbunden ist",
            es: "Se enviará cuando \(name) se reconecte", fr: "Envoi dès que \(name) sera reconnecté", ja: "\(name)に再接続すると送信されます",
            ko: "\(name)에 다시 연결되면 보내요", ptBR: "Envia quando \(name) se reconectar", ru: "Отправится, когда \(name) снова будет на связи",
            zh: "\(name)重新连接后发送"
        )
    }

    var waitingForEarlier: String {
        BotL10n.text(
            locale, en: "Waiting for earlier message", de: "Wartet auf eine frühere Nachricht", es: "Esperando un mensaje anterior",
            fr: "En attente d’un message précédent", ja: "前のメッセージを待っています", ko: "앞선 메시지를 기다리는 중",
            ptBR: "Aguardando uma mensagem anterior", ru: "Ожидает предыдущее сообщение", zh: "正在等待前一条消息"
        )
    }

    var queued: String {
        BotL10n.text(
            locale, en: "Queued", de: "In der Warteschlange", es: "En cola", fr: "En file d’attente", ja: "送信待ち", ko: "대기 중",
            ptBR: "Na fila", ru: "В очереди", zh: "排队中"
        )
    }

    var notDelivered: String {
        BotL10n.text(
            locale, en: "Not Delivered", de: "Nicht zugestellt", es: "No entregado", fr: "Non distribué", ja: "未配信", ko: "전송되지 않음",
            ptBR: "Não entregue", ru: "Не доставлено", zh: "未送达"
        )
    }

    var notConfirmed: String {
        BotL10n.text(
            locale, en: "Not confirmed", de: "Nicht bestätigt", es: "Sin confirmar", fr: "Non confirmé", ja: "未確認", ko: "확인되지 않음",
            ptBR: "Não confirmada", ru: "Не подтверждено", zh: "未确认"
        )
    }

    var reviewBeforeResending: String {
        BotL10n.text(
            locale, en: "It may have arrived. Check the chat, then resend or edit it.",
            de: "Sie ist vielleicht angekommen. Sieh im Chat nach und sende sie dann erneut oder bearbeite sie.",
            es: "Puede que haya llegado. Revisa el chat y luego reenvíalo o edítalo.",
            fr: "Il est peut-être arrivé. Vérifiez la discussion, puis renvoyez-le ou modifiez-le.",
            ja: "届いている可能性があります。チャットを確認してから、再送信または編集してください。",
            ko: "이미 도착했을 수 있습니다. 채팅을 확인한 뒤 다시 보내거나 편집하세요.",
            ptBR: "Ela pode ter chegado. Confira o chat e depois reenvie ou edite.",
            ru: "Возможно, оно дошло. Проверьте чат, затем отправьте снова или измените.", zh: "消息可能已送达。请先查看聊天，再重新发送或编辑。"
        )
    }
}

/// Builds its content again once the quiet window of a message is over.
struct MobileOutboxQuietWindow<Content: View>: View {
    private let start: Date
    private let content: (_ isQuiet: Bool) -> Content
    @State private var isOver: Bool

    init(since start: Date, @ViewBuilder content: @escaping (_ isQuiet: Bool) -> Content) {
        self.start = start
        self.content = content
        _isOver = State(initialValue: MobileOutboxStatusPresentation.quietTimeLeft(since: start, now: Date()) <= 0)
    }

    var body: some View {
        // The stack keeps the task alive while the content is empty: a modifier on an empty view never runs.
        VStack(alignment: .trailing, spacing: 0) { content(!isOver) }
            .task(id: start) {
                let left = MobileOutboxStatusPresentation.quietTimeLeft(since: start, now: Date())
                if left > 0 {
                    isOver = false
                    try? await Task.sleep(for: .seconds(left))
                    guard !Task.isCancelled else { return }
                }
                isOver = true
            }
    }
}

/// Lowers the opacity of a bubble that still waits after its quiet window. The bubble stays the same view when its message arrives.
struct MobileOutboxDimming: ViewModifier {
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    let facts: MobileOutboxFacts?
    let start: Date
    @State private var isOver: Bool

    init(facts: MobileOutboxFacts?, start: Date) {
        self.facts = facts
        self.start = start
        _isOver = State(initialValue: MobileOutboxStatusPresentation.quietTimeLeft(since: start, now: Date()) <= 0)
    }

    func body(content: Content) -> some View {
        let opacity = facts.map { MobileOutboxStatusPresentation($0, isQuiet: !isOver, locale: GoatL10n.activeLocale).opacity } ?? 1
        content
            .opacity(opacity)
            .animation(reduceMotion ? nil : .easeOut(duration: 0.15), value: opacity)
            .task(id: start) {
                let left = MobileOutboxStatusPresentation.quietTimeLeft(since: start, now: Date())
                if left > 0 { try? await Task.sleep(for: .seconds(left)) }
                if !Task.isCancelled, !isOver { isOver = true }
            }
    }
}

/// The line under an unsent message. Only its small symbol and the words of a failure have a colour.
struct MobileOutboxCaptionLabel: View {
    @Environment(\.goatPalette) private var palette
    let status: MobileOutboxStatusPresentation
    /// Takes the place of the status's own words, such as why the host refused the message.
    var text: String?

    var body: some View {
        if let words = text ?? status.caption {
            HStack(spacing: 4) {
                if let symbol = status.symbolName {
                    Image(systemName: symbol)
                        .foregroundStyle(status.state == .failed ? palette.danger.color : palette.warning.color)
                        .accessibilityHidden(true)
                }
                Text(words)
                    .foregroundStyle(status.state == .failed ? palette.danger.color : palette.foregroundMuted.color)
                    .multilineTextAlignment(.trailing)
            }
            .font(.caption)
        }
    }
}
