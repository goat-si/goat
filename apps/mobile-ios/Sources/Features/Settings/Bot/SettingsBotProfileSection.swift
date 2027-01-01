import SwiftUI
#if os(iOS)
import UIKit
#endif

struct SettingsBotProfileHost: View {
    @State private var model: SettingsBotProfileModel
    init(makeModel: () -> SettingsBotProfileModel) { _model = State(initialValue: makeModel()) }
    var body: some View {
        Group {
            if model.snapshot == nil || model.profileVisible {
                SettingsBotProfileSection(model: model)
                if model.profileVisible {
                    SettingsBotMemorySection(model: model)
                    SettingsBotMembersSection(model: model)
                }
            }
        }.task { await model.refresh() }
    }
}

// RN: SettingsGoatBotRouteScreen.tsx:369-410; MobileBotProfile.tsx.
struct SettingsBotProfileSection: View {
    @Bindable var model: SettingsBotProfileModel
    @Environment(\.locale) private var locale
    private var copyLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }
    @State private var editing = false
    @State private var isSaving = false
    @State private var asksToDiscard = false
    @State private var name = ""
    @State private var editBaseline: SettingsBotProfile?
    @State private var avatarPath: String?
    @State private var color: String?
    @State private var originalColor: String?
    @State private var purpose = ""
    @State private var runtimeMode = "full-access"
    @State private var finalConfirm = false
    @State private var instructions = ""
    @State private var avatar = "goat"
    @State private var originalAvatar = "goat"
    @State private var crop = "circle"
    @State private var clearAvatarImage = false
    #if os(iOS)
    @State private var choosingPhoto = false
    #endif
    /// Nil when nothing changed.
    private func update(from original: SettingsBotProfile, supportsInstructions: Bool) -> SettingsBotProfileUpdate? {
        let cleanName = name.trimmingCharacters(in: .whitespacesAndNewlines)
        let cleanPurpose = purpose.trimmingCharacters(in: .whitespacesAndNewlines)
        let nameChanged = cleanName != original.name
        let purposeChanged = cleanPurpose != (original.purpose ?? "")
        let runtimeChanged = runtimeMode != (original.runtimeMode ?? "full-access")
        let confirmChanged = finalConfirm != (original.finalConfirm ?? false)
        let instructionsChanged = supportsInstructions && instructions != (original.instructions ?? "")
        let avatarChanged = avatar != originalAvatar
        let cropChanged = crop != (original.avatarCrop ?? "circle")
        let colorChanged = !SettingsBotColorOption.isSame(color, originalColor)
        let nextImage = avatarPath ?? (clearAvatarImage ? nil : original.avatarImageURL)
        let imageChanged = nextImage != original.avatarImageURL
        let changed = nameChanged || colorChanged || purposeChanged || runtimeChanged || confirmChanged || instructionsChanged || avatarChanged || cropChanged || imageChanged
        return !changed ? nil : .init(name: nameChanged ? cleanName : nil,
                avatarImageURL: nextImage, colorChanged: colorChanged, color: color,
                purpose: purposeChanged ? cleanPurpose : nil, runtimeMode: runtimeChanged ? runtimeMode : nil,
                finalConfirm: confirmChanged ? finalConfirm : nil, instructions: instructionsChanged ? instructions : nil,
                avatarImageChanged: imageChanged,
                avatar: avatarChanged ? avatar : nil, avatarCrop: cropChanged ? crop : nil)
    }

    var body: some View {
        Section(GoatL10n.sourceText("Profile", locale: copyLocale)) {
            if let snapshot = model.snapshot {
                if let main = snapshot.bots.first(where: { $0.isMain }) {
                    Button {
                        model.beginEditing()
                        editBaseline = main
                        name = main.name; avatarPath = nil; color = main.color; originalColor = main.color
                        purpose = main.purpose ?? ""; runtimeMode = main.runtimeMode ?? "full-access"
                        finalConfirm = main.finalConfirm ?? false; instructions = main.instructions ?? ""
                        avatar = main.avatar ?? "goat"; originalAvatar = main.avatar ?? "goat"
                        crop = main.avatarCrop ?? "circle"; clearAvatarImage = false
                        #if os(iOS)
                        choosingPhoto = false
                        #endif
                        editing = true
                    } label: {
                        HStack {
                            if let path = main.avatarImageURL {
                                SettingsBotAvatarPreview(model: model, path: path, size: 24, crop: main.avatarCrop ?? "circle")
                                Text(main.name)
                            } else {
                                SettingsBotFace(avatar: main.avatar ?? "goat", color: main.color, size: 24)
                                Text(main.name)
                            }
                            Spacer()
                            Text(SettingsBotProfileRow.value(snapshot: snapshot, loadFailed: false, locale: copyLocale))
                        }
                    }.disabled(!snapshot.connected || !snapshot.writable || model.busy)
                    .sheet(isPresented: $editing) {
                        let original = editBaseline ?? main
                        let hasChanges = update(from: original, supportsInstructions: snapshot.supportsInstructions) != nil
                        NavigationStack {
                            Form {
                                TextField(GoatL10n.sourceText("Name", locale: copyLocale), text: $name)
                                    .onChange(of: name) { _, value in if value.count > 64 { name = String(value.prefix(64)) } }
                                Text(GoatL10n.sourceText("Changes reach the bot when it starts its next conversation session.", locale: copyLocale)).font(.footnote)
                                Picker(GoatL10n.sourceText("Runtime mode", locale: copyLocale), selection: $runtimeMode) {
                                    Text(ComposerRuntimeMode.approvalRequired.label).tag("approval-required")
                                    Text(ComposerRuntimeMode.autoAcceptEdits.label).tag("auto-accept-edits")
                                    Text(ComposerRuntimeMode.auto.label).tag("auto")
                                    Text(ComposerRuntimeMode.fullAccess.label).tag("full-access")
                                }
                                Toggle(GoatL10n.sourceText("Final confirmation before external actions", locale: copyLocale), isOn: $finalConfirm)
                                Text(GoatL10n.sourceText("Off by default: follows through end-to-end. On: pauses once to ask before sending, posting, purchasing, deleting, or submitting.", locale: copyLocale)).font(.footnote)
                                TextField(GoatL10n.sourceText("Purpose", locale: copyLocale), text: $purpose, axis: .vertical)
                                    .onChange(of: purpose) { _, value in if value.count > 4000 { purpose = String(value.prefix(4000)) } }
                                if snapshot.supportsInstructions {
                                    TextField(GoatL10n.sourceText("Instructions", locale: copyLocale), text: $instructions, axis: .vertical)
                                        .onChange(of: instructions) { _, value in if value.count > 16_384 { instructions = String(value.prefix(16_384)) } }
                                }
                                Picker(GoatL10n.sourceText("Face", locale: copyLocale), selection: Binding(get: { avatar }, set: { value in
                                    avatar = value; clearAvatarImage = true; avatarPath = nil
                                })) {
                                    ForEach(SettingsBotAvatarOptions.faces, id: \.self) { face in Text(faceName(face)).tag(face) }
                                }
                                if let path = avatarPath ?? (clearAvatarImage ? nil : original.avatarImageURL) {
                                    SettingsBotAvatarPreview(model: model, path: path, size: 80, crop: crop)
                                } else {
                                    // The row cuts what leaves it, and the face jumps.
                                    SettingsBotFace(avatar: avatar, color: color, size: 80, isPreview: true).padding(.vertical, 12)
                                }
                                if (original.avatarImageURL != nil && !clearAvatarImage) || avatarPath != nil {
                                    Picker(GoatL10n.sourceText("Image crop", locale: copyLocale), selection: $crop) {
                                        Text(GoatL10n.sourceText("Circle", locale: copyLocale)).tag("circle"); Text(GoatL10n.sourceText("Rounded", locale: copyLocale)).tag("rounded"); Text(GoatL10n.sourceText("Square", locale: copyLocale)).tag("square")
                                    }
                                    Button(GoatL10n.sourceText("Use animated face", locale: copyLocale)) { clearAvatarImage = true; avatarPath = nil }
                                }
                                #if os(iOS)
                                if snapshot.supportsAvatarUpload {
                                    Button { choosingPhoto = true } label: {
                                        Label(avatarPath == nil ? GoatL10n.sourceText("Choose photo", locale: copyLocale) : GoatL10n.sourceText("Photo selected", locale: copyLocale), systemImage: "photo")
                                    }.disabled(model.busy)
                                }
                                #endif
                                SettingsBotAvatarGeneration(model: model, name: name, avatarPath: Binding(
                                    get: { avatarPath }, set: { value in avatarPath = value; if value != nil { clearAvatarImage = false } }
                                ))
                                if snapshot.supportsColor {
                                    Picker(GoatL10n.sourceText("Color", locale: copyLocale), selection: Binding(
                                        get: { color.map(SettingsBotColorOption.selection) }, set: { color = $0 }
                                    )) {
                                        Text(GoatL10n.sourceText("Neutral", locale: copyLocale)).tag(Optional<String>.none)
                                        if let color, SettingsBotColorOption.preset(for: color) == nil {
                                            Text(GoatL10n.sourceText("Custom", locale: copyLocale)).tag(Optional(color))
                                        }
                                        ForEach(SettingsBotColorOption.all, id: \.value) { option in
                                            Text(BotL10n.faceColor(option.name, copyLocale)).tag(Optional(option.value))
                                        }
                                    }.disabled(model.busy)
                                }
                                if let error = model.error { Text(SettingsBotSentence.text(error, locale: copyLocale)) }
                            }
                                #if os(iOS)
                                .sheet(isPresented: $choosingPhoto) {
                                    SettingsBotPhotoPicker { data in
                                        guard let data, !data.isEmpty else { model.photoReadFailed(); return }
                                        Task {
                                            if let path = await model.uploadAvatar(data: data, mimeType: "image/jpeg") {
                                                avatarPath = path; clearAvatarImage = false
                                            }
                                        }
                                    }
                                }
                                #endif
                                .navigationTitle(GoatL10n.sourceText("Edit profile", locale: copyLocale))
                                .modifier(AIDataConsentPrompt(scope: model.aiDataScope))
                                .toolbar {
                                    ToolbarItem(placement: .cancellationAction) { Button(GoatL10n.sourceText("Cancel", locale: copyLocale)) { if hasChanges { asksToDiscard = true } else { editing = false } }.disabled(isSaving) }
                                    ToolbarItem(placement: .confirmationAction) {
                                        Button(GoatL10n.sourceText("Save", locale: copyLocale)) {
                                            Task {
                                                isSaving = true
                                                defer { isSaving = false }
                                                if await model.submitProfile(botID: original.id, update: update(from: original, supportsInstructions: snapshot.supportsInstructions)) { editing = false }
                                            }
                                        }.disabled(name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || model.busy)
                                    }
                                }
                        }
                        .goatKeepsUnsavedText(hasChanges, isBusy: isSaving, asksToDiscard: $asksToDiscard) { editing = false }
                    }
                } else { unstartedRow(snapshot: snapshot, loadFailed: false) }
                if let purpose = snapshot.bots.first(where: { $0.isMain })?.purpose, !purpose.isEmpty { Text(purpose).font(.footnote) }
            } else {
                unstartedRow(snapshot: nil, loadFailed: model.error != nil)
            }
        }
    }

    /// English keeps the short names of this picker, such as "Tri".
    private func faceName(_ face: String) -> String {
        GoatSupportedLocale.resolve(from: copyLocale) == .en ? face.capitalized : BotL10n.faceShape(face, fallback: face.capitalized, copyLocale)
    }

    /// RN keeps the Profile row with no main bot, while loading and after a failed read: "GOAT Bot", disabled,
    /// with the reason as its value (SettingsGoatBotRouteScreen.tsx:369-390).
    private func unstartedRow(snapshot: SettingsBotProfileSnapshot?, loadFailed: Bool) -> some View {
        HStack {
            Label("GOAT Bot", systemImage: "person.crop.circle")
            Spacer()
            Text(SettingsBotProfileRow.value(snapshot: snapshot, loadFailed: loadFailed, locale: copyLocale))
        }
        .disabled(true)
    }
}
