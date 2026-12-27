import Foundation
import Observation

/// The computer's calls behind a bot's model, photo and generated picture. Pictures and models belong to one computer.
struct BotLookService {
    var models: @MainActor (_ machineID: String) async throws -> SettingsBotModelsSnapshot
    var imageModels: @MainActor (_ machineID: String) async throws -> [String]
    var upload: @MainActor (_ machineID: String, Data, _ mimeType: String) async throws -> String
    var generate: @MainActor (_ machineID: String, _ prompt: String, _ model: String?) async throws -> SettingsBotAvatarCandidate
    var adopt: @MainActor (_ machineID: String, _ mediaID: String) async throws -> String
    /// A saved bot picture (`/api/bots/avatars/…`).
    var loadPicture: BotAvatarImageLoader
    /// A picture that was just made. Its path is a media token without a file name, which the avatar route refuses.
    var loadPreview: BotAvatarImageLoader
}

extension BotLookService {
    init(client: any GoatCoreClientProtocol) {
        self.init(
            models: { try await client.loadSettingsBotModels(environmentID: $0) },
            imageModels: { try await client.loadBotProfileSettings(environmentID: $0).imageModels },
            upload: { try await client.uploadSettingsBotAvatar(environmentID: $0, data: $1, mimeType: $2) },
            generate: { try await client.generateSettingsBotAvatar(environmentID: $0, prompt: $1, model: $2) },
            adopt: { try await client.adoptSettingsBotAvatar(environmentID: $0, mediaID: $1) },
            loadPicture: { try await client.loadSettingsBotAvatar(environmentID: $0, path: $1) },
            loadPreview: {
                let file = try await client.downloadMediaFile(environmentId: $0, path: $1, fileName: nil, mimeType: nil).localFileURL
                defer { try? FileManager.default.removeItem(at: file) }
                return try Data(contentsOf: file)
            }
        )
    }
}

/// The Hub moved, so the bot belongs on another computer than the one its model and picture were picked on.
enum NewBotError: LocalizedError {
    case computerChanged(id: String, name: String)

    var errorDescription: String? { BotL10n.picksStayBehind(GoatL10n.activeLocale) }
}

/// Describe, generate, look and take (RN MobileBotProfileSheet.tsx:153-182, 437-500). A result that arrives after the
/// sheet closed is dropped.
@Observable
@MainActor
final class BotAvatarGeneratorModel: Identifiable {
    private let service: BotLookService
    private let machineID: String
    private let botName: String
    private let onUse: (String) -> Void

    var prompt = ""
    var style = SettingsBotAvatarGeneration.Style.minimal
    var selectedModel: String?
    /// Nil until the computer answered.
    private(set) var imageModels: [String]?
    private(set) var candidate: SettingsBotAvatarCandidate?
    private(set) var isWorking = false
    private(set) var error: String?
    private(set) var isDone = false
    private var isClosed = false
    let aiDataScope = "bot-picture:\(UUID().uuidString)"

    init(service: BotLookService, machineID: String, botName: String, onUse: @escaping (String) -> Void) {
        self.service = service
        self.machineID = machineID
        self.botName = botName.trimmingCharacters(in: .whitespacesAndNewlines)
        self.onUse = onUse
    }

    func load() async {
        guard imageModels == nil else { return }
        error = nil
        do { imageModels = try await service.imageModels(machineID) } catch { show(error) }
    }

    func generate() async {
        guard !isWorking, !isClosed else { return }
        let recipient = AIDataRecipient(
            imageModel: selectedModel, among: imageModels ?? [], computerID: machineID, computerName: GoatMachineNameDirectory.shared.name(for: machineID)
        )
        guard await AIDataConsentGate.shared.confirm(recipient, in: aiDataScope) else { return }
        let subject = prompt.trimmingCharacters(in: .whitespacesAndNewlines)
        let description = subject.isEmpty ? "\(botName.isEmpty ? "assistant" : botName) bot character" : subject
        await work {
            let made = try await self.service.generate(self.machineID, "\(description), \(self.style.suffix)", self.selectedModel)
            if !self.isClosed { self.candidate = made }
        }
    }

    func use() async {
        guard let candidate else { return }
        await work {
            let path = try await self.service.adopt(self.machineID, candidate.mediaID)
            guard !self.isClosed else { return }
            self.onUse(path)
            self.isDone = true
        }
    }

    func close() { isClosed = true }

    func loadPreview(_ path: String) async throws -> Data { try await service.loadPreview(machineID, path) }

    private func work(_ job: () async throws -> Void) async {
        guard !isWorking, !isClosed else { return }
        isWorking = true
        error = nil
        do { try await job() } catch { show(error) }
        isWorking = false
    }

    private func show(_ failure: any Error) {
        guard !isClosed else { return }
        error = GoatBotFullViewModel.parityMessage(failure)
    }
}
