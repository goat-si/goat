import Foundation
import Observation

/// Create-sheet state from MobileBotProfileSheet.tsx and MobileBotCreationForm.tsx.
@Observable
@MainActor
public final class NewBotSheetModel: Identifiable {
    public struct MachineChoice: Identifiable, Equatable, Sendable {
        public let id: String
        public let name: String
        public let isHub: Bool
        public init(id: String, name: String, isHub: Bool = false) {
            self.id = id
            self.name = name
            self.isHub = isHub
        }
    }

    public let id: String
    public let openedOnMachineID: String
    public var machineID: String
    public var machineName: String
    public var onlineMachines: [MachineChoice]
    /// Resolved #6860 Auto-Hub target state (`nil` for standalone legacy callers).
    public var hubTarget: BotHubCreationTarget?
    public var name: String
    public var purpose: String
    public var shapeIndex: Int
    public var colorHex: String
    public var moreOpen: Bool
    public var choosingMachine = false
    public var busy = false
    public var errorText: String?
    /// RN `manage.canCreate` (MobileBotCreationForm.tsx:47): false while the client has no create-bot call, so
    /// Create stays disabled instead of failing after the tap.
    public let canCreate: Bool
    public private(set) var nameTyped = false
    public private(set) var nameChecked = false
    private var inFlight: Task<BotCreateResult, any Error>?

    // Model, colour and picture. A model and a picture belong to the computer they were picked on.
    let look: BotLookService?
    private(set) var modelChoices: [SettingsBotModelChoice] = []
    /// The computer did not answer, so the sheet offers to ask again.
    private(set) var modelsFailed = false
    /// What the bot starts on when the person picks nothing.
    private(set) var defaultModel: SettingsBotModelChoice?
    var modelChoiceID: String?
    private(set) var imagePath: String?
    private(set) var isPreparingPicture = false
    private(set) var pictureError: String?
    /// Moves on when the picks are dropped, so an answer for the earlier ones is ignored.
    private var pickGeneration = 0

    public convenience init(
        openedOnMachineID: String,
        machineName: String,
        onlineMachines: [MachineChoice],
        takenNames: [String],
        seed: String = "new-bot",
        moreOpen: Bool = false,
        canCreate: Bool = true,
        hubTarget: BotHubCreationTarget? = nil
    ) {
        self.init(
            openedOnMachineID: openedOnMachineID, machineName: machineName, onlineMachines: onlineMachines, takenNames: takenNames,
            seed: seed, moreOpen: moreOpen, canCreate: canCreate, hubTarget: hubTarget, look: nil
        )
    }

    init(
        openedOnMachineID: String,
        machineName: String,
        onlineMachines: [MachineChoice],
        takenNames: [String],
        seed: String = "new-bot",
        moreOpen: Bool = false,
        canCreate: Bool = true,
        hubTarget: BotHubCreationTarget? = nil,
        look: BotLookService?
    ) {
        self.look = look
        self.id = openedOnMachineID.isEmpty ? "hub-target-sheet" : openedOnMachineID
        self.openedOnMachineID = openedOnMachineID
        self.machineID = openedOnMachineID
        self.machineName = machineName
        self.onlineMachines = onlineMachines
        self.hubTarget = hubTarget
        self.name = NewBotNaming.generatedName(taken: takenNames)
        self.purpose = ""
        let face = BotFaceContractBridge.deriveBotFace(botID: seed)
        self.shapeIndex = face.shapeIndex
        self.colorHex = face.colorHex
        self.moreOpen = moreOpen
        self.canCreate = canCreate
    }

    public var isHubTarget: Bool {
        if let choice = onlineMachines.first(where: { $0.id == machineID }) {
            return choice.isHub
        }
        return hubTarget?.isHubTarget == true && !machineID.isEmpty
    }

    /// RN #6860 Auto-Hub block message when no valid target is selected (`waiting` / `offline` / `unpaired`).
    public var hubBlockNotice: String? {
        guard machineID.isEmpty, let hubTarget else { return nil }
        return hubTarget.blockNotice()
    }

    public func localizedHubBlockNotice(locale: Locale) -> String? {
        guard machineID.isEmpty, let hubTarget else { return nil }
        return BotL10n.hubBlockNotice(hubTarget, locale)
    }

    /// Words or a picture of the person. A generated name does not count.
    public var hasUnsavedText: Bool { nameTyped && !trimmedName.isEmpty || !purpose.isBlank || imagePath != nil }

    public var trimmedName: String {
        name.trimmingCharacters(in: .whitespacesAndNewlines)
    }

    public var nameMissing: Bool {
        trimmedName.isEmpty && nameChecked
    }

    public var machinePickerEnabled: Bool {
        guard !busy else { return false }
        return onlineMachines.count >= 2 || !machineID.isEmpty && onlineMachines.contains { $0.id != machineID }
    }

    public var canChooseAlternateMachineWhenBlocked: Bool {
        hubBlockNotice != nil && !onlineMachines.isEmpty && !busy
    }

    public var unavailableReason: String? {
        localizedUnavailableReason(locale: GoatL10n.activeLocale)
    }

    public func localizedUnavailableReason(locale: Locale) -> String? {
        guard !machineID.isEmpty else { return nil }
        if onlineMachines.contains(where: { $0.id == machineID }) { return nil }
        let label = machineName.isEmpty ? BotL10n.itsComputer(locale) : machineName
        return BotL10n.unavailableWhileOffline(label, locale)
    }

    public var noTargetNotice: String? {
        localizedNoTargetNotice(locale: GoatL10n.activeLocale)
    }

    public func localizedNoTargetNotice(locale: Locale) -> String? {
        if let notice = localizedHubBlockNotice(locale: locale) { return notice }
        guard machineID.isEmpty else { return nil }
        let label = machineName.isEmpty ? BotL10n.thisComputer(locale) : machineName
        return BotL10n.botsCreatedFromComputer(label, locale)
    }

    public var canSubmit: Bool {
        canCreate && !busy && !isPreparingPicture && !trimmedName.isEmpty && !machineID.isEmpty && unavailableReason == nil
    }

    public var createLabel: String {
        localizedCreateLabel(locale: GoatL10n.activeLocale)
    }

    public func localizedCreateLabel(locale: Locale) -> String {
        busy ? BotL10n.creating(locale) : BotL10n.create(locale)
    }

    public var preset: BotFacePreset {
        let index = min(max(shapeIndex, 0), max(BotFacePresets.shapes.count - 1, 0))
        return BotFacePresets.shapes[index]
    }

    public func noteNameChange(_ next: String) {
        name = String(next.prefix(64))
        nameTyped = true
    }

    public func noteNameBlur() {
        if nameTyped { nameChecked = true }
    }

    public func notePurpose(_ next: String) {
        purpose = String(next.prefix(4000))
    }

    public func selectShape(_ index: Int) {
        guard BotFacePresets.shapes.indices.contains(index) else { return }
        shapeIndex = index
    }

    public func shuffle(seed: String) {
        let face = BotFaceContractBridge.deriveBotFace(botID: seed)
        shapeIndex = face.shapeIndex
        colorHex = face.colorHex
    }

    /// Computers come and go while the sheet is open. The chosen one stays chosen, and the sheet says when it is away.
    func updateMachines(_ online: [MachineChoice]) {
        onlineMachines = online
        if online.isEmpty { choosingMachine = false }
    }

    public func selectMachine(_ choice: MachineChoice) {
        if choice.id != machineID { dropPicks() }
        machineID = choice.id
        machineName = choice.name
        choosingMachine = false
    }

    func selectColor(_ hex: String) {
        colorHex = hex
    }

    /// Reads the models of the computer the bot will live on. Without them the bot starts on the usual one.
    func loadModels() async {
        guard let look, !machineID.isEmpty else { return }
        let picks = pickGeneration
        modelsFailed = false
        let found: SettingsBotModelsSnapshot
        do {
            found = try await look.models(machineID)
        } catch {
            if picks == pickGeneration, !Task.isCancelled { modelsFailed = true }
            return
        }
        guard picks == pickGeneration else { return }
        // Without a catalog the only entry is a stand-in, which is nothing to choose.
        let isStandIn = found.choices.count == 1 && found.choices[0].model == "default"
        modelChoices = isStandIn ? [] : found.choices
        defaultModel = found.selected
    }

    func uploadPhoto(_ data: Data?, unreadable: String) async {
        guard let look, !machineID.isEmpty, !busy, !isPreparingPicture else { return }
        guard let data, !data.isEmpty else {
            pictureError = unreadable
            return
        }
        let picks = pickGeneration
        isPreparingPicture = true
        pictureError = nil
        do {
            let path = try await look.upload(machineID, data, "image/jpeg")
            guard picks == pickGeneration else { return }
            imagePath = path
        } catch {
            guard picks == pickGeneration else { return }
            pictureError = GoatBotFullViewModel.parityMessage(error)
        }
        isPreparingPicture = false
    }

    func makeGenerator() -> BotAvatarGeneratorModel? {
        guard let look, !machineID.isEmpty else { return nil }
        let picks = pickGeneration
        return BotAvatarGeneratorModel(service: look, machineID: machineID, botName: trimmedName) { [weak self] path in
            guard let self, picks == self.pickGeneration else { return }
            self.imagePath = path
            self.pictureError = nil
        }
    }

    func removePicture() {
        imagePath = nil
        pictureError = nil
    }

    /// Shows and uses the computer the bot really starts on. Its models load again, and a new photo goes there.
    private func follow(_ computer: MachineChoice) {
        onlineMachines = [computer] + onlineMachines.filter { $0.id != computer.id && $0.id != machineID }
        selectMachine(computer)
    }

    private func dropPicks() {
        pickGeneration += 1
        modelChoices = []
        modelsFailed = false
        defaultModel = nil
        modelChoiceID = nil
        isPreparingPicture = false
        removePicture()
    }

    public func submit(
        using create: @escaping (NewBotRequest) async throws -> BotCreateResult
    ) async -> Result<BotCreateResult, any Error>? {
        if trimmedName.isEmpty {
            nameChecked = true
            return nil
        }
        guard canSubmit else { return nil }
        if let inFlight {
            do { return .success(try await inFlight.value) }
            catch { return .failure(error) }
        }
        let request = NewBotRequest(
            machineID: machineID,
            name: trimmedName,
            purpose: purpose.trimmingCharacters(in: .whitespacesAndNewlines),
            shapeID: preset.id,
            colorHex: colorHex,
            model: modelChoices.first { $0.id == modelChoiceID },
            imagePath: imagePath
        )
        busy = true
        errorText = nil
        let task = Task { try await create(request) }
        inFlight = task
        do {
            let result = try await task.value
            inFlight = nil
            busy = false
            return .success(result)
        } catch {
            inFlight = nil
            busy = false
            errorText = GoatBotClientSentence.text(for: error) ?? error.localizedDescription
            if case NewBotError.computerChanged(let id, let name) = error { follow(MachineChoice(id: id, name: name, isHub: true)) }
            return .failure(error)
        }
    }
}
