import { useSafeGT } from "../../i18n/safeGT";
import { offerBotTemplateDraft } from "@goat2/client-runtime/goatBot";
import { useBotCreationMachine } from "./useBotCreationMachine";
import type { BotProfile, EnvironmentId } from "@goat2/contracts";
import { GOAT_BOT_TEMPLATES } from "@goat2/client/goat-bot-names";
import { useState } from "react";
import { Pressable, ScrollView, Text, TextInput, View } from "react-native";
import { AdaptiveSheetContainer } from "../../components/ui/AdaptiveSheetContainer";
import { uuidv4 } from "../../lib/uuid";
import { MobileSheetSafeArea } from "./MobileSheetSafeArea";

type Template = (typeof GOAT_BOT_TEMPLATES)[number];

export function MobileBotTemplateSheet(props: {
  canCreate: () => boolean;
  close: () => void;
  openBot: (bot: BotProfile) => void;
}) {
  const gt = useSafeGT();
  const [sentTo, setSentTo] = useState<EnvironmentId | null>(null);
  const { environmentId, manage, row } = useBotCreationMachine(sentTo);
  const allowed = environmentId !== null && manage.canCreate && manage.canUseTemplates;
  const [template, select] = useState<Template>();
  const [name, setName] = useState("");
  const [request, setRequest] = useState<string>();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string>();
  const [created, setCreated] = useState<BotProfile>();

  const open = (bot: BotProfile, text: string) => {
    if (!props.canCreate()) return;
    offerBotTemplateDraft(bot, text);
    props.close();
    props.openBot(bot);
  };

  const create = async () => {
    if (!allowed || !template || busy || !name.trim() || !props.canCreate()) return;
    const clientRequestId = request ?? uuidv4();
    setRequest(clientRequestId);
    setBusy(true);
    setError(undefined);
    setSentTo(environmentId);
    // Null inherits the main bot's model on this direct socket (createGoat2Bot).
    const result = await manage.createTemplate({
      clientRequestId,
      templateId: template.id,
      name: name.trim(),
      avatar: template.face,
      purpose: template.purpose,
      defaultModelSelection: null,
    });
    setBusy(false);
    if (typeof result === "string") {
      setError(result);
      return;
    }
    if (result.templateAutomationPending) {
      setCreated(result.bot);
      setError(gt("1 routine could not be added"));
      return;
    }
    open(result.bot, template.firstMessage);
  };

  return (
    <AdaptiveSheetContainer
      className="flex-1 bg-screen"
      visible
      statusBarTranslucent
      navigationBarTranslucent
      animationType="slide"
      presentationStyle="pageSheet"
      onRequestClose={() => {
        if (!busy) props.close();
      }}
    >
      <MobileSheetSafeArea>
        <ScrollView
          className="flex-1 bg-screen"
          keyboardShouldPersistTaps="handled"
          contentContainerClassName="gap-4 p-5 pt-6"
        >
          <Text className="text-xl font-semibold text-foreground">{gt("From a template")}</Text>
          {row}
          {template === undefined ? (
            GOAT_BOT_TEMPLATES.map((item) => (
              <Pressable
                key={item.id}
                accessibilityRole="button"
                className="min-h-[48px] justify-center rounded-2xl border border-border bg-grouped-card px-4 py-3 active:opacity-80"
                onPress={() => {
                  select(item);
                  setName(item.name);
                }}
              >
                <Text className="text-base font-medium text-foreground">
                  {item.face} {item.name}
                </Text>
                <Text className="text-foreground-muted">{item.purpose}</Text>
              </Pressable>
            ))
          ) : (
            <View className="gap-3">
              <Text className="text-lg font-medium text-foreground">
                {template.face} {template.name}
              </Text>
              <Text className="font-medium text-foreground">{gt("Name")}</Text>
              <TextInput
                accessibilityLabel={gt("Name")}
                className="min-h-[48px] rounded-xl border border-border bg-input px-3 py-2 text-foreground"
                value={name}
                onChangeText={setName}
                maxLength={64}
                editable={request === undefined}
              />
              <Text className="text-foreground">{template.purpose}</Text>
              <Text className="text-foreground">{template.instructions}</Text>
              <Text className="text-foreground">
                {gt("Paused · {title}", { title: template.automation.title })}
              </Text>
              <Text className="text-foreground-muted">{template.automation.prompt}</Text>
              <Text className="font-medium text-foreground">{gt("First message draft")}</Text>
              <Text className="text-foreground">{template.firstMessage}</Text>
              {error && (
                <Text accessibilityRole="alert" className="text-danger-foreground">
                  {error}
                </Text>
              )}
              <Pressable
                accessibilityRole="button"
                className="min-h-[48px] justify-center"
                disabled={!allowed || busy || !name.trim()}
                onPress={() => void create()}
              >
                <Text className="font-goat-semibold text-primary-text">
                  {busy ? gt("Creating…") : error ? gt("Retry") : gt("Create bot")}
                </Text>
              </Pressable>
              {created && (
                <Pressable
                  accessibilityRole="button"
                  className="min-h-[48px] justify-center"
                  disabled={busy}
                  onPress={() => open(created, template.firstMessage)}
                >
                  <Text className="font-goat-medium text-primary-text">{gt("Open bot")}</Text>
                </Pressable>
              )}
              {request === undefined && (
                <Pressable
                  accessibilityRole="button"
                  className="min-h-[48px] justify-center"
                  onPress={() => select(undefined)}
                >
                  <Text className="text-primary-text">{gt("Choose another template")}</Text>
                </Pressable>
              )}
            </View>
          )}
          <Pressable
            accessibilityRole="button"
            className="min-h-[48px] justify-center"
            disabled={busy}
            onPress={props.close}
          >
            <Text className="text-primary-text">{gt("Cancel")}</Text>
          </Pressable>
        </ScrollView>
      </MobileSheetSafeArea>
    </AdaptiveSheetContainer>
  );
}
