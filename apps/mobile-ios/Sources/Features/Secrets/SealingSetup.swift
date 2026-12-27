import Foundation
import Observation
import SwiftUI

/// Registers this phone's signing key at the hub, so that the machine behind it can make an offer for this phone.
@MainActor
@Observable
final class SealingSetupModel {
    enum Phase: Equatable {
        case ready
        case asking
        /// The hub's own window has to agree.
        case approveOnComputer
        /// The key was there already, so the machine itself is older.
        case machineIsOlder
        /// The hub has no mesh id, and only a new pairing brings the key.
        case pairAgain
        case failed
    }

    private(set) var phase = Phase.ready
    /// Nil when the hub has no name on this phone.
    let hub: String?
    let hubID: String
    @ObservationIgnored private let bind: (_ pairingGen: Int) async throws -> QrApprovalKeyBindingResult
    @ObservationIgnored private let owner: any BiometricApprovalAuthorizer

    init(hub: String?, hubID: String, owner: any BiometricApprovalAuthorizer, bind: @escaping (Int) async throws -> QrApprovalKeyBindingResult) {
        self.hub = hub
        self.hubID = hubID
        self.owner = owner
        self.bind = bind
    }

    func register() async {
        guard phase != .asking else { return }
        phase = .asking
        guard await owner.authorizeApproval(reason: SecretVaultL10n.pick("이 폰의 서명 키를 등록해요.", "Register this phone's signing key.")) == .authorized else {
            phase = .ready
            return
        }
        do {
            switch try await bindKnowingGeneration() {
            case .alreadyBoundSameKey: phase = .machineIsOlder
            case .pendingOwnerConfirmation: phase = .approveOnComputer
            }
        } catch let error as QrApprovalServerError where ["missing_mesh_id", "missing_account_id", "missing_phone_context"].contains(error.code) {
            phase = .pairAgain
        } catch {
            phase = .failed
        }
    }

    /// The hub counts pairings and names its number once when ours is old.
    private func bindKnowingGeneration() async throws -> QrApprovalKeyBindingResult {
        do { return try await bind(0) } catch let error as QrApprovalServerError {
            guard error.code == "pairing_gen_mismatch", let generation = error.pairingGen else { throw error }
            return try await bind(generation)
        }
    }
}

struct SealingSetupSheet: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.dismiss) private var dismiss
    @Bindable var model: SealingSetupModel
    let onRecheck: () -> Void
    /// Nil when this screen cannot open the pairing page.
    let onPairAgain: (() -> Void)?

    var body: some View {
        ScrollView { SealingSetupContent(model: model, onRecheck: { dismiss(); onRecheck() }, onPairAgain: onPairAgain, onClose: { dismiss() }) }
            .scrollBounceBehavior(.basedOnSize)
            .background(palette.sheet.color.ignoresSafeArea())
            .presentationDetents([.medium, .large])
            .presentationDragIndicator(.visible)
    }
}

struct SealingSetupContent: View {
    let model: SealingSetupModel
    let onRecheck: () -> Void
    let onPairAgain: (() -> Void)?
    let onClose: () -> Void

    var body: some View {
        SecretStepLayout(title: SecretVaultL10n.pick("비공개 전송 설정", "Set up private sending")) {
            SecretStepNote(text: note)
            switch model.phase {
            case .ready, .asking, .failed:
                SecretPillButton(title: model.phase == .failed ? SecretVaultL10n.pick("다시 시도", "Try again") : SecretVaultL10n.pick("이 폰 등록", "Register this phone"),
                                 isPrimary: true, isDisabled: model.phase == .asking, fillsWidth: true) { Task { await model.register() } }
            case .approveOnComputer:
                SecretPillButton(title: SecretVaultL10n.pick("승인했어요, 다시 확인", "Approved, check again"), isPrimary: true, fillsWidth: true, action: onRecheck)
            case .pairAgain:
                if let onPairAgain {
                    SecretPillButton(title: SecretVaultL10n.pick("다시 연결하기", "Pair again"), isPrimary: true, fillsWidth: true, action: onPairAgain)
                }
            case .machineIsOlder:
                EmptyView()
            }
            SecretPillButton(title: SecretVaultL10n.pick("닫기", "Close"), fillsWidth: true, action: onClose)
        }
    }

    private var note: String {
        let hub = model.hub, koHub = hub ?? "이 허브"
        return switch model.phase {
        case .ready, .asking:
            SecretVaultL10n.pick("이 폰의 서명 키를 \(koHub)에 한 번 등록하면, \(SecretVaultL10n.particle(koHub, "는", "은")) 보내는 값을 전달만 하고 볼 수 없어요.",
                                 hub.map { "Register this phone's signing key on \($0) once. Then \($0) passes on what you send and cannot read it." }
                                     ?? "Register this phone's signing key on this hub once. Then this hub passes on what you send and cannot read it.")
        case .approveOnComputer:
            SecretVaultL10n.pick("\(koHub) 화면에서 이 폰의 등록을 승인해 주세요.",
                                 hub.map { "Approve this phone on the screen of \($0)." } ?? "Approve this phone on the screen of this hub.")
        case .machineIsOlder:
            SecretVaultL10n.pick("이 폰은 이미 등록되어 있어요. 요청한 컴퓨터의 GOAT 2를 업데이트하면 비공개로 보낼 수 있어요.",
                                 "This phone is already registered. Update GOAT 2 on the computer that asks to send privately.")
        case .pairAgain:
            SecretVaultL10n.pick("\(koHub)에서 등록할 수 없어요. \(koHub) 화면의 코드를 스캔해 이 폰을 다시 연결하면 키도 함께 등록돼요.",
                                 hub.map { "\($0) cannot register it here. Scan the code on \($0) to pair this phone again, which registers the key too." }
                                     ?? "this hub cannot register it here. Scan the code on this hub to pair this phone again, which registers the key too.")
        case .failed:
            SecretVaultL10n.pick("등록하지 못했어요. \(SecretVaultL10n.particle(koHub, "와", "과")) 연결됐는지 확인하고 다시 시도해 주세요.",
                                 hub.map { "The phone could not be registered. Check the connection to \($0) and try again." }
                                     ?? "The phone could not be registered. Check the connection to this hub and try again.")
        }
    }
}

/// Title, text and buttons of the small sheets about a connection.
struct SecretStepLayout<Content: View>: View {
    @Environment(\.goatPalette) private var palette
    let title: String
    @ViewBuilder let content: Content

    var body: some View {
        VStack(alignment: .leading, spacing: 18) {
            Text(title)
                .goatScaledFont(size: 20, weight: .semibold)
                .foregroundStyle(palette.foreground.color)
                .fixedSize(horizontal: false, vertical: true)
                .accessibilityAddTraits(.isHeader)
            content
        }
        .padding(24)
        .frame(maxWidth: .infinity, alignment: .topLeading)
    }
}

struct SecretStepNote: View {
    @Environment(\.goatPalette) private var palette
    let text: String

    var body: some View {
        Text(text).goatScaledFont(size: 15).foregroundStyle(palette.foregroundMuted.color).fixedSize(horizontal: false, vertical: true)
    }
}
