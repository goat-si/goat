import SwiftUI

/// What the host sent for each handoff a screen took over (link, code, command). Memory only: it goes with the view model,
/// is never written to a snapshot, a draft or a log, and is dropped when the step is completed, declined or cancelled here.
@Observable
@MainActor
final class ThreadHandoffHumanState {
    var byKey: [String: InboxHandoffHuman] = [:]
}

extension ThreadDetailViewModel {
    private static let handoffHumanStates = ThreadDetailSideStates { ThreadHandoffHumanState() }

    private func handoffKey(_ decisionID: String) -> String { "\(loadTaskKey)\u{0}\(decisionID)" }

    /// What the host sent for a handoff this screen took over.
    func handoffHuman(decisionID: String) -> InboxHandoffHuman? {
        Self.handoffHumanStates.state(for: self).byKey[handoffKey(decisionID)]
    }

    func setHandoffHuman(_ human: InboxHandoffHuman?, decisionID: String) {
        Self.handoffHumanStates.state(for: self).byKey[handoffKey(decisionID)] = human
    }
}

extension InboxHandoffHuman {
    /// Whether this says anything the card does not already show. A take-over with no sign-in details only repeats
    /// where the step is.
    func addsDetail(to card: ThreadHumanHandoffCard) -> Bool {
        url != nil || userCode != nil || command != nil || fingerprint != nil
            || ![card.location, card.reason, card.title, Self.defaultLocation].contains(location)
    }
}

enum ThreadHandoffCopy {
    private static func pick(_ locale: Locale, _ english: GoatL10nSourceText, _ korean: String) -> String {
        GoatL10n.sourceText(english, ko: korean, locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))
    }

    static func openLink(_ locale: Locale) -> String { pick(locale, "Open sign-in page", "로그인 페이지 열기") }
    static func copyLink(_ locale: Locale) -> String { pick(locale, "Copy link", "링크 복사") }
    static func openFailed(_ locale: Locale) -> String { pick(locale, "Could not open the sign-in page.", "로그인 페이지를 열 수 없습니다.") }
    static func code(_ locale: Locale) -> String { pick(locale, "Verification code", "인증 코드") }
    static func showCode(_ locale: Locale) -> String { pick(locale, "Show verification code", "인증 코드 보기") }
    static func hideCode(_ locale: Locale) -> String { pick(locale, "Hide verification code", "인증 코드 숨기기") }
    static func copyCode(_ locale: Locale) -> String { pick(locale, "Copy code", "코드 복사") }
    static func copyCommand(_ locale: Locale) -> String { pick(locale, "Copy command", "명령어 복사") }
    static func copied(_ locale: Locale) -> String { pick(locale, "Copied", "복사됨") }
    static func commandHelp(_ locale: Locale) -> String {
        pick(
            locale,
            "Run this in your own terminal on the computer that runs GOAT. If the server asks for a password, enter it there. GOAT never sees it.",
            "GOAT가 실행 중인 컴퓨터의 터미널에서 직접 실행하세요. 서버가 비밀번호를 물으면 거기에 입력하세요. GOAT는 비밀번호를 볼 수 없습니다."
        )
    }
    static func fingerprintHelp(_ locale: Locale) -> String {
        pick(locale, "If your server provider shows a host key, check that it matches.", "서버 제공업체가 호스트 키를 보여주면 일치하는지 확인하세요.")
    }
    static func privacy(_ locale: Locale) -> String {
        pick(locale, "Only you see these details. The agent never does.", "이 정보는 본인에게만 보입니다. 에이전트는 볼 수 없습니다.")
    }
    static func endComputerUse(_ locale: Locale) -> String { pick(locale, "End computer use", "컴퓨터 사용 종료") }
    static func allowedUntil(_ date: Date, _ locale: Locale) -> String {
        let time = date.formatted(Date.FormatStyle(date: .omitted, time: .shortened).locale(locale))
        return pick(locale, "Computer use allowed until \(time)", "\(time)까지 컴퓨터 사용 허용됨")
    }
}

/// The sign-in link, code and command of an opened handoff, with open and copy actions
/// (RN `HumanHandoffCard.tsx:356-400`). The code stays hidden until asked for, as RN's `ProtectedSecretValue`.
struct ThreadHandoffDetailsView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Environment(\.openURL) private var openURL
    @Environment(\.scenePhase) private var scenePhase
    let human: InboxHandoffHuman

    private enum Copied { case link, code, command }
    @State private var copied: Copied?
    @State private var showCode = false
    @State private var openFailed = false

    /// Only web pages open from a host-sent string.
    static func webURL(_ raw: String) -> URL? {
        guard let url = URL(string: raw), let scheme = url.scheme?.lowercased(), scheme == "https" || scheme == "http",
              url.host != nil else { return nil }
        return url
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text(human.location)
                .font(.system(size: 14))
                .foregroundStyle(palette.foreground.color)
                .textSelection(.enabled)
            if let fingerprint = human.fingerprint {
                help(ThreadHandoffCopy.fingerprintHelp(locale))
                monospaced(fingerprint)
            }
            if let link = human.url { linkActions(link) }
            if let code = human.userCode { codeRow(code) }
            if let command = human.command {
                help(ThreadHandoffCopy.commandHelp(locale))
                monospaced(command)
                button(copyTitle(.command, ThreadHandoffCopy.copyCommand(locale))) { copy(command, as: .command) }
            }
            if openFailed {
                Text(ThreadHandoffCopy.openFailed(locale)).font(.caption).foregroundStyle(palette.danger.color)
            }
            help(ThreadHandoffCopy.privacy(locale))
        }
        .onChange(of: scenePhase) { _, phase in
            if phase != .active { showCode = false }
        }
        .task(id: showCode) {
            guard showCode else { return }
            try? await Task.sleep(for: .seconds(60))
            if !Task.isCancelled { showCode = false }
        }
    }

    @ViewBuilder
    private func linkActions(_ link: String) -> some View {
        let url = Self.webURL(link)
        if url == nil { monospaced(link) }
        ThreadWrappingButtons {
            if let url {
                button(ThreadHandoffCopy.openLink(locale), primary: true) {
                    openFailed = false
                    openURL(url) { accepted in openFailed = !accepted }
                }
            }
            button(copyTitle(.link, ThreadHandoffCopy.copyLink(locale))) { copy(link, as: .link) }
        }
    }

    private func codeRow(_ code: String) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            help(ThreadHandoffCopy.code(locale))
            HStack(spacing: 8) {
                Text(showCode ? code : "••••••••")
                    .font(.system(size: 17, weight: .semibold, design: .monospaced))
                    .foregroundStyle(palette.foreground.color)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .accessibilityHidden(!showCode)
                Button { showCode.toggle() } label: {
                    Image(systemName: showCode ? "eye.slash" : "eye")
                        .font(.system(size: 14, weight: .medium))
                        .foregroundStyle(palette.foregroundMuted.color)
                        .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(showCode ? ThreadHandoffCopy.hideCode(locale) : ThreadHandoffCopy.showCode(locale))
                button(copyTitle(.code, ThreadHandoffCopy.copyCode(locale))) { copy(code, as: .code) }
            }
        }
    }

    private func help(_ text: String) -> some View {
        Text(text).font(.caption).foregroundStyle(palette.foregroundMuted.color)
    }

    private func monospaced(_ value: String) -> some View {
        Text(value)
            .font(.system(size: 13, design: .monospaced))
            .foregroundStyle(palette.foreground.color)
            .textSelection(.enabled)
            .frame(maxWidth: .infinity, alignment: .leading)
    }

    private func copyTitle(_ field: Copied, _ title: String) -> String {
        copied == field ? ThreadHandoffCopy.copied(locale) : title
    }

    private func copy(_ value: String, as field: Copied) {
        ThreadMessageClipboard.copy(value)
        copied = field
    }

    private func button(_ title: String, primary: Bool = false, action: @escaping () -> Void) -> some View {
        let colors = primary
            ? ThreadMessageCardView.primaryActionColors(palette: palette, isDisabled: false)
            : ThreadMessageCardView.secondaryActionColors(palette: palette, isDisabled: false)
        return Button(action: action) {
            Text(title)
                .font(.system(size: 15, weight: primary ? .semibold : .medium))
                .foregroundStyle(colors.foreground.color)
                .lineLimit(1)
                .padding(.horizontal, 16)
                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                .background(Capsule().fill(colors.background.color))
        }
        .buttonStyle(.plain)
    }
}
