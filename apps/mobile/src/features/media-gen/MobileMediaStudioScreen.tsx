import { LegendList } from "@legendapp/list/react-native";
import { useCallback, useEffect, useState } from "react";
import { Animated, AppState, Pressable, View } from "react-native";
import { KeyboardAvoidingView } from "react-native-keyboard-controller";
import { useFocusEffect, useNavigation, type StaticScreenProps } from "@react-navigation/native";
import { SafeAreaView } from "react-native-safe-area-context";
import { EnvironmentId } from "@goat2/contracts";
import { balanceMasonryColumns, MEDIA_LIBRARY_FILTERS, mediaAspect, mediaStudioDraftFromItem, type MediaLibraryItem, type MediaPendingJob } from "@goat2/client";
import { AppText as Text } from "../../components/ui/AppText";
import { SymbolView } from "../../components/ui/AppSymbol";
import { useSafeGT } from "../../i18n/safeGT";
import { openSettings } from "../settings/settings-navigation";
import { MobileMediaPromptCapsule } from "./MobileMediaPromptCapsule";
import { MobileMediaProvidersSheet } from "./MobileMediaProvidersSheet";
import { MobileMediaViewer } from "./MobileMediaViewer";
import { MobileMediaTile } from "./MobileMediaTile";
import { useMobileMediaStudio, type MobileMediaStudioController } from "./useMobileMediaStudio";

export function MobileMediaStudioScreen({ route }: StaticScreenProps<{ environmentId: string }>) {
  const environmentId = EnvironmentId.make(route.params.environmentId);
  const controller = useMobileMediaStudio(environmentId);
  const gt = useSafeGT();
  const navigation = useNavigation();
  if (!controller) return <SafeAreaView className="flex-1 bg-screen"><Pressable accessibilityRole="button" accessibilityLabel={gt("Back")} onPress={() => navigation.goBack()} className="p-4"><SymbolView name="chevron.left" size={20} tintColorClassName="accent-icon" /></Pressable><Text className="p-4 text-foreground">{gt("Connect a host")}</Text></SafeAreaView>;
  return <MobileMediaStudioContent controller={controller} />;
}

export function MobileMediaStudioContent({ controller }: { readonly controller: MobileMediaStudioController }) {
  const gt = useSafeGT();
  const navigation = useNavigation();
  const { store, state } = controller;
  const [viewerId, setViewerId] = useState<string | null>(null);
  const [picking, setPicking] = useState(false);
  const [providersOpen, setProvidersOpen] = useState(false);
  const [now, setNow] = useState(() => Date.now());
  const [pulse] = useState(() => new Animated.Value(0.35));
  const running = state.pending.some((job) => job.status === "running");
  useEffect(() => {
    if (!running) return;
    const animation = Animated.loop(Animated.sequence([Animated.timing(pulse, { toValue: 0.8, duration: 800, useNativeDriver: true }), Animated.timing(pulse, { toValue: 0.35, duration: 800, useNativeDriver: true })]));
    animation.start();
    return () => animation.stop();
  }, [pulse, running]);
  useEffect(() => { if (!running) return; const timer = setInterval(() => setNow(Date.now()), 1000); return () => clearInterval(timer); }, [running]);
  useFocusEffect(useCallback(() => {
    if (store.getState().status === "idle") void store.refresh(); else store.refreshIfStale();
    const subscription = AppState.addEventListener("change", (next) => { if (next === "active") store.refreshIfStale(); });
    // File links last an hour; an open gallery renews them before they lapse.
    const timer = setInterval(() => store.refreshIfStale(), 60_000);
    return () => { subscription.remove(); clearInterval(timer); };
  }, [store]));
  const columns = balanceMasonryColumns(state.items, 2, (item) => mediaAspect(item.aspectRatio, item.width, item.height));
  const labels = { all: gt("All"), images: gt("Images"), videos: gt("Videos"), saved: gt("Saved") };
  const pickItem = (item: MediaLibraryItem) => {
    if (picking) { controller.setDraft((draft) => mediaStudioDraftFromItem(draft, item, "reference")); setPicking(false); }
    else setViewerId(item.id);
  };
  const hasProviders = (controller.capabilities.data?.providers?.length ?? 0) > 0;
  const openProviders = () => {
    if (hasProviders) setProvidersOpen(true);
    else openSettings(navigation, "SettingsProviderAccounts");
  };
  return (
    <SafeAreaView className="bg-screen" style={{ flex: 1 }} edges={["top", "left", "right"]}>
      <View className="flex-row items-center gap-2 px-3"><Pressable accessibilityRole="button" accessibilityLabel={gt("Back")} onPress={() => navigation.goBack()} className="items-center justify-center p-3"><SymbolView name="chevron.left" size={20} tintColorClassName="accent-icon" /></Pressable><Text className="font-goat-semibold text-base text-foreground">{picking ? gt("Choose image") : gt("Media")}</Text>{picking ? <Pressable onPress={() => setPicking(false)} className="ml-auto p-3"><Text className="text-foreground">{gt("Cancel")}</Text></Pressable> : hasProviders ? <Pressable accessibilityRole="button" onPress={() => setProvidersOpen(true)} className="ml-auto rounded-full border border-border bg-card-alt px-3 py-1.5 active:opacity-70"><Text className="text-xs text-foreground">{gt("Providers")}</Text></Pressable> : null}</View>
      <View className="flex-row gap-2 px-4 py-2">{MEDIA_LIBRARY_FILTERS.map((filter) => <Pressable key={filter} accessibilityRole="button" accessibilityState={{ selected: state.filter === filter }} onPress={() => store.setFilter(filter)} className={state.filter === filter ? "rounded-full bg-card-alt px-3 py-2" : "rounded-full px-3 py-2"}><Text className="text-sm text-foreground">{labels[filter]}</Text></Pressable>)}</View>
      <KeyboardAvoidingView behavior="padding" style={{ flex: 1 }}>
      {/* One gallery entry holds the masonry columns; extraData re-renders it as the library, the clock and picking change. */}
      <LegendList recycleItems estimatedItemSize={192} extraData={{ state, now, picking }} style={{ flex: 1 }} data={["gallery"]} keyExtractor={(item) => item} onEndReached={() => { void store.loadMore(); }} onEndReachedThreshold={0.5} refreshing={state.status === "loading"} onRefresh={() => { void store.refresh(); }} contentContainerStyle={{ paddingBottom: 16 }} renderItem={() => <View className="px-4">
        {state.pending.length > 0 ? <View className="flex-row flex-wrap gap-2">{state.pending.map((job) => <PendingTile key={job.id} job={job} now={now} store={store} pulse={pulse} />)}</View> : null}
        {state.status === "error" || state.error ? <View className="items-center gap-2 py-4"><Text className="text-foreground">{gt("Load failed")}</Text><Pressable accessibilityRole="button" onPress={() => { void store.refresh(); }}><Text className="text-foreground">{gt("Retry")}</Text></Pressable></View> : null}
        {(state.status === "loading" || state.status === "idle") && state.items.length === 0 ? <View className="flex-row gap-2"><View className="h-48 flex-1 rounded-xl bg-card-alt" /><View className="h-40 flex-1 rounded-xl bg-card-alt" /></View> : null}
        {state.status === "ready" && state.items.length === 0 && state.pending.length === 0 ? <View className="items-center gap-3 py-12"><SymbolView name="photo" size={32} tintColorClassName="accent-icon-muted" /><Text className="text-foreground-muted">{gt("No media")}</Text><View className="flex-row flex-wrap justify-center gap-2">{[gt("Quiet landscape"), gt("Paper sculpture"), gt("Night city")].map((prompt) => <Pressable key={prompt} onPress={() => controller.setDraft((draft) => ({ ...draft, prompt }))} className="rounded-full bg-card-alt px-3 py-2"><Text className="text-foreground">{prompt}</Text></Pressable>)}</View></View> : null}
        <View className="flex-row gap-2">{columns.map((column, index) => <View key={index} className="flex-1">{column.map((item) => <MobileMediaTile key={item.id} environmentId={controller.environmentId} item={item} onPress={() => pickItem(item)} />)}</View>)}</View>
      </View>} />
      <View><MobileMediaPromptCapsule controller={controller} onConnectKey={openProviders} onPickFromLibrary={() => { store.setFilter("images"); setPicking(true); }} /></View>
      </KeyboardAvoidingView>
      {providersOpen ? <MobileMediaProvidersSheet controller={controller} onClose={() => setProvidersOpen(false)} /> : null}
      {viewerId ? <MobileMediaViewer environmentId={controller.environmentId} items={state.items} initialId={viewerId} findItem={(id) => store.getState().items.find((item) => item.id === id)} onClose={() => setViewerId(null)} onToggleSaved={(item) => { void store.setSaved(item.id, !item.saved); }} onDelete={(item) => { void store.remove(item.id); setViewerId(null); }} onEdit={(item) => { controller.setDraft((draft) => mediaStudioDraftFromItem(draft, item, "edit")); setViewerId(null); }} onReuse={(item) => { controller.setDraft((draft) => mediaStudioDraftFromItem(draft, item, "reuse")); setViewerId(null); }} /> : null}
    </SafeAreaView>
  );
}

function PendingTile({ job, now, store, pulse }: { readonly job: MediaPendingJob; readonly now: number; readonly store: MobileMediaStudioController["store"]; readonly pulse: Animated.Value }) {
  const gt = useSafeGT();
  return <View className="mb-2 w-[48%] items-center justify-center rounded-xl bg-card-alt p-3" style={{ aspectRatio: mediaAspect(job.aspectRatio) }}>{job.status === "running" ? <Animated.View pointerEvents="none" className="absolute inset-0 rounded-xl bg-card" style={{ opacity: pulse }} /> : null}<Text className="text-foreground" numberOfLines={2}>{job.prompt}</Text>{job.status === "running" ? <><Text className="text-foreground-muted">{gt("{seconds}s", { seconds: Math.max(0, Math.floor((now - job.startedAtMs) / 1000)) })}</Text><Pressable accessibilityRole="button" accessibilityLabel={gt("Cancel")} onPress={() => store.cancel(job.id)} className="p-3"><SymbolView name="xmark" size={18} tintColorClassName="accent-icon" /></Pressable></> : <><Text className="text-foreground-muted">{gt("Generation failed")}</Text><View className="flex-row gap-3"><Pressable onPress={() => store.retry(job.id)}><Text className="text-foreground">{gt("Retry")}</Text></Pressable><Pressable onPress={() => store.dismiss(job.id)}><Text className="text-foreground">{gt("Dismiss")}</Text></Pressable></View></>}</View>;
}
