import SwiftUI

/// Where the routine's runs go (RN ScheduledTaskThreadMode picker, web routines Bot field).
struct SettingsScheduledTaskDestinationSection: View {
    @Environment(\.goatPalette) private var palette
    @Bindable var model: SettingsScheduledTaskEditorModel

    var body: some View {
        Section {
            if !model.isEditing, !model.bots.isEmpty {
                Picker(SettingsScheduledTaskL10n.bot, selection: Binding(get: { model.draft.botThreadID }, set: { model.selectBot($0) })) {
                    Text(SettingsScheduledTaskL10n.noBot).tag(String?.none)
                    ForEach(model.bots) { bot in Text(bot.name).tag(String?.some(bot.threadID)) }
                }
            } else if let bot = model.bot {
                LabeledContent(SettingsScheduledTaskL10n.bot, value: bot.name)
            }

            Picker(SettingsScheduledTaskL10n.runsGoTo, selection: Binding(
                get: { model.draft.threadMode }, set: { model.selectThreadMode($0) }
            )) {
                ForEach(GoatScheduledTaskThreadMode.allCases, id: \.self) { mode in
                    // The saved mode stays listed, so the picker always shows a value.
                    if model.canSelect(mode) || mode == model.draft.threadMode {
                        Text(SettingsScheduledTaskL10n.name(mode)).tag(mode)
                    }
                }
            }

            if !model.isEditing, model.bot == nil, model.draft.threadMode == .sameConversation {
                Picker(SettingsScheduledTaskL10n.conversation, selection: $model.draft.conversationID) {
                    Text(SettingsScheduledTaskL10n.chooseConversation).tag(String?.none)
                    ForEach(model.projectConversations) { conversation in
                        Text(conversation.title).lineLimit(1).tag(String?.some(conversation.id))
                    }
                }
                #if os(iOS)
                .pickerStyle(.navigationLink)
                #endif
            }
        } footer: {
            VStack(alignment: .leading, spacing: 4) {
                Text(model.bot != nil && model.draft.threadMode == .sameConversation
                    ? SettingsScheduledTaskL10n.botDetail : SettingsScheduledTaskL10n.detail(model.draft.threadMode))
                if model.isEditing { Text(SettingsScheduledTaskL10n.changeOnComputer) }
            }
        }
        .disabled(model.isSaving)
    }
}
