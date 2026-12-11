import { useState } from "react";
import { Pressable, ScrollView, Switch, TextInput, View } from "react-native";
import type { MediaProviderStatus } from "@goat2/client";
import { AppText } from "../../components/ui/AppText";
import { Sheet } from "../../components/ui/Sheet";
import { useSafeGT } from "../../i18n/safeGT";
import type { MobileMediaStudioController } from "./useMobileMediaStudio";

export function MobileMediaProvidersSheet({
  controller,
  onClose,
}: {
  readonly controller: MobileMediaStudioController;
  readonly onClose: () => void;
}) {
  const gt = useSafeGT();
  const [draftKeys, setDraftKeys] = useState<Record<string, string>>({});
  const [busyProvider, setBusyProvider] = useState<string | null>(null);
  const [errorText, setErrorText] = useState<string | null>(null);

  const providers = controller.capabilities.data?.providers ?? [];
  const localProviders = providers.filter((p) => p.routeKind === "byos_cli" || p.routeKind === "opencodex");
  const byokProviders = providers.filter((p) => p.routeKind === "byok");

  async function onToggle(p: MediaProviderStatus) {
    setBusyProvider(p.provider);
    setErrorText(null);
    try {
      await controller.toggleProvider(p.provider, !p.enabled);
    } catch (err) {
      setErrorText(err instanceof Error ? err.message : gt("Could not update provider"));
    } finally {
      setBusyProvider(null);
    }
  }

  async function onSaveKey(provider: string) {
    const raw = (draftKeys[provider] ?? "").trim();
    if (!raw) return;
    setBusyProvider(provider);
    setErrorText(null);
    try {
      await controller.saveProviderKey(provider, raw);
      setDraftKeys((prev) => ({ ...prev, [provider]: "" }));
    } catch (err) {
      setErrorText(err instanceof Error ? err.message : gt("Could not save API key"));
    } finally {
      setBusyProvider(null);
    }
  }

  async function onDeleteKey(provider: string) {
    setBusyProvider(provider);
    setErrorText(null);
    try {
      await controller.deleteProviderKey(provider);
    } catch (err) {
      setErrorText(err instanceof Error ? err.message : gt("Could not remove API key"));
    } finally {
      setBusyProvider(null);
    }
  }

  function statusLabel(p: MediaProviderStatus): string {
    if (p.routeKind === "byok") {
      if (p.hasStoredKey) return gt("Key saved");
      if (p.detected) return gt("From environment");
      return gt("Not set");
    }
    if (p.routeKind === "opencodex") return p.detected ? gt("Running") : gt("Not detected");
    return p.detected ? gt("Signed in") : gt("Not signed in");
  }

  function renderProvider(p: MediaProviderStatus) {
    const busy = busyProvider === p.provider;
    const keyVal = draftKeys[p.provider] ?? "";
    const isByok = p.routeKind === "byok";
    return (
      <View key={p.provider} className="gap-2 rounded-xl border border-border bg-card-alt p-3">
        <View className="flex-row items-center justify-between gap-2">
          <View className="flex-1">
            <AppText className="font-sans text-sm text-foreground">{p.displayName}</AppText>
            <AppText className="font-sans text-xs text-foreground-muted">{statusLabel(p)}</AppText>
          </View>
          <Switch
            value={p.enabled}
            disabled={busy}
            accessibilityLabel={p.displayName}
            onValueChange={() => { void onToggle(p); }}
          />
        </View>
        {isByok ? (
          <View className="flex-row items-center gap-2">
            <TextInput
              secureTextEntry
              autoCapitalize="none"
              autoCorrect={false}
              value={keyVal}
              editable={!busy}
              placeholder={p.hasStoredKey ? gt("Replace key") : (p.secretName ?? gt("API key"))}
              onChangeText={(text) => setDraftKeys((prev) => ({ ...prev, [p.provider]: text }))}
              className="flex-1 rounded-lg border border-border bg-card px-2.5 py-2 font-sans text-xs text-foreground"
            />
            <Pressable
              accessibilityRole="button"
              disabled={busy || keyVal.trim().length === 0}
              onPress={() => { void onSaveKey(p.provider); }}
              className="rounded-lg border border-border bg-card px-3 py-2 active:opacity-70 disabled:opacity-40"
            >
              <AppText className="font-sans text-xs text-foreground">{gt("Save")}</AppText>
            </Pressable>
            {p.hasStoredKey ? (
              <Pressable
                accessibilityRole="button"
                disabled={busy}
                onPress={() => { void onDeleteKey(p.provider); }}
                className="rounded-lg border border-border bg-card px-3 py-2 active:opacity-70 disabled:opacity-40"
              >
                <AppText className="font-sans text-xs text-foreground">{gt("Remove")}</AppText>
              </Pressable>
            ) : null}
          </View>
        ) : null}
      </View>
    );
  }

  return (
    <Sheet title={gt("Providers")} onClose={onClose}>
      <ScrollView contentContainerClassName="gap-3 p-4">
        <AppText className="font-sans text-xs text-foreground-muted">{gt("Only enabled and ready providers appear in the model picker.")}</AppText>
        {errorText ? <AppText className="font-sans text-xs text-destructive">{errorText}</AppText> : null}
        {localProviders.length > 0 ? (
          <View className="gap-2">
            <AppText className="px-1 font-sans text-xs text-foreground-muted">{gt("Subscription & local")}</AppText>
            {localProviders.map(renderProvider)}
          </View>
        ) : null}
        {byokProviders.length > 0 ? (
          <View className="gap-2">
            <AppText className="px-1 font-sans text-xs text-foreground-muted">{gt("API keys")}</AppText>
            {byokProviders.map(renderProvider)}
          </View>
        ) : null}
      </ScrollView>
    </Sheet>
  );
}
