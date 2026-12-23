import Foundation

/// Text of the project edit controls (web settings.projects.*).
enum SettingsProjectEditL10n {
    static var defaults: String { SettingsL10n.pair(en: "Workspace & thread defaults", ko: "작업 공간 및 스레드 기본값") }
    static var defaultModel: String { SettingsL10n.pair(en: "Default model", ko: "기본 모델") }
    static var automatic: String { SettingsL10n.pair(en: "Automatic", ko: "자동") }
    static var chooseModel: String { SettingsL10n.pair(en: "Choose model", ko: "모델 선택") }
    static var searchModels: String { SettingsL10n.pair(en: "Search models", ko: "모델 검색") }
    static var noModels: String { SettingsL10n.pair(en: "No models match.", ko: "일치하는 모델이 없어요.") }
    static var workspaceMode: String { SettingsL10n.pair(en: "Default workspace mode", ko: "기본 작업 공간 모드") }
    static var envAutomatic: String { SettingsL10n.pair(en: "Automatic (host default)", ko: "자동(호스트 기본값)") }
    static var envLocal: String { SettingsL10n.pair(en: "Local checkout", ko: "로컬 체크아웃") }
    static var envWorktree: String { SettingsL10n.pair(en: "Isolated worktree", ko: "격리된 워크트리") }
    static var autoPull: String { SettingsL10n.pair(en: "Auto-pull updates", ko: "업데이트 자동 가져오기") }
    static var autoPullDetail: String { SettingsL10n.pair(en: "Automatically pulls updates from the upstream branch when the working tree is clean and a fast-forward is possible.", ko: "작업 트리가 깨끗하고 빨리 감기가 가능하면 업스트림 브랜치에서 업데이트를 자동으로 가져옵니다.") }
    static var projectFolder: String { SettingsL10n.pair(en: "Project folder", ko: "프로젝트 폴더") }
    static var changeFolder: String { SettingsL10n.pair(en: "Change folder", ko: "폴더 변경") }
    static var useFolder: String { SettingsL10n.pair(en: "Use this folder", ko: "이 폴더 사용") }
    static var folderPath: String { SettingsL10n.pair(en: "Folder path", ko: "폴더 경로") }
    static var memberFolders: String { SettingsL10n.pair(en: "Member folders", ko: "구성 폴더") }
    static var memberFoldersEmpty: String { SettingsL10n.pair(en: "No extra member folders attached.", ko: "추가로 연결된 폴더가 없어요.") }
    static var addFolder: String { SettingsL10n.pair(en: "Add folder", ko: "폴더 추가") }
    static var remove: String { SettingsL10n.pair(en: "Remove", ko: "제거") }
    static func removeNamed(_ name: String) -> String {
        SettingsL10n.pair(en: "Remove \(name)", ko: "\(name) 제거")
    }
    static var removeFolderQuestion: String { SettingsL10n.pair(en: "Remove this folder from the project?", ko: "이 폴더를 프로젝트에서 제거할까요?") }
    static var removeFolderDetail: String { SettingsL10n.pair(en: "The folder stays on the computer. Its own actions and secret bindings in this project are removed.", ko: "폴더는 컴퓨터에 남습니다. 이 프로젝트에서 폴더에 설정한 작업과 시크릿 연결은 제거됩니다.") }
    static var folderListed: String { SettingsL10n.pair(en: "This folder is already added.", ko: "이미 추가된 폴더예요.") }
    static var projectIcon: String { SettingsL10n.pair(en: "Project icon", ko: "프로젝트 아이콘") }
    static var iconStyle: String { SettingsL10n.pair(en: "Icon style", ko: "아이콘 스타일") }
    static var monogram: String { SettingsL10n.pair(en: "Monogram", ko: "모노그램") }
    static var emoji: String { SettingsL10n.pair(en: "Emoji", ko: "이모지") }
    static var symbol: String { SettingsL10n.pair(en: "Symbol", ko: "기호") }
    static var color: String { SettingsL10n.pair(en: "Color", ko: "색상") }
    static var iconAutomatic: String { SettingsL10n.pair(en: "Reset to automatic icon", ko: "자동 아이콘으로 되돌리기") }
    static var iconAllCheckouts: String { SettingsL10n.pair(en: "The icon is saved on every checkout shown on this page.", ko: "이 페이지에 표시된 모든 체크아웃에 아이콘이 저장됩니다.") }
    static var monogramEmpty: String { SettingsL10n.pair(en: "Enter 1 or 2 characters for the monogram.", ko: "모노그램에 1~2자를 입력하세요.") }
    static var monogramStart: String { SettingsL10n.pair(en: "Monogram must start with a letter or number.", ko: "모노그램은 글자나 숫자로 시작해야 해요.") }
    static var monogramTooLong: String { SettingsL10n.pair(en: "Monogram must be at most 2 characters.", ko: "모노그램은 최대 2자예요.") }
    static var emojiEmpty: String { SettingsL10n.pair(en: "Enter an emoji.", ko: "이모지를 입력하세요.") }
    static var emojiTooLong: String { SettingsL10n.pair(en: "Emoji is too long.", ko: "이모지가 너무 길어요.") }
    static var addAction: String { SettingsL10n.pair(en: "Add action", ko: "작업 추가") }
    static var newAction: String { SettingsL10n.pair(en: "New action", ko: "새 작업") }
    static var editAction: String { SettingsL10n.pair(en: "Edit action", ko: "작업 편집") }
    static var edit: String { SettingsL10n.pair(en: "Edit", ko: "편집") }
    static var delete: String { SettingsL10n.pair(en: "Delete", ko: "삭제") }
    static var save: String { SettingsL10n.pair(en: "Save", ko: "저장") }
    static var cancel: String { SettingsL10n.pair(en: "Cancel", ko: "취소") }
    static var tryAgain: String { SettingsL10n.pair(en: "Try again", ko: "다시 시도") }
    static var name: String { SettingsL10n.pair(en: "Name", ko: "이름") }
    static var command: String { SettingsL10n.pair(en: "Command", ko: "명령") }
    static var icon: String { SettingsL10n.pair(en: "Icon", ko: "아이콘") }
    static var triggers: String { SettingsL10n.pair(en: "Lifecycle triggers", ko: "실행 시점") }
    static var runOnWorktreeCreate: String { SettingsL10n.pair(en: "Run on worktree create", ko: "워크트리 생성 시 실행") }
    static var waitForSetup: String { SettingsL10n.pair(en: "Wait for setup to finish before starting the agent", ko: "설정이 끝날 때까지 기다린 뒤 에이전트 시작") }
    static var runOnSettle: String { SettingsL10n.pair(en: "Run on settle", ko: "정리할 때 실행") }
    static var stopOnSettle: String { SettingsL10n.pair(en: "Stop on settle", ko: "정리할 때 중지") }
    static var runAsCheck: String { SettingsL10n.pair(en: "Run as check after completed turns", ko: "턴 완료 후 검사로 실행") }
    static var checkInShared: String { SettingsL10n.pair(en: "Also run check in shared checkout (not only worktrees)", ko: "공유 체크아웃에서도 검사 실행(워크트리만이 아님)") }
    static var previewURL: String { SettingsL10n.pair(en: "Preview URL (optional)", ko: "미리보기 URL(선택)") }
    static var autoOpenPreview: String { SettingsL10n.pair(en: "Auto-open preview when this action starts", ko: "이 작업이 시작되면 미리보기 자동 열기") }
    static func setupMoves(_ name: String) -> String {
        SettingsL10n.pair(en: "Saving moves worktree setup from “\(name)” to this action.", ko: "저장하면 워크트리 설정이 “\(name)”에서 이 작업으로 옮겨집니다.")
    }
    static func settleMoves(_ name: String) -> String {
        SettingsL10n.pair(en: "Saving moves run-on-settle from “\(name)” to this action.", ko: "저장하면 정리 시 실행이 “\(name)”에서 이 작업으로 옮겨집니다.")
    }
    static func checkMoves(_ name: String) -> String {
        SettingsL10n.pair(en: "Saving moves the check role from “\(name)” to this action.", ko: "저장하면 검사 역할이 “\(name)”에서 이 작업으로 옮겨집니다.")
    }
    static func deleteActionQuestion(_ name: String) -> String {
        SettingsL10n.pair(en: "Delete the action “\(name)”?", ko: "“\(name)” 작업을 삭제할까요?")
    }
    static var deleteActionDetail: String { SettingsL10n.pair(en: "The action is removed from this project on its computer.", ko: "이 작업이 컴퓨터의 프로젝트에서 제거됩니다.") }
    static var actionGone: String { SettingsL10n.pair(en: "This action no longer exists on the computer.", ko: "이 작업은 컴퓨터에 더 이상 없어요.") }
    static var projectGone: String { SettingsL10n.pair(en: "This project no longer exists on the computer.", ko: "이 프로젝트는 컴퓨터에 더 이상 없어요.") }
    static var loadFailed: String { SettingsL10n.pair(en: "Could not load the project's settings.", ko: "프로젝트 설정을 불러오지 못했어요.") }
    static var readFailed: String { SettingsL10n.pair(en: "The computer did not return its projects. Try again.", ko: "컴퓨터가 프로젝트를 보내지 않았어요. 다시 시도하세요.") }
    static var saveUnconfirmed: String { SettingsL10n.pair(en: "The computer did not confirm the project change.", ko: "컴퓨터가 프로젝트 변경을 확인해 주지 않았어요.") }
    static var iconPlay: String { SettingsL10n.pair(en: "Play", ko: "실행") }
    static var iconTest: String { SettingsL10n.pair(en: "Test", ko: "테스트") }
    static var iconLint: String { SettingsL10n.pair(en: "Lint", ko: "린트") }
    static var iconConfigure: String { SettingsL10n.pair(en: "Configure", ko: "구성") }
    static var iconBuild: String { SettingsL10n.pair(en: "Build", ko: "빌드") }
    static var iconDebug: String { SettingsL10n.pair(en: "Debug", ko: "디버그") }
    static var colorGray: String { SettingsL10n.pair(en: "Gray", ko: "회색") }
    static var colorRed: String { SettingsL10n.pair(en: "Red", ko: "빨강") }
    static var colorOrange: String { SettingsL10n.pair(en: "Orange", ko: "주황") }
    static var colorAmber: String { SettingsL10n.pair(en: "Amber", ko: "호박색") }
    static var colorYellow: String { SettingsL10n.pair(en: "Yellow", ko: "노랑") }
    static var colorLime: String { SettingsL10n.pair(en: "Lime", ko: "라임") }
    static var colorGreen: String { SettingsL10n.pair(en: "Green", ko: "초록") }
    static var colorEmerald: String { SettingsL10n.pair(en: "Emerald", ko: "에메랄드") }
    static var colorTeal: String { SettingsL10n.pair(en: "Teal", ko: "청록") }
    static var colorCyan: String { SettingsL10n.pair(en: "Cyan", ko: "시안") }
    static var colorSky: String { SettingsL10n.pair(en: "Sky", ko: "하늘색") }
    static var colorBlue: String { SettingsL10n.pair(en: "Blue", ko: "파랑") }
    static var colorIndigo: String { SettingsL10n.pair(en: "Indigo", ko: "남색") }
    static var colorViolet: String { SettingsL10n.pair(en: "Violet", ko: "바이올렛") }
    static var colorPurple: String { SettingsL10n.pair(en: "Purple", ko: "보라") }
    static var colorFuchsia: String { SettingsL10n.pair(en: "Fuchsia", ko: "자홍") }
    static var colorPink: String { SettingsL10n.pair(en: "Pink", ko: "분홍") }
    static var colorRose: String { SettingsL10n.pair(en: "Rose", ko: "장미색") }

    static func colorName(_ color: String) -> String {
        switch color {
        case "red": colorRed
        case "orange": colorOrange
        case "amber": colorAmber
        case "yellow": colorYellow
        case "lime": colorLime
        case "green": colorGreen
        case "emerald": colorEmerald
        case "teal": colorTeal
        case "cyan": colorCyan
        case "sky": colorSky
        case "blue": colorBlue
        case "indigo": colorIndigo
        case "violet": colorViolet
        case "purple": colorPurple
        case "fuchsia": colorFuchsia
        case "pink": colorPink
        case "rose": colorRose
        default: colorGray
        }
    }

    static func scriptIcon(_ icon: String) -> String {
        switch icon {
        case "test": iconTest
        case "lint": iconLint
        case "configure": iconConfigure
        case "build": iconBuild
        case "debug": iconDebug
        default: iconPlay
        }
    }

    static func problem(_ problem: SettingsProjectIconDraft.Problem) -> String {
        switch problem {
        case .monogramEmpty: monogramEmpty
        case .monogramStart: monogramStart
        case .monogramTooLong: monogramTooLong
        case .emojiEmpty: emojiEmpty
        case .emojiTooLong: emojiTooLong
        }
    }
}
