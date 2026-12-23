import Foundation

/// Text of the new memory page controls (web settings.memory.tree.*).
enum SettingsMemoryNewPageL10n {
    static var createUserFile: String { SettingsL10n.pair(en: "Create USER.md", ko: "USER.md 만들기") }
    static var newPage: String { SettingsL10n.pair(en: "New page", ko: "새 페이지") }
    static var userPreferences: String { SettingsL10n.pair(en: "User Preferences", ko: "사용자 기본 설정") }
    static var pageName: String { SettingsL10n.pair(en: "Page name", ko: "페이지 이름") }
    static var folder: String { SettingsL10n.pair(en: "Folder", ko: "폴더") }
    static var create: String { SettingsL10n.pair(en: "Create", ko: "만들기") }
    static var cancel: String { SettingsL10n.pair(en: "Cancel", ko: "취소") }
    static var nameInvalid: String { SettingsL10n.pair(en: "Use a name with letters or numbers, up to 120 bytes.", ko: "글자나 숫자가 있는 이름을 120바이트 이내로 입력하세요.") }
    static var pageExists: String { SettingsL10n.pair(en: "A page with this name already exists.", ko: "같은 이름의 페이지가 이미 있어요.") }
    static var projects: String { SettingsL10n.pair(en: "Projects", ko: "프로젝트") }
    static var machines: String { SettingsL10n.pair(en: "Machines", ko: "기기") }
    static var companies: String { SettingsL10n.pair(en: "Companies", ko: "회사") }
    static var people: String { SettingsL10n.pair(en: "People", ko: "사람") }
    static var concepts: String { SettingsL10n.pair(en: "Concepts", ko: "개념") }
    static var sites: String { SettingsL10n.pair(en: "Sites", ko: "사이트") }
    static var agent: String { SettingsL10n.pair(en: "Agent", ko: "에이전트") }
    static var bots: String { SettingsL10n.pair(en: "Bots", ko: "봇") }
    static var entities: String { SettingsL10n.pair(en: "Entities", ko: "엔티티") }
    static var work: String { SettingsL10n.pair(en: "Work", ko: "업무") }
    static var playbooks: String { SettingsL10n.pair(en: "Playbooks", ko: "플레이북") }
    static var tasks: String { SettingsL10n.pair(en: "Tasks", ko: "할 일") }

    static func name(_ folder: SettingsMemoryNewPage.Folder) -> String {
        switch folder {
        case .projects: projects
        case .machines: machines
        case .companies: companies
        case .people: people
        case .concepts: concepts
        case .sites: sites
        case .agent: agent
        case .bots: bots
        case .entities: entities
        case .work: work
        case .playbooks: playbooks
        case .tasks: tasks
        }
    }
}
