import { useSafeGT } from "../../i18n/safeGT";
import { tryOpenExternalUrl } from "../../lib/openExternalUrl";
import { ClaudeAccountControls } from "./ClaudeAccountControls";
import { AddClaudeAccount } from "./AddClaudeAccount";
import {
  resolveProviderInstanceDisplayName,
  supportsProviderHome,
} from "@goat2/client-runtime/state/provider-instance-display";
import {
  CodexHomeRouteStatus,
  includesProviderAccount,
  routesThroughHome,
  signsInHere,
} from "./CodexHomeRouteStatus";
import * as Dialog from "../../components/ui/Dialog";
import {
  isAtomCommandInterrupted,
  squashAtomCommandFailure,
  type AtomCommandResult,
} from "@goat2/client-runtime/state/runtime";
import {
  AuthProvidersManageScope,
  type ProviderAuthResponse,
  type ServerProvider,
} from "@goat2/contracts";
import { useAtomValue } from "@effect/atom-react";
import { type StaticScreenProps } from "@react-navigation/native";
import { useRef, useState, type ReactNode } from "react";
import { Pressable, ScrollView, TextInput, View, type ScrollViewInstance } from "react-native";
import { useSafeAreaInsets } from "react-native-safe-area-context";

import { AppText as Text } from "../../components/ui/AppText";
import { ScreenScrollView } from "../../components/ui/ScreenScrollView";
import { environmentPresentations } from "../../state/presentation";
import { useEnvironmentQuery } from "../../state/query";
import { serverEnvironment } from "../../state/server";
import { useEnvironmentsWithScope } from "../../state/session";
import { useAtomCommand } from "../../state/use-atom-command";
import { SettingsActionRow } from "./components/SettingsActionRow";
import {
  AndroidSettingsEnvironmentFilter,
  SettingsEnvironmentFilterHeader,
} from "./components/SettingsEnvironmentFilterHeader";
import { SettingsScreen } from "./components/SettingsScreen";
import { SettingsSection } from "./components/SettingsSection";
import { SettingsEmptySection } from "./components/SettingsStates";
import { formatSettingsError } from "./components/settingsErrorCopy";
import {
  orderEnvironmentsForProviderSetup,
  providerSetupLabel,
  providerSetupPrompt,
  selectProviderAccounts,
  type ProviderAccountsRouteParams,
} from "./provider-accounts-selection";
import { useSettingsEnvironmentFilter, type SettingsTarget } from "./settings-environment-filter";

export function SettingsProviderAccountsRouteScreen({
  route,
}: StaticScreenProps<ProviderAccountsRouteParams | undefined>) {
  const gt = useSafeGT();
  const selection = route.params;
  const { availableTargets, selectedTargets } = useSettingsEnvironmentFilter();
  const providersByEnvironment = useAtomValue(environmentPresentations.providersByEnvironmentAtom);
  const insets = useSafeAreaInsets();
  const scrollRef = useRef<ScrollViewInstance>(null);
  const scrolled = useRef<string | null>(null);
  // The handoff's environment shows even when the filter hides it, without changing the filter.
  const requestedTarget = availableTargets.find(
    (target) => target.environmentId === selection?.environmentId,
  );
  const orderedTargets = orderEnvironmentsForProviderSetup(
    requestedTarget === undefined || selectedTargets.includes(requestedTarget)
      ? selectedTargets
      : [requestedTarget, ...selectedTargets],
    selection?.environmentId,
  );
  const permittedEnvironments = useEnvironmentsWithScope(orderedTargets, AuthProvidersManageScope);
  const environmentMissing =
    selection?.environmentId !== undefined &&
    !availableTargets.some((target) => target.environmentId === selection.environmentId);
  return (
    <>
      <SettingsEnvironmentFilterHeader />
      <SettingsScreen title={gt("Provider accounts")} trailing={<AndroidSettingsEnvironmentFilter />}>
        <ScreenScrollView
          ref={scrollRef}
          className="flex-1"
          contentInsetAdjustmentBehavior="automatic"
          contentContainerClassName="gap-6 px-5 pt-4"
          contentContainerStyle={{ paddingBottom: Math.max(insets.bottom, 18) + 18 }}
        >
          {environmentMissing ? (
            <SettingsEmptySection
              icon="desktopcomputer"
              title={gt("Machine not connected")}
              detail={gt("Connect this environment to finish provider setup.")}
            />
          ) : null}
          {orderedTargets.length === 0 ? (
            <SettingsEmptySection
              icon="desktopcomputer"
              title={gt("No connected environment")}
              detail={gt("Select a connected environment.")}
            />
          ) : (
            orderedTargets.map((environment) => {
              const applies = selection?.environmentId === environment.environmentId;
              const providers = providersByEnvironment.get(environment.environmentId) ?? [];
              const { accounts, highlighted } = selectProviderAccounts(
                providers,
                applies ? selection : undefined,
                includesProviderAccount,
              );
              const prompt = applies
                ? providerSetupPrompt(
                    {
                      foundLabel: highlighted
                        ? resolveProviderInstanceDisplayName(highlighted)
                        : null,
                      requestedLabel: providerSetupLabel(selection),
                    },
                    gt,
                  )
                : null;
              return (
                <View
                  key={environment.environmentId}
                  onLayout={(event) => {
                    if (!applies || !selection) return;
                    const token = [
                      selection.environmentId,
                      selection.instanceId,
                      selection.driver,
                    ].join(":");
                    if (scrolled.current === token) return;
                    scrolled.current = token;
                    scrollRef.current?.scrollTo({
                      y: event.nativeEvent.layout.y,
                      animated: false,
                    });
                  }}
                >
                  <SettingsSection title={environment.label}>
                    {!permittedEnvironments.has(environment.environmentId) ? (
                      <View className="gap-1 p-4">
                        <Text className="text-base text-foreground">{gt("Limited permissions")}</Text>
                        <Text className="text-sm text-foreground-muted">
                          {gt(
                            "This session can view {label}'s providers but can't change their settings.",
                            { label: environment.label },
                          )}
                        </Text>
                      </View>
                    ) : (
                      <>
                        {prompt ? (
                          <Text
                            className={
                              accounts.length === 0
                                ? "p-4 text-sm text-foreground-muted"
                                : "px-4 pt-4 text-sm text-foreground-muted"
                            }
                          >
                            {prompt}
                          </Text>
                        ) : null}
                        {accounts.map((provider) => (
                          <ProviderAccountFrame
                            key={provider.instanceId}
                            highlighted={highlighted?.instanceId === provider.instanceId}
                          >
                            {routesThroughHome(provider) || !signsInHere(provider) ? null : (
                              <ProviderAccount environment={environment} provider={provider} />
                            )}
                            {provider.driver === "claudeAgent" ? (
                              <ClaudeAccountControls
                                environment={environment}
                                provider={provider}
                              />
                            ) : null}
                            {supportsProviderHome(provider.driver) ? (
                              <CodexHomeRouteStatus
                                environment={environment}
                                provider={provider}
                                titled={routesThroughHome(provider) || !signsInHere(provider)}
                              />
                            ) : null}
                          </ProviderAccountFrame>
                        ))}
                        <AddClaudeAccount environment={environment} />
                        {accounts.length === 0 && !prompt ? (
                          <Text className="p-4 text-foreground-muted">
                            {gt("Other providers can be configured in web or desktop Settings.")}
                          </Text>
                        ) : null}
                      </>
                    )}
                  </SettingsSection>
                </View>
              );
            })
          )}
        </ScreenScrollView>
      </SettingsScreen>
    </>
  );
}

function ProviderAccountFrame(props: {
  readonly highlighted: boolean;
  readonly children: ReactNode;
}) {
  const gt = useSafeGT();
  return (
    <View
      accessibilityLabel={props.highlighted ? gt("Requested provider setup") : undefined}
      accessibilityState={props.highlighted ? { selected: true } : undefined}
      className={props.highlighted ? "bg-primary/10" : undefined}
    >
      {props.children}
    </View>
  );
}

function ProviderAccount({
  environment,
  provider,
}: {
  readonly environment: SettingsTarget;
  readonly provider: ServerProvider;
}) {
  const gt = useSafeGT();
  const environmentId = environment.environmentId;
  const instanceId = provider.instanceId;
  const target = { environmentId, input: { instanceId } };
  const auth = useEnvironmentQuery(serverEnvironment.providerAuthState(target));
  const options = { reportFailure: false, reportDefect: false };
  const start = useAtomCommand(serverEnvironment.startProviderAuth, options);
  const respond = useAtomCommand(serverEnvironment.respondProviderAuth, options);
  const complete = useAtomCommand(serverEnvironment.completeProviderAuth, options);
  const cancel = useAtomCommand(serverEnvironment.cancelProviderAuth, options);
  const logout = useAtomCommand(serverEnvironment.logoutProviderAuth, options);
  const removeMethod = useAtomCommand(serverEnvironment.removeProviderAuthMethod, options);
  const canRemoveMethod = useAtomValue(
    serverEnvironment.removeProviderAuthMethod.permissionAtom(environmentId),
  );
  const [pending, setPending] = useState(false);
  const [choosingMethod, setChoosingMethod] = useState(false);
  const pendingRef = useRef(false);
  const [error, setError] = useState<string | null>(null);
  const [draft, setDraft] = useState({ id: "", values: {} as Record<string, string> });
  const state = auth.data;
  const interaction = state?.interaction;
  const draftId = `${state?.flowId ?? ""}:${interaction?.id ?? ""}`;
  const values = draft.id === draftId ? draft.values : {};
  const active =
    state?.phase === "starting" || state?.phase === "waiting" || state?.phase === "verifying";
  const signedIn =
    provider.auth.status === "authenticated" ||
    (provider.auth.status === "unknown" && state?.phase === "succeeded");
  const usesCredentials =
    provider.driver === "antigravity" &&
    (provider.auth.type === "gemini-api-key" || provider.auth.type === "agent-platform");
  const isDiscovering =
    provider.driver === "acpRegistry" &&
    !active &&
    !signedIn &&
    !auth.error &&
    state?.methods === undefined;
  const needsExternalSetup =
    !active &&
    !signedIn &&
    (provider.setup?.canAuthenticate === false ||
      (provider.driver === "acpRegistry" && state?.methods?.length === 0));
  const url =
    interaction?.type === "browser" || interaction?.type === "deviceCode"
      ? interaction.url
      : state?.authorizationUrl;
  const disabled = pending || auth.error !== null || isDiscovering;
  async function run(command: () => Promise<AtomCommandResult<unknown, unknown>>) {
    if (pendingRef.current) return false;
    pendingRef.current = true;
    setPending(true);
    setError(null);
    const result = await command();
    pendingRef.current = false;
    setPending(false);
    if (result._tag === "Success") return true;
    if (!isAtomCommandInterrupted(result)) {
      const failure = squashAtomCommandFailure(result);
      setError(formatSettingsError(failure, gt("Could not update provider sign-in.")));
    }
    return false;
  }
  function send(response: ProviderAuthResponse) {
    if (!state?.flowId || !interaction) return Promise.resolve(false);
    return run(() =>
      respond({
        environmentId,
        input: { instanceId, flowId: state.flowId!, interactionId: interaction.id, response },
      }),
    );
  }
  function field(name: string, label: string, secret: boolean) {
    return (
      <TextInput
        accessibilityLabel={label}
        className="rounded-lg border border-border-subtle px-3 py-2 text-base text-foreground"
        placeholderTextColorClassName="accent-foreground-muted"
        placeholder={label}
        secureTextEntry={secret}
        autoCapitalize="none"
        autoCorrect={false}
        editable={!disabled}
        maxLength={secret && interaction?.type === "terminal" ? 4_095 : 16_384}
        value={values[name] ?? ""}
        onChangeText={(value) => setDraft({ id: draftId, values: { ...values, [name]: value } })}
      />
    );
  }
  const removableMethods = (state?.methods ?? []).filter((method) => method.canRemove);
  function removeIncomplete(methodId: string) {
    if (active || !canRemoveMethod) return;
    if (!removableMethods.some((method) => method.id === methodId)) return;
    void run(() => removeMethod({ environmentId, input: { instanceId, methodId } }));
  }
  function chooseMethod() {
    const methods = state?.methods ?? [];
    if (methods.length <= 1) {
      void run(() => start(target));
      return;
    }
    setChoosingMethod(true);
  }
  return (
    <View className="border-b border-border-subtle">
      <View className="gap-2 p-4">
        <Text className="text-lg font-semibold text-foreground">
          {provider.displayName ?? provider.driver}
        </Text>
        <Text accessibilityLiveRegion="polite" className="text-sm text-foreground-muted">
          {active || state?.phase === "failed" || state?.phase === "cancelled"
            ? state.message
            : signedIn
              ? gt("Signed in.")
              : isDiscovering
                ? gt("Discovering sign-in methods…")
                : needsExternalSetup
                  ? gt("No in-app sign-in advertised. Follow the provider's docs to finish setup.")
                  : gt("Connect this provider.")}
        </Text>
        {signedIn && !active && provider.auth.email?.trim() ? (
          <ProviderAccountEmail key={provider.auth.email} email={provider.auth.email} />
        ) : null}
        {interaction?.type === "deviceCode" ? (
          <Text selectable className="text-foreground">
            {gt("Enter code {code} on the sign-in page.", { code: interaction.userCode })}
          </Text>
        ) : null}
        {interaction?.type === "terminal" ? (
          <>
            <ScrollView className="max-h-64" nestedScrollEnabled>
              <Text selectable className="font-mono text-sm text-foreground">
                {interaction.output.replace(/\x1b\[[0-?]*[ -/]*[@-~]/g, "")}
              </Text>
            </ScrollView>
            {active ? field("input", gt("Terminal response"), true) : null}
            {active ? (
              <SettingsActionRow
                icon="arrow.up"
                label={gt("Send response")}
                disabled={disabled}
                onPress={() => {
                  void send({ type: "terminal", data: `${values.input ?? ""}\r` }).then((sent) => {
                    if (sent) setDraft({ id: "", values: {} });
                  });
                }}
              />
            ) : null}
          </>
        ) : null}
        {interaction?.type === "credentials" ? (
          <>
            {interaction.fields.map((entry) => (
              <View key={entry.name}>{field(entry.name, entry.label, entry.secret)}</View>
            ))}
            <SettingsActionRow
              icon="person.crop.circle"
              label={gt("Connect")}
              disabled={disabled}
              onPress={() => {
                void send({ type: "credentials", values }).then((sent) => {
                  if (sent) setDraft({ id: "", values: {} });
                });
              }}
            />
          </>
        ) : null}
        {url && (interaction?.type === "browser" ? interaction.acceptsCallback : !interaction) ? (
          <>
            {field("callback", gt("Final localhost URL"), false)}
            <SettingsActionRow
              icon="arrow.right"
              label={gt("Continue")}
              disabled={disabled || !values.callback?.trim()}
              onPress={() => {
                if (!state?.flowId) return;
                void run(() =>
                  complete({
                    environmentId,
                    input: { instanceId, flowId: state.flowId!, callbackUrl: values.callback! },
                  }),
                ).then((sent) => {
                  if (sent) setDraft({ id: "", values: {} });
                });
              }}
            />
          </>
        ) : null}
        {error || auth.error ? (
          <Text accessibilityRole="alert" className="text-danger-foreground">
            {error ?? formatSettingsError(auth.error, gt("Could not check provider sign-in."))}
          </Text>
        ) : null}
      </View>
      {choosingMethod && !active ? (
        <View>
          {state?.methods?.map((method) => (
            <SettingsActionRow
              key={method.id}
              icon="person.crop.circle"
              label={method.name}
              disabled={disabled}
              onPress={() => {
                setChoosingMethod(false);
                void run(() =>
                  start({ environmentId, input: { instanceId, methodId: method.id } }),
                );
              }}
            />
          ))}
          <SettingsActionRow icon="xmark" label={gt("Cancel")} onPress={() => setChoosingMethod(false)} />
        </View>
      ) : null}
      {url ? (
        <SettingsActionRow
          icon="globe"
          label={gt("Open sign-in page")}
          disabled={disabled}
          onPress={() => {
            void (async () => {
              if (
                interaction?.type === "browser" &&
                interaction.requiresConsent &&
                !(await send({ type: "browser", action: "accept" }))
              )
                return;
              if (!(await tryOpenExternalUrl(url, "provider-auth")))
                setError(gt("Could not open the sign-in page."));
            })().catch(() => setError(gt("Could not open the sign-in page.")));
          }}
        />
      ) : null}
      {needsExternalSetup && provider.setup?.documentationUrl ? (
        <SettingsActionRow
          icon="globe"
          label={gt("Open docs")}
          onPress={() => {
            void tryOpenExternalUrl(provider.setup!.documentationUrl!).then((opened) => {
              if (!opened) setError(gt("Could not open the provider docs."));
            });
          }}
        />
      ) : active && state?.flowId ? (
        <SettingsActionRow
          icon="xmark"
          label={gt("Cancel sign-in")}
          disabled={disabled}
          onPress={() => {
            void run(() => cancel({ environmentId, input: { instanceId, flowId: state.flowId! } }));
          }}
        />
      ) : !active && !needsExternalSetup && provider.setup?.canAuthenticate !== false ? (
        <SettingsActionRow
          icon="person.crop.circle"
          label={signedIn ? gt("Change account") : usesCredentials ? gt("Connect") : gt("Sign in")}
          disabled={disabled || !provider.enabled || !provider.installed || state === null}
          loading={pending}
          onPress={chooseMethod}
        />
      ) : null}
      {!active && signedIn && (provider.auth.canLogout ?? provider.setup?.canAuthenticate) ? (
        <SettingsActionRow
          icon="person.crop.circle"
          label={gt("Sign out")}
          tone="danger"
          disabled={disabled || state === null}
          onPress={() =>
            Dialog.alert(
              gt("Sign out?"),
              gt("Running threads sharing this sign-in on {label} will stop. Thread history is kept.", {
                label: environment.label,
              }),
              [
                { text: gt("Cancel"), style: "cancel" },
                {
                  text: gt("Sign out"),
                  style: "destructive",
                  onPress: () => {
                    void run(() => logout(target));
                  },
                },
              ],
            )
          }
        />
      ) : null}
      {!active && removableMethods.length > 0 ? (
        <View>
          {removableMethods.map((method) => (
            <SettingsActionRow
              key={method.id}
              icon="xmark"
              label={gt("Remove incomplete connection · {name}", { name: method.name })}
              tone="danger"
              disabled={disabled || !canRemoveMethod}
              onPress={() => removeIncomplete(method.id)}
            />
          ))}
        </View>
      ) : null}
    </View>
  );
}

function ProviderAccountEmail({ email }: { readonly email: string }) {
  const gt = useSafeGT();
  const [revealed, setRevealed] = useState(false);
  return (
    <Pressable
      accessibilityRole="button"
      accessibilityLabel={revealed ? gt("Hide account email") : gt("Reveal account email")}
      onPress={() => setRevealed((value) => !value)}
      className="min-h-[44px] justify-center"
    >
      <Text className="text-sm text-foreground-muted">{revealed ? email : "••••••@••••••"}</Text>
    </Pressable>
  );
}
