import SwiftUI

/// Edit bot for a member (RN MobileBotEditSheet.tsx, MobileBotProfileSheet.tsx): name, face or photo, purpose,
/// instructions, runtime mode, final confirmation and work machine. Save sends only what changed.
struct GoatBotMemberEditorSheet: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let viewModel: GoatBotFullViewModel
    let editor: GoatBotMemberEditor
    @State private var generator: BotAvatarGeneratorModel?
    @State private var asksToDiscard = false
    #if os(iOS)
    @State private var isChoosingPhoto = false
    #endif

    /// Host limits (MobileBotProfileSheet.tsx maxLength).
    static let nameLimit = 64
    static let purposeLimit = 4_000
    static let instructionsLimit = 16_384

    private var copy: GoatBotParityCopy { GoatBotParityCopy(GoatL10n.effectiveTypographyLocale(environmentLocale: locale)) }

    private func field<Value>(_ key: WritableKeyPath<GoatBotMemberProfile, Value>) -> Binding<Value> {
        Binding(get: { editor.profile[keyPath: key] }, set: { value in viewModel.editMember { $0[keyPath: key] = value } })
    }

    private func text(_ key: WritableKeyPath<GoatBotMemberProfile, String>, limit: Int) -> Binding<String> {
        Binding(get: { editor.profile[keyPath: key] }, set: { value in viewModel.editMember { $0[keyPath: key] = String(value.prefix(limit)) } })
    }

    private var colorChoice: Binding<String> {
        let saved = editor.source.profile.color
        return Binding(
            get: { SettingsBotColorOption.selection(editor.profile.color) },
            set: { value in viewModel.editMember { $0.color = SettingsBotColorOption.picked(value, saved: saved) } }
        )
    }

    private var hasChanges: Bool { editor.profile != editor.source.profile }

    var body: some View {
        NavigationStack {
            Form {
                Section {
                    TextField(copy.name, text: text(\.name, limit: Self.nameLimit))
                    if let error = editor.error {
                        Text(error).font(.footnote).foregroundStyle(palette.danger.color)
                    }
                } header: {
                    Text(copy.name)
                } footer: {
                    Text(copy.editFootnote)
                }
                avatar
                Section(copy.purpose) {
                    TextField(copy.purpose, text: text(\.purpose, limit: Self.purposeLimit), axis: .vertical)
                }
                Section(copy.instructions) {
                    TextField(copy.instructions, text: text(\.instructions, limit: Self.instructionsLimit), axis: .vertical)
                }
                Section {
                    Picker(copy.runtimeMode, selection: field(\.runtimeMode)) {
                        ForEach(copy.runtimeModes, id: \.id) { mode in Text(mode.label).tag(mode.id) }
                    }
                    Toggle(copy.finalConfirm, isOn: field(\.finalConfirm))
                    if editor.source.canChooseMachine { machinePicker }
                } footer: {
                    Text(copy.finalConfirmDetail)
                }
                if editor.source.canSetFastReplies {
                    Section {
                        Toggle(BotL10n.fastReplies(copy.locale), isOn: field(\.fastReplies))
                    } footer: {
                        Text(BotL10n.fastRepliesDetail(copy.locale))
                    }
                }
            }
            .tint(palette.foreground.color)
            .disabled(editor.isSaving)
            .scrollContentBackground(.hidden)
            .background(palette.screen.color.ignoresSafeArea())
            .navigationTitle(copy.editBot)
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            #endif
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(copy.cancel) { if hasChanges { asksToDiscard = true } else { viewModel.closeMemberEditor() } }.disabled(editor.isSaving)
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button(editor.isSaving ? copy.saving : copy.save) { Task { await viewModel.saveMember() } }
                        .disabled(!editor.canSave)
                }
            }
        }
        .goatKeepsUnsavedText(hasChanges, isBusy: editor.isSaving, asksToDiscard: $asksToDiscard) { viewModel.closeMemberEditor() }
        .sheet(item: $generator) { generator in
            BotAvatarGeneratorSheet(model: generator).environment(\.goatPalette, palette)
        }
        #if os(iOS)
        .sheet(isPresented: $isChoosingPhoto) {
            SettingsBotPhotoPicker { data in
                Task { await viewModel.uploadMemberPhoto(data, unreadable: copy.photoFailed) }
            }
        }
        #endif
    }

    private var avatar: some View {
        let profile = editor.profile
        return Section(copy.avatar) {
            HStack {
                Spacer()
                BotFaceAvatarView(
                    face: BotFaceDescriptor(
                        shape: profile.shape, color: profile.color, isGoat: false, imageURL: profile.imagePath, imageCrop: profile.imageCrop
                    ),
                    botID: editor.id,
                    isMain: false,
                    machineID: editor.source.environmentID,
                    size: 80,
                    eyeColor: palette.groupedCard.color,
                    loadAvatar: viewModel.loadAvatar
                )
                .moving(.init(state: .idle, place: .sheet))
                .touchable()
                // The row cuts what leaves it, and the face jumps.
                .padding(.vertical, 12)
                Spacer()
            }
            if profile.imagePath == nil {
                Picker(copy.face, selection: field(\.shape)) {
                    ForEach(faces, id: \.self) { Text(BotL10n.faceShape($0, fallback: $0.capitalized, copy.locale)).tag($0) }
                }
                Picker(copy.color, selection: colorChoice) {
                    if SettingsBotColorOption.preset(for: profile.color) == nil {
                        Text(copy.customColor).tag(profile.color)
                    }
                    ForEach(SettingsBotColorOption.all, id: \.value) { Text(BotL10n.faceColor($0.name, copy.locale)).tag($0.value) }
                }
            } else {
                Picker(copy.crop, selection: field(\.imageCrop)) {
                    ForEach(copy.cropNames, id: \.id) { crop in Text(crop.label).tag(crop.id) }
                }
                Button(copy.useFace) { viewModel.editMember { $0.imagePath = nil } }
            }
            #if os(iOS)
            Button { isChoosingPhoto = true } label: {
                HStack {
                    Text(copy.choosePhoto)
                    if editor.isUploading {
                        Spacer()
                        ProgressView()
                    }
                }
            }
            .disabled(editor.isUploading)
            #endif
            if let client = viewModel.liveVoiceClient as? any GoatCoreClientProtocol {
                Button(BotL10n.generateWithAI(copy.locale)) { generator = makeGenerator(client) }
                    .disabled(editor.isUploading)
            }
        }
    }

    private func makeGenerator(_ client: any GoatCoreClientProtocol) -> BotAvatarGeneratorModel {
        BotAvatarGeneratorModel(
            service: BotLookService(client: client), machineID: editor.source.environmentID, botName: editor.profile.name
        ) { [id = editor.id] path in
            guard viewModel.parity.memberEditor?.id == id else { return }
            viewModel.editMember { $0.imagePath = path }
        }
    }

    /// The main bot's own face is not offered to a member. A shape saved by a newer app stays selectable.
    private var faces: [String] {
        let offered = SettingsBotAvatarOptions.faces.filter { $0 != "goat" }
        return offered.contains(editor.profile.shape) ? offered : [editor.profile.shape] + offered
    }

    private var machinePicker: some View {
        let machines = editor.source.machines
        return Picker(copy.workMachine, selection: field(\.workMachineID)) {
            Text(copy.defaultMachine).tag(String?.none)
            if let chosen = editor.profile.workMachineID, !machines.contains(where: { $0.id == chosen }) {
                Text(chosen).tag(Optional(chosen))
            }
            ForEach(machines) { machine in
                Text(copy.choice(machine)).tag(Optional(machine.id))
            }
        }
    }
}
