import { useAtomValue } from "@effect/atom-react";
import {
  SECRET_REQUEST_DEFAULT_PLACEHOLDER,
  secretRequestAnswerInput,
  secretRequestDisplay,
  secretRequestFailureMessage,
  secretRequestPrivacyNote,
  secretRequestProviders,
  type SecretRequestItem,
} from "@goat2/client-runtime/secret-request";
import {
  isAtomCommandInterrupted,
  squashAtomCommandFailure,
} from "@goat2/client-runtime/state/runtime";
import {
  AuthProvidersManageScope,
  type EnvironmentId,
  type OrchestrationV2ProjectedTurnItem,
} from "@goat2/contracts";
import { useRef, useState } from "react";
import { Pressable, View, type ColorValue } from "react-native";

import { SymbolView, type AppSymbolName } from "../../components/ui/AppSymbol";
import { AppText as Text, AppTextInput as TextInput } from "../../components/ui/AppText";
import { SecretTextInput } from "../../components/ui/SecretTextInput";
import { serverEnvironment } from "../../state/server";
import { useEnvironmentScope } from "../../state/session";
import { useAtomCommand } from "../../state/use-atom-command";
import { Button } from "../../components/ui/Button";

const LOCK_SYMBOL: AppSymbolName = { ios: "lock", android: "lock" };
const PRIVATE_SYMBOL: AppSymbolName = { ios: "checkmark.shield", android: "lock" };
const EMPTY_CARD = { number: "", expiryMonth: "", expiryYear: "", cvc: "", name: "" };
const CARD_FIELDS = [
  ["number", "Card number"],
  ["expiryMonth", "Expiry month"],
  ["expiryYear", "Expiry year"],
  ["cvc", "CVC"],
  ["name", "Name on card"],
] as const;

export function SecretRequestCard(props: {
  readonly environmentId: EnvironmentId;
  readonly projectedItem: Pick<OrchestrationV2ProjectedTurnItem, "item" | "visibility">;
  readonly iconColor?: ColorValue;
}) {
  const { item, visibility } = props.projectedItem;
  if (item.type !== "secret_request") return null;
  const display = secretRequestDisplay(item, visibility);
  if (display.kind === "pending") {
    return (
      <PendingSecretRequestForm
        environmentId={props.environmentId}
        item={item}
        iconColor={props.iconColor}
      />
    );
  }
  const icon: AppSymbolName =
    display.kind === "pending-elsewhere"
      ? LOCK_SYMBOL
      : display.outcome === "saved"
        ? "checkmark"
        : "minus";
  return (
    <View className="mb-3 min-h-9 flex-row items-center gap-2 px-1">
      <SymbolView
        name={icon}
        size={13}
        {...(props.iconColor !== undefined
          ? { tintColor: props.iconColor }
          : { tintColorClassName: "accent-icon-muted" })}
        type="monochrome"
      />
      <Text className="flex-1 font-sans text-sm text-foreground-muted" numberOfLines={2}>
        {item.label} · {display.label}
      </Text>
    </View>
  );
}

function PendingSecretRequestForm(props: {
  readonly environmentId: EnvironmentId;
  readonly item: SecretRequestItem;
  readonly iconColor?: ColorValue;
}) {
  const { item } = props;
  const canAnswer = useAtomValue(
    serverEnvironment.answerSecretRequest.permissionAtom(props.environmentId),
  );
  const open = useAtomCommand(serverEnvironment.openHandoff, {
    label: "open secret handoff",
    reportFailure: false,
    reportDefect: false,
  });
  const opened = useRef(false);
  const markOpened = () => {
    if (!opened.current && item.handoff?.state === "pending" && canAnswer) {
      opened.current = true;
      void open({
        environmentId: props.environmentId,
        input: { threadId: item.threadId, handoffId: item.id },
      });
    }
  };
  const answer = useAtomCommand(serverEnvironment.answerSecretRequest, {
    label: "answer secret request",
    // The failure cause holds the request; keep it out of the console.
    reportFailure: false,
    reportDefect: false,
  });
  const settings = useAtomValue(serverEnvironment.settingsValueAtom(props.environmentId));
  const config = useAtomValue(serverEnvironment.configValueAtom(props.environmentId));
  const canManageProviders = useEnvironmentScope(props.environmentId, AuthProvidersManageScope);
  const providers =
    config?.secretRequestReferences && canManageProviders
      ? secretRequestProviders(settings?.secretProviders)
      : [];
  const [providerId, setProviderId] = useState("");
  const selectedProvider = providers.find((provider) => provider.id === providerId);
  const [secret, setSecret] = useState("");
  const [username, setUsername] = useState("");
  const [setupKey, setSetupKey] = useState("");
  const [cardValues, setCardValues] = useState(EMPTY_CARD);
  const login = item.requestKind === "login";
  const card = item.requestKind === "card";
  const cardReply = { type: "save_card" as const, ...cardValues };
  const [submitting, setSubmitting] = useState(false);
  const [error, setError] = useState<string | null>(null);
  // Submit then a tap can both run before a re-render; this guard is synchronous.
  const inFlight = useRef(false);

  const send = async (reply: Parameters<typeof secretRequestAnswerInput>[1]) => {
    const input = secretRequestAnswerInput(item, reply);
    if (input === null || inFlight.current) return;
    inFlight.current = true;
    setSubmitting(true);
    setError(null);
    const result = await answer({ environmentId: props.environmentId, input }).finally(() => {
      inFlight.current = false;
      setSubmitting(false);
    });
    if (result._tag === "Success") {
      setSecret("");
      setUsername("");
      setSetupKey("");
      setCardValues(EMPTY_CARD);
      return;
    }
    if (!isAtomCommandInterrupted(result)) {
      setError(secretRequestFailureMessage(squashAtomCommandFailure(result)));
    }
  };

  return (
    <View className="mb-3 gap-3 rounded-[20px] border border-border bg-card-alt p-4">
      <View className="gap-1">
        <Text className="font-goat-bold text-base text-foreground">{item.label}</Text>
        {item.reason.trim() ? (
          <Text className="font-sans text-sm leading-5 text-foreground-muted" selectable>
            {item.reason}
          </Text>
        ) : null}
      </View>
      {!login && !card && providers.length > 0 ? (
        <View accessibilityLabel="Secret source">
          {[{ id: "", label: "Enter value" }, ...providers].map((provider) => (
            <Pressable
              key={provider.id}
              accessibilityRole="radio"
              accessibilityState={{
                checked: providerId === provider.id,
                disabled: !canAnswer || submitting,
              }}
              disabled={!canAnswer || submitting}
              onPress={() => {
                setProviderId(provider.id);
                setSecret("");
              }}
            >
              <Text>{provider.label}</Text>
            </Pressable>
          ))}
        </View>
      ) : null}
      {login ? (
        <TextInput
          accessibilityLabel="Username"
          placeholder="Username"
          value={username}
          onChangeText={setUsername}
          editable={canAnswer && !submitting}
          onFocus={markOpened}
          autoCorrect={false}
          autoCapitalize="none"
          autoComplete="off"
          textContentType="none"
          importantForAutofill="no"
          spellCheck={false}
        />
      ) : null}
      {card ? (
        CARD_FIELDS.map(([key, label]) => (
          <TextInput
            key={key}
            accessibilityLabel={label}
            placeholder={label}
            value={cardValues[key]}
            onChangeText={(value) => setCardValues((previous) => ({ ...previous, [key]: value }))}
            editable={canAnswer && !submitting}
            onFocus={markOpened}
            secureTextEntry={key === "cvc"}
            contextMenuHidden={key === "cvc" || key === "number"}
            selectTextOnFocus={false}
            accessibilityValue={
              key === "cvc" || key === "number" ? { text: "Hidden" } : undefined
            }
            autoCorrect={false}
            autoCapitalize="none"
            autoComplete="off"
            textContentType="none"
            importantForAutofill="no"
            spellCheck={false}
          />
        ))
      ) : (
        <SecretTextInput
          accessibilityLabel={login ? "Password" : item.label}
          placeholder={
            login
              ? "Password"
              : selectedProvider
                ? "op://vault/item/field"
                : (item.placeholder ?? SECRET_REQUEST_DEFAULT_PLACEHOLDER)
          }
          value={secret}
          onChangeText={setSecret}
          editable={canAnswer && !submitting}
          onFocus={markOpened}
          onSubmitEditing={(value) =>
            void send(
              login
                ? {
                    type: "save_login",
                    username,
                    password: value,
                    authenticatorSetupKey: setupKey,
                  }
                : selectedProvider
                  ? {
                      type: "reference",
                      reference: { provider: selectedProvider.id, reference: value },
                    }
                  : { type: "save", secret: value },
            )
          }
        />
      )}
      {login ? (
        <TextInput
          accessibilityLabel="Authenticator setup key"
          placeholder="Authenticator setup key (optional)"
          value={setupKey}
          onChangeText={setSetupKey}
          editable={canAnswer && !submitting}
          onFocus={markOpened}
          secureTextEntry
          contextMenuHidden
          selectTextOnFocus={false}
          accessibilityValue={{ text: "Hidden" }}
          autoCorrect={false}
          autoCapitalize="none"
          autoComplete="off"
          textContentType="none"
          importantForAutofill="no"
          spellCheck={false}
        />
      ) : null}
      {error !== null ? (
        <Text
          accessibilityRole="alert"
          accessibilityLiveRegion="polite"
          className="font-sans text-sm text-danger-foreground"
        >
          {error}
        </Text>
      ) : null}
      <Button
        label="Save securely"
        tone="primary"
        fullWidth
        disabled={
          !canAnswer ||
          submitting ||
          (card
            ? secretRequestAnswerInput(item, cardReply) === null
            : selectedProvider
              ? secretRequestAnswerInput(item, {
                  type: "reference",
                  reference: { provider: selectedProvider.id, reference: secret },
                }) === null
              : secret.trim().length === 0) ||
          (login && username.trim().length === 0)
        }
        onPress={() =>
          void send(
            card
              ? cardReply
              : login
                ? {
                    type: "save_login",
                    username,
                    password: secret,
                    authenticatorSetupKey: setupKey,
                  }
                : selectedProvider
                  ? {
                      type: "reference",
                      reference: { provider: selectedProvider.id, reference: secret },
                    }
                  : { type: "save", secret },
          )
        }
      />
      <View className="flex-row items-center justify-between gap-2">
        <View className="flex-1 flex-row items-center gap-1.5">
          <SymbolView
            name={PRIVATE_SYMBOL}
            size={13}
            {...(props.iconColor !== undefined
              ? { tintColor: props.iconColor }
              : { tintColorClassName: "accent-icon-muted" })}
            type="monochrome"
          />
          <Text className="flex-1 font-sans text-xs text-foreground-muted">
            {secretRequestPrivacyNote(item)}
          </Text>
        </View>
        <Button
          label="Decline"
          tone="text"
          disabled={!canAnswer || submitting}
          onPress={() => void send({ type: "decline" })}
        />
      </View>
    </View>
  );
}
