import Foundation

enum SecretProvidersL10n {
    private static func pick(_ ko: String, _ en: GoatL10nSourceText) -> String { GoatL10n.sourceText(en, ko: ko) }

    /// Korean whose particle depends on the name before it. A catalog entry cannot choose one, so the Korean stays here.
    private static func pickWithParticle(_ ko: String, _ en: GoatL10nSourceText) -> String {
        GoatL10n.isKoreanLocale() ? ko : GoatL10n.sourceText(en)
    }

    static var title: String { pick("1Password 계정", "1Password accounts") }
    static var intro: String {
        pick("에이전트가 op:// 참조를 읽을 때 쓰는 계정이에요. 비밀번호나 키는 여기에 저장하지 않아요.",
             "Accounts that op:// references are read from. No password or key is stored here.")
    }
    static func empty(_ machine: String) -> String {
        pick("\(machine)에 등록된 1Password 계정이 없어요.", "\(machine) has no 1Password account yet.")
    }
    static var add: String { pick("계정 추가", "Add account") }
    static var edit: String { pick("계정 편집", "Edit account") }
    static var remove: String { pick("계정 제거", "Remove account") }
    static var removeAnyway: String { pick("그래도 제거", "Remove anyway") }
    static var cancel: String { pick("취소", "Cancel") }
    static var save: String { pick("저장", "Save") }
    static var retry: String { pick("다시 시도", "Try again") }
    static var test: String { pick("연결 테스트", "Test connection") }
    static var testing: String { pick("테스트 중. 컴퓨터에서 1Password 잠금을 풀어 주세요.", "Testing. Unlock 1Password on the computer if it asks.") }
    static var idField: String { pick("이름 (예: work)", "Name (e.g. work)") }
    static var labelField: String { pick("표시 이름 (선택)", "Label (optional)") }
    static var accountField: String { pick("로그인 주소 (예: team.1password.com)", "Sign-in address (e.g. team.1password.com)") }
    static var vaultField: String { pick("기본 보관함 (선택)", "Default vault (optional)") }
    static var idHint: String {
        pick("참조가 이 이름으로 계정을 찾아요. 영문, 숫자, -, _를 쓸 수 있고 나중에 바꿀 수 없어요.",
             "References find the account by this name. Letters, digits, - and _ work, and it cannot be changed later.")
    }
    static var usedBy: String { pick("사용하는 곳", "Used by") }
    static var unused: String { pick("사용하는 곳이 없어요.", "Nothing uses it.") }

    static func use(_ use: OnePasswordUse) -> String {
        switch use.kind {
        case .project: pick("프로젝트 · \(use.name)", "Project · \(use.name)")
        case .mcpServer: pick("MCP 서버 · \(use.name)", "MCP server · \(use.name)")
        case .other: use.name
        }
    }

    static func removeTitle(_ account: OnePasswordAccount) -> String {
        pickWithParticle("\(SecretVaultL10n.particle(account.title, "를", "을")) 제거할까요?", "Remove \(account.title)?")
    }
    static func removeMessage(_ uses: [OnePasswordUse]) -> String {
        guard !uses.isEmpty else { return pick("1Password의 항목은 그대로 있어요.", "Your items in 1Password stay as they are.") }
        let places = uses.map(use).joined(separator: "\n")
        return pick("아직 여기에서 사용해요.\n\(places)\n\n제거하면 이곳들이 값을 읽지 못하거나 컴퓨터의 기본 1Password 계정을 쓰게 돼요.",
                    "It is still used here.\n\(places)\n\nWithout it, these cannot read their values, or use the computer's default 1Password account.")
    }

    static func test(_ result: OnePasswordTestResult) -> String {
        switch result {
        case .ok: pick("연결됐어요.", "Connected.")
        case .cliMissing: pick("이 컴퓨터에 1Password CLI(op)가 없어요. 설치한 뒤 다시 테스트해 주세요.", "The 1Password CLI (op) is not installed on this computer. Install it and test again.")
        case .signedOut: pick("1Password에 로그인되어 있지 않아요. 컴퓨터에서 로그인해 주세요.", "1Password is signed out. Sign in on the computer.")
        case .vaultNotFound: pick("이 계정에 그 보관함이 없어요. 보관함 이름을 확인해 주세요.", "This account has no such vault. Check the vault name.")
        case .timedOut: pick("시간 안에 응답이 없었어요. 컴퓨터에서 1Password 잠금을 풀고 다시 테스트해 주세요.", "No answer in time. Unlock 1Password on the computer and test again.")
        case .busy: pick("다른 테스트가 진행 중이에요. 잠시 뒤 다시 시도해 주세요.", "Another test is running. Try again in a moment.")
        case .failed: pick("연결하지 못했어요. 로그인 주소를 확인해 주세요.", "It could not connect. Check the sign-in address.")
        }
    }

    static func problem(_ problem: SecretProvidersProblem, machine: String) -> String {
        switch problem {
        case .offline: pickWithParticle("\(SecretVaultL10n.particle(machine, "가", "이")) 연결되어 있지 않아요.", "\(machine) is not connected.")
        case .notSupported: pick("\(machine)의 GOAT 2를 업데이트하면 여기에서 관리할 수 있어요.", "Update GOAT 2 on \(machine) to manage its accounts here.")
        case .notAllowed: pick("이 폰은 \(machine)의 설정을 바꿀 수 없어요.", "This phone may not change the settings of \(machine).")
        case .changed: pick("다른 곳에서 계정을 바꿨어요. 새 목록을 확인하고 다시 해 주세요.", "The accounts were changed elsewhere. Check the new list and try again.")
        case .nameTaken: pick("다른 비밀 저장소가 이미 이 이름을 써요.", "Another secret provider already has this name.")
        case .damagedFile: pick("\(machine)의 secret-providers.json 파일이 손상됐어요. 그 컴퓨터에서 직접 고쳐야 해요.", "secret-providers.json on \(machine) is damaged. Repair it on that computer first.")
        case .invalidID: pick("이름은 영문, 숫자, -, _로 64자까지 쓸 수 있고 영문이나 숫자로 시작해야 해요.", "A name has up to 64 letters, digits, - and _, and starts with a letter or digit.")
        case .invalidLabel: pick("표시 이름이 너무 길거나 쓸 수 없는 문자가 있어요.", "The label is too long or has characters that cannot be used.")
        case .invalidAccount: pick("로그인 주소나 계정 ID가 올바르지 않아요.", "The sign-in address or account id is not valid.")
        case .invalidVault: pick("보관함 이름이 올바르지 않아요.", "The vault name is not valid.")
        case .failed: pick("변경하지 못했어요. 다시 시도해 주세요.", "The change did not work. Try again.")
        }
    }
}
