import SwiftUI

/// The six digit check for a machine this phone reached without a pinned key. The code must come from this phone's own key
/// material. It is never read from the connection that is being checked.
struct DirectHostSasPinSheet: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.dismiss) private var dismiss
    let machine: String
    @Binding var state: DirectSasVerificationState

    var body: some View {
        ScrollView { content }
            .scrollBounceBehavior(.basedOnSize)
            .background(palette.sheet.color.ignoresSafeArea())
            .secretPrivacyCover()
    }

    private var content: some View {
        VStack(alignment: .leading, spacing: 18) {
            Text(SecretVaultL10n.pick("안전 번호 확인", "Check the safety code"))
                .goatScaledFont(size: 20, weight: .semibold)
                .foregroundStyle(palette.foreground.color)
                .accessibilityAddTraits(.isHeader)
            switch state {
            case .pending(let code):
                note(SecretVaultL10n.pick("\(machine) 화면에도 같은 번호가 보이나요?", "Does \(machine) show the same number?"))
                digits(code)
                SecretPillButton(title: SecretVaultL10n.pick("번호가 같아요", "The numbers match"), isPrimary: true, fillsWidth: true) {
                    state = .confirmed
                    dismiss()
                }
                SecretPillButton(title: SecretVaultL10n.pick("번호가 달라요", "They are different"), fillsWidth: true) { state = .mismatch }
            case .mismatch:
                note(SecretVaultL10n.pick("다른 기기에 연결됐을 수 있어요. 아무것도 입력하지 말고 \(SecretVaultL10n.particle(machine, "를", "을")) 다시 페어링하세요.",
                                          "You may be connected to a different machine. Enter nothing, and pair \(machine) again."))
                close
            case .unavailable:
                note(SecretVaultL10n.pick("이 폰에는 비교할 번호가 없어요. 설정 > 기기에서 \(SecretVaultL10n.particle(machine, "를", "을")) 다시 페어링하면 입력할 수 있어요.",
                                          "This phone has no code to compare. Pair \(machine) again in Settings > Machines to enter secrets."))
                close
            case .confirmed:
                note(SecretVaultL10n.pick("확인했어요.", "Checked."))
                close
            }
        }
        .padding(24)
        .frame(maxWidth: .infinity, alignment: .topLeading)
    }

    private var close: some View {
        SecretPillButton(title: SecretVaultL10n.pick("닫기", "Close"), isPrimary: true, fillsWidth: true) { dismiss() }
    }

    private func note(_ text: String) -> some View {
        Text(text).goatScaledFont(size: 15).foregroundStyle(palette.foregroundMuted.color).fixedSize(horizontal: false, vertical: true)
    }

    private func digits(_ code: String) -> some View {
        Text("\(code.prefix(3)) \(code.suffix(3))")
            .goatScaledFont(size: 34, weight: .medium, design: .monospaced)
            .monospacedDigit()
            .foregroundStyle(palette.foreground.color)
            .frame(maxWidth: .infinity, minHeight: 84)
            .background(RoundedRectangle(cornerRadius: 16, style: .continuous).fill(ThreadRNFeedStyle.customAnswerInputBg(for: palette).color))
            .accessibilityLabel(code.map(String.init).joined(separator: " "))
    }
}
