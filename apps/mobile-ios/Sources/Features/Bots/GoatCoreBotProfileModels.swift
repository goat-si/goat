import Foundation

public struct SettingsBotAvatarCandidate: Equatable, Sendable {
    public let mediaID: String
    public let previewURL: String
    public init(mediaID: String, previewURL: String) { self.mediaID = mediaID; self.previewURL = previewURL }
}

public enum SettingsBotToolSelection: Equatable, Sendable {
    case all
    case names([String])
    case except([String])
    case unknown
    public var summary: String {
        switch self {
        case .all: "All"
        case .names(let names): names.isEmpty ? "None" : names.joined(separator: ", ")
        case .except(let names): "All except: " + names.joined(separator: ", ")
        case .unknown: "Unknown"
        }
    }
}
public struct SettingsBotTools: Equatable, Sendable {
    public let mcpServers: SettingsBotToolSelection
    public let skills: SettingsBotToolSelection
    public init(mcpServers: SettingsBotToolSelection, skills: SettingsBotToolSelection) {
        self.mcpServers = mcpServers; self.skills = skills
    }
}

public struct SettingsBotProfileUpdate: Equatable, Sendable {
    public let name: String?
    public let avatarImageURL: String?
    public let colorChanged: Bool
    public let color: String?
    public let purpose: String?
    public let runtimeMode: String?
    public let finalConfirm: Bool?
    public let instructions: String?
    public let avatarImageChanged: Bool
    public let avatar: String?
    public let avatarCrop: String?
    public init(name: String?, avatarImageURL: String?, colorChanged: Bool, color: String?, purpose: String? = nil,
                runtimeMode: String? = nil, finalConfirm: Bool? = nil, instructions: String? = nil,
                avatarImageChanged: Bool = false, avatar: String? = nil, avatarCrop: String? = nil) {
        self.name = name; self.avatarImageURL = avatarImageURL; self.colorChanged = colorChanged; self.color = color
        self.purpose = purpose; self.runtimeMode = runtimeMode; self.finalConfirm = finalConfirm; self.instructions = instructions
        self.avatarImageChanged = avatarImageChanged; self.avatar = avatar; self.avatarCrop = avatarCrop
    }
}

// RN: SettingsGoatBotRouteScreen.tsx:285-322, 369-408.
public struct SettingsBotProfile: Identifiable, Equatable, Sendable {
    public let id: String
    public let name: String
    public let isMain: Bool
    public let archived: Bool
    public let sessionThreadID: String?
    public let excludeSharedMemory: Bool
    public let avatarImageURL: String?
    public let color: String?
    public let purpose: String?
    public let runtimeMode: String?
    public let finalConfirm: Bool?
    public let instructions: String?
    public let avatar: String?
    public let avatarCrop: String?
    public let tools: SettingsBotTools?
    public init(id: String, name: String, isMain: Bool, archived: Bool, sessionThreadID: String? = nil,
                excludeSharedMemory: Bool = false, avatarImageURL: String? = nil, color: String? = nil,
                purpose: String? = nil, runtimeMode: String? = nil, finalConfirm: Bool? = nil, instructions: String? = nil,
                avatar: String? = nil, avatarCrop: String? = nil, tools: SettingsBotTools? = nil) {
        self.id = id; self.name = name; self.isMain = isMain; self.archived = archived
        self.sessionThreadID = sessionThreadID; self.excludeSharedMemory = excludeSharedMemory; self.avatarImageURL = avatarImageURL; self.color = color
        self.purpose = purpose; self.runtimeMode = runtimeMode; self.finalConfirm = finalConfirm; self.instructions = instructions
        self.avatar = avatar; self.avatarCrop = avatarCrop
        self.tools = tools
    }
}

public struct SettingsBotProfileSnapshot: Equatable, Sendable {
    public let environmentID: String
    public let connected: Bool
    public let writable: Bool
    public let supportsProfileEditing: Bool
    public let canManage: Bool
    public let supportsMemoryIsolation: Bool
    public let supportsAvatarUpload: Bool
    public let supportsColor: Bool
    public let supportsInstructions: Bool
    public let supportsTools: Bool
    public let imageModels: [String]
    public let bots: [SettingsBotProfile]
    public init(environmentID: String, connected: Bool, writable: Bool, supportsProfileEditing: Bool = false, canManage: Bool = false,
                supportsMemoryIsolation: Bool = false, supportsAvatarUpload: Bool = false,
                supportsColor: Bool = false, supportsInstructions: Bool = false, supportsTools: Bool = false,
                imageModels: [String] = [], bots: [SettingsBotProfile]) {
        self.environmentID = environmentID; self.connected = connected; self.writable = writable; self.supportsProfileEditing = supportsProfileEditing
        self.canManage = canManage; self.supportsMemoryIsolation = supportsMemoryIsolation
        self.supportsAvatarUpload = supportsAvatarUpload; self.supportsColor = supportsColor
        self.supportsInstructions = supportsInstructions; self.supportsTools = supportsTools; self.imageModels = imageModels; self.bots = bots
    }
}
