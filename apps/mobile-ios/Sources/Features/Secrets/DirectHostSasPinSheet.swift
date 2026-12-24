import SwiftUI

/// The check with six digits. This phone works them out itself, and the machine shows its own. Scanning the machine's code is
/// the second way.
struct DirectHostSasPinSheet: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.dismiss) private var dismiss
    @Bindable var model: MachineCheckModel
    let onChecked: () -> Void
    /// Nil when this screen cannot open the scanner.
    let onScan: (() -> Void)?

    var body: some View {
        ScrollView {
            // The countdown is text only, so a second a step is enough.
            TimelineView(.periodic(from: .now, by: 1)) { moment in
                MachineCheckContent(model: model, onScan: onScan.map { scan in { dismiss(); scan() } }, onClose: close)
                    .onChange(of: moment.date) { Task { await model.expireIfDue() } }
            }
        }
        .scrollBounceBehavior(.basedOnSize)
        .background(palette.sheet.color.ignoresSafeArea())
        .secretPrivacyCover()
        .presentationDetents([.medium, .large])
        .presentationDragIndicator(.visible)
        .task { await model.begin() }
        .onDisappear { Task { await model.close() } }
    }

    private func close() {
        if model.phase == .checked { onChecked() }
        dismiss()
    }
}

struct MachineCheckContent: View {
    @Environment(\.goatPalette) private var palette
    let model: MachineCheckModel
    let onScan: (() -> Void)?
    let onClose: () -> Void

    var body: some View {
        SecretStepLayout(title: SecretVaultL10n.pick("이 컴퓨터 확인", "Check this computer")) {
            switch model.phase {
            case .starting:
                SecretStepNote(text: SecretVaultL10n.pick("\(model.machine)에서 번호를 받는 중이에요.", "Getting the number from \(model.machine)."))
                digits("", isWaiting: true)
                closeButton
            case .comparing(let code, _):
                SecretStepNote(text: SecretVaultL10n.pick("\(model.machine)의 GOAT 창에도 같은 번호가 보이나요?", "Does the GOAT window on \(model.machine) show the same number?"))
                digits(code)
                Text(SecretVaultL10n.pick("\(model.secondsLeft())초 남음", "\(model.secondsLeft()) seconds left"))
                    .goatScaledFont(size: 13)
                    .monospacedDigit()
                    .foregroundStyle(palette.foregroundMuted.color)
                SecretPillButton(title: SecretVaultL10n.pick("번호가 같아요", "The numbers match"), isPrimary: true, fillsWidth: true) { Task { await model.matches() } }
                SecretPillButton(title: SecretVaultL10n.pick("번호가 달라요", "They are different"), fillsWidth: true) { Task { await model.differs() } }
            case .checked:
                SecretStepNote(text: SecretVaultL10n.pick("확인했어요. 이제 이 폰이 \(model.machine)만 열 수 있게 잠가서 보내요.",
                                                          "Checked. This phone now locks what you send so that only \(model.machine) can open it."))
                closeButton
            case .different:
                SecretStepNote(text: SecretVaultL10n.pick("다른 컴퓨터에 연결됐을 수 있어요. 아무것도 입력하지 말고, \(model.machine) 화면의 코드를 스캔해 확인하세요.",
                                                          "You may be connected to a different computer. Enter nothing, and scan the code on the screen of \(model.machine) to check."))
                scanButton(isPrimary: true)
                closeButton
            case .problem(let problem):
                SecretStepNote(text: SecretVaultL10n.machineCheck(problem, machine: model.machine))
                if problem.canRetry {
                    SecretPillButton(title: SecretVaultL10n.pick("다시 시도", "Try again"), isPrimary: true, fillsWidth: true) { Task { await model.begin() } }
                }
                scanButton(isPrimary: !problem.canRetry)
                closeButton
            }
        }
    }

    @ViewBuilder private func scanButton(isPrimary: Bool) -> some View {
        if let onScan {
            SecretPillButton(title: SecretVaultL10n.pick("화면의 코드 스캔", "Scan its code"), isPrimary: isPrimary, fillsWidth: true, action: onScan)
        }
    }

    private var closeButton: some View {
        SecretPillButton(title: SecretVaultL10n.pick("닫기", "Close"), isPrimary: model.phase == .checked, fillsWidth: true, action: onClose)
    }

    private func digits(_ code: String, isWaiting: Bool = false) -> some View {
        Group {
            if isWaiting { ProgressView() } else { Text("\(code.prefix(3)) \(code.suffix(3))") }
        }
        .goatScaledFont(size: 34, weight: .medium, design: .monospaced)
        .monospacedDigit()
        .minimumScaleFactor(0.5)
        .lineLimit(1)
        .foregroundStyle(palette.foreground.color)
        .frame(maxWidth: .infinity, minHeight: 84)
        .background(RoundedRectangle(cornerRadius: 16, style: .continuous).fill(ThreadRNFeedStyle.customAnswerInputBg(for: palette).color))
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(isWaiting ? SecretVaultL10n.pick("번호를 기다리는 중", "Waiting for the number") : code.map(String.init).joined(separator: " "))
    }
}

/// The small sheet that is open over a request.
enum SecretConnectionStep: Identifiable {
    case check(MachineCheckModel)
    case setUp(SealingSetupModel)

    var id: ObjectIdentifier {
        switch self {
        case .check(let model): ObjectIdentifier(model)
        case .setUp(let model): ObjectIdentifier(model)
        }
    }
}

extension MachineCheckProblem {
    var canRetry: Bool { ![.otherMachine, .notSupported].contains(self) }
}
