import { LegendList } from "@legendapp/list/react-native";
import { useCallback, useEffect, useState } from "react";
import { AppState, Pressable, View } from "react-native";
import { KeyboardAvoidingView } from "react-native-keyboard-controller";
import Animated, {
  cancelAnimation,
  useAnimatedStyle,
  useReducedMotion,
  useSharedValue,
  withRepeat,
  withSequence,
  withTiming,
} from "react-native-reanimated";
import { useFocusEffect, useNavigation, type StaticScreenProps } from "@react-navigation/native";
import { SafeAreaView } from "react-native-safe-area-context";
import { EnvironmentId } from "@goat2/contracts";
import {
  balanceMasonryColumns,
  MEDIA_LIBRARY_FILTERS,
  mediaAspect,
  mediaStudioDraftFromItem,
  type MediaLibraryItem,
  type MediaPendingJob,
} from "@goat2/client";
import { AppText as Text } from "../../components/ui/AppText";
import { SymbolView } from "../../components/ui/AppSymbol";
import { useSafeGT } from "../../i18n/safeGT";
import { openSettings } from "../settings/settings-navigation";
import { sanitizeMobileMediaError } from "./displayFormat";
import { MEDIA_STUDIO_MOTION, mediaTimingConfig } from "./motion";
import { MobileMediaPromptCapsule } from "./MobileMediaPromptCapsule";
import { MobileMediaProvidersSheet } from "./MobileMediaProvidersSheet";
import { MobileMediaViewer } from "./MobileMediaViewer";
import { MobileMediaTile } from "./MobileMediaTile";
import { useMobileMediaStudio, type MobileMediaStudioController } from "./useMobileMediaStudio";

function StudioShimmerOverlay({ active }: { readonly active: boolean }) {
  const reduceMotion = useReducedMotion();
  const opacity = useSharedValue<number>(MEDIA_STUDIO_MOTION.shimmerMinOpacity);

  useEffect(() => {
    if (!active || reduceMotion) {
      cancelAnimation(opacity);
      opacity.set(MEDIA_STUDIO_MOTION.shimmerMinOpacity);
      return;
    }
    opacity.set(
      withRepeat(
        withSequence(
          withTiming(
            MEDIA_STUDIO_MOTION.shimmerMaxOpacity,
            mediaTimingConfig(MEDIA_STUDIO_MOTION.shimmerHalfCycleMs),
          ),
          withTiming(
            MEDIA_STUDIO_MOTION.shimmerMinOpacity,
            mediaTimingConfig(MEDIA_STUDIO_MOTION.shimmerHalfCycleMs),
          ),
        ),
        -1,
        false,
      ),
    );
    return () => {
      cancelAnimation(opacity);
    };
  }, [active, opacity, reduceMotion]);

  const animatedStyle = useAnimatedStyle(() => ({
    opacity: opacity.value,
  }));

  return (
    <Animated.View
      pointerEvents="none"
      className="absolute inset-0 rounded-xl bg-card"
      style={animatedStyle}
    />
  );
}

function StudioSkeletonGrid() {
  return (
    <View className="flex-row gap-2">
      <View className="flex-1 gap-2">
        <View className="h-48 overflow-hidden rounded-xl bg-card-alt">
          <StudioShimmerOverlay active />
        </View>
        <View className="h-36 overflow-hidden rounded-xl bg-card-alt">
          <StudioShimmerOverlay active />
        </View>
      </View>
      <View className="flex-1 gap-2">
        <View className="h-36 overflow-hidden rounded-xl bg-card-alt">
          <StudioShimmerOverlay active />
        </View>
        <View className="h-48 overflow-hidden rounded-xl bg-card-alt">
          <StudioShimmerOverlay active />
        </View>
      </View>
    </View>
  );
}

export function MobileMediaStudioScreen({ route }: StaticScreenProps<{ environmentId: string }>) {
  const environmentId = EnvironmentId.make(route.params.environmentId);
  const controller = useMobileMediaStudio(environmentId);
  const gt = useSafeGT();
  const navigation = useNavigation();
  if (!controller) {
    return (
      <SafeAreaView className="flex-1 bg-screen">
        <View className="flex-row items-center gap-2 px-3">
          <Pressable
            accessibilityRole="button"
            accessibilityLabel={gt("Back")}
            hitSlop={8}
            onPress={() => navigation.goBack()}
            className="items-center justify-center p-3 active:opacity-70"
          >
            <SymbolView name="chevron.left" size={20} tintColorClassName="accent-icon" />
          </Pressable>
          <Text className="font-goat-semibold text-base text-foreground">{gt("Media")}</Text>
        </View>
        <View className="flex-1 items-center justify-center gap-3 px-6">
          <View className="size-12 items-center justify-center rounded-2xl border border-border bg-card-alt">
            <SymbolView name="photo" size={24} tintColorClassName="accent-icon-muted" />
          </View>
          <Text className="font-goat-semibold text-base text-foreground">{gt("Connect a host")}</Text>
          <Text className="text-center text-sm text-foreground-muted">
            {gt("Connect to a GOAT host to browse your library and generate media.")}
          </Text>
        </View>
      </SafeAreaView>
    );
  }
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
  const running = state.pending.some((job) => job.status === "running");

  useEffect(() => {
    if (!running) return;
    const timer = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(timer);
  }, [running]);

  useFocusEffect(
    useCallback(() => {
      if (store.getState().status === "idle") void store.refresh();
      else store.refreshIfStale();
      const subscription = AppState.addEventListener("change", (next) => {
        if (next === "active") store.refreshIfStale();
      });
      // File links last an hour; an open gallery renews them before they lapse.
      const timer = setInterval(() => store.refreshIfStale(), 60_000);
      return () => {
        subscription.remove();
        clearInterval(timer);
      };
    }, [store]),
  );

  const columns = balanceMasonryColumns(state.items, 2, (item) =>
    mediaAspect(item.aspectRatio, item.width, item.height),
  );
  const labels = { all: gt("All"), images: gt("Images"), videos: gt("Videos"), saved: gt("Saved") };
  const pickItem = (item: MediaLibraryItem) => {
    if (picking) {
      controller.setDraft((draft) => mediaStudioDraftFromItem(draft, item, "reference"));
      setPicking(false);
    } else {
      setViewerId(item.id);
    }
  };
  const hasProviders = (controller.capabilities.data?.providers?.length ?? 0) > 0;
  const openProviders = () => {
    if (hasProviders) setProvidersOpen(true);
    else openSettings(navigation, "SettingsProviderAccounts");
  };
  const isFiltered = state.filter !== "all";

  return (
    <SafeAreaView className="bg-screen" style={{ flex: 1 }} edges={["top", "left", "right"]}>
      <View className="flex-row items-center gap-2 px-3">
        <Pressable
          accessibilityRole="button"
          accessibilityLabel={gt("Back")}
          hitSlop={8}
          onPress={() => navigation.goBack()}
          className="items-center justify-center p-3 active:opacity-70"
        >
          <SymbolView name="chevron.left" size={20} tintColorClassName="accent-icon" />
        </Pressable>
        <Text className="font-goat-semibold text-base text-foreground">
          {picking ? gt("Choose image") : gt("Media")}
        </Text>
        {picking ? (
          <Pressable
            accessibilityRole="button"
            hitSlop={8}
            onPress={() => setPicking(false)}
            className="ml-auto p-3 active:opacity-70"
          >
            <Text className="text-sm text-foreground">{gt("Cancel")}</Text>
          </Pressable>
        ) : hasProviders ? (
          <Pressable
            accessibilityRole="button"
            hitSlop={6}
            onPress={() => setProvidersOpen(true)}
            className="ml-auto rounded-full border border-border bg-card-alt px-3 py-1.5 active:opacity-70"
          >
            <Text className="text-xs text-foreground">{gt("Providers")}</Text>
          </Pressable>
        ) : null}
      </View>

      <View className="flex-row gap-2 px-4 py-2">
        {MEDIA_LIBRARY_FILTERS.map((filter) => {
          const selected = state.filter === filter;
          return (
            <Pressable
              key={filter}
              accessibilityRole="button"
              accessibilityState={{ selected }}
              onPress={() => store.setFilter(filter)}
              className={
                selected
                  ? "rounded-full border border-foreground bg-card-alt px-3 py-2 active:opacity-70"
                  : "rounded-full border border-transparent px-3 py-2 active:opacity-70"
              }
            >
              <Text className={selected ? "font-goat-semibold text-sm text-foreground" : "text-sm text-foreground-muted"}>
                {labels[filter]}
              </Text>
            </Pressable>
          );
        })}
      </View>

      <KeyboardAvoidingView behavior="padding" style={{ flex: 1 }}>
        {/* One gallery entry holds the masonry columns; extraData re-renders it as the library, the clock and picking change. */}
        <LegendList
          recycleItems
          estimatedItemSize={192}
          extraData={{ state, now, picking }}
          style={{ flex: 1 }}
          data={["gallery"]}
          keyExtractor={(item) => item}
          onEndReached={() => {
            void store.loadMore();
          }}
          onEndReachedThreshold={0.5}
          refreshing={state.status === "loading"}
          onRefresh={() => {
            void store.refresh();
          }}
          contentContainerStyle={{ paddingBottom: 16 }}
          renderItem={() => (
            <View className="px-4">
              {state.pending.length > 0 ? (
                <View className="flex-row flex-wrap gap-2">
                  {state.pending.map((job) => (
                    <PendingTile key={job.id} job={job} now={now} store={store} />
                  ))}
                </View>
              ) : null}
              {state.status === "error" || state.error ? (
                <View className="my-4 items-center gap-2.5 rounded-2xl border border-border bg-card-alt px-5 py-6">
                  <SymbolView name="exclamationmark.triangle" size={22} tintColorClassName="accent-icon-muted" />
                  <Text className="font-goat-semibold text-sm text-foreground">{gt("Load failed")}</Text>
                  <Text className="text-center text-xs text-foreground-muted">
                    {gt("Check your host connection and try again.")}
                  </Text>
                  <Pressable
                    accessibilityRole="button"
                    hitSlop={8}
                    onPress={() => {
                      void store.refresh();
                    }}
                    className="mt-1 rounded-full border border-border bg-card px-4 py-2.5 active:opacity-70"
                  >
                    <Text className="text-xs text-foreground">{gt("Retry")}</Text>
                  </Pressable>
                </View>
              ) : null}
              {(state.status === "loading" || state.status === "idle") && state.items.length === 0 ? (
                <StudioSkeletonGrid />
              ) : null}
              {state.status === "ready" && state.items.length === 0 && state.pending.length === 0 ? (
                <View className="items-center gap-2.5 px-4 py-12">
                  <View className="mb-1 size-12 items-center justify-center rounded-2xl border border-border bg-card-alt">
                    <SymbolView name="photo" size={24} tintColorClassName="accent-icon-muted" />
                  </View>
                  <Text className="font-goat-semibold text-base text-foreground">
                    {isFiltered ? gt("Nothing here yet") : gt("No media")}
                  </Text>
                  <Text className="text-center text-xs text-foreground-muted">
                    {isFiltered
                      ? gt("Items matching this filter will appear here.")
                      : gt("Describe an image or video below, or start with an idea.")}
                  </Text>
                  {isFiltered ? (
                    <Pressable
                      accessibilityRole="button"
                      hitSlop={8}
                      onPress={() => store.setFilter("all")}
                      className="mt-2 rounded-full border border-border bg-card-alt px-4 py-2.5 active:opacity-70"
                    >
                      <Text className="text-xs text-foreground">{gt("Show all")}</Text>
                    </Pressable>
                  ) : (
                    <View className="mt-2 flex-row flex-wrap justify-center gap-2">
                      {[gt("Quiet landscape"), gt("Paper sculpture"), gt("Night city")].map((prompt) => (
                        <Pressable
                          key={prompt}
                          accessibilityRole="button"
                          onPress={() => controller.setDraft((draft) => ({ ...draft, prompt }))}
                          className="rounded-full border border-border bg-card-alt px-3.5 py-2 active:opacity-70"
                        >
                          <Text className="text-xs text-foreground">{prompt}</Text>
                        </Pressable>
                      ))}
                    </View>
                  )}
                </View>
              ) : null}
              <View className="flex-row gap-2">
                {columns.map((column, index) => (
                  <View key={index} className="flex-1">
                    {column.map((item) => (
                      <MobileMediaTile
                        key={item.id}
                        environmentId={controller.environmentId}
                        item={item}
                        onPress={() => pickItem(item)}
                      />
                    ))}
                  </View>
                ))}
              </View>
            </View>
          )}
        />
        <View>
          <MobileMediaPromptCapsule
            controller={controller}
            onConnectKey={openProviders}
            onPickFromLibrary={() => {
              store.setFilter("images");
              setPicking(true);
            }}
          />
        </View>
      </KeyboardAvoidingView>

      {providersOpen ? (
        <MobileMediaProvidersSheet controller={controller} onClose={() => setProvidersOpen(false)} />
      ) : null}
      {viewerId ? (
        <MobileMediaViewer
          environmentId={controller.environmentId}
          items={state.items}
          initialId={viewerId}
          capabilities={controller.capabilities.data}
          findItem={(id) => store.getState().items.find((item) => item.id === id)}
          onClose={() => setViewerId(null)}
          onToggleSaved={(item) => {
            void store.setSaved(item.id, !item.saved);
          }}
          onDelete={(item) => {
            void store.remove(item.id);
            setViewerId(null);
          }}
          onEdit={(item) => {
            controller.setDraft((draft) => mediaStudioDraftFromItem(draft, item, "edit"));
            setViewerId(null);
          }}
          onReuse={(item) => {
            controller.setDraft((draft) => mediaStudioDraftFromItem(draft, item, "reuse"));
            setViewerId(null);
          }}
        />
      ) : null}
    </SafeAreaView>
  );
}

function PendingTile({
  job,
  now,
  store,
}: {
  readonly job: MediaPendingJob;
  readonly now: number;
  readonly store: MobileMediaStudioController["store"];
}) {
  const gt = useSafeGT();
  const running = job.status === "running";
  const elapsedSeconds = Math.max(0, Math.floor((now - job.startedAtMs) / 1000));
  return (
    <View
      className="mb-2 w-[48%] justify-between overflow-hidden rounded-xl border border-border bg-card-alt p-3"
      style={{ aspectRatio: mediaAspect(job.aspectRatio) }}
    >
      {running ? <StudioShimmerOverlay active /> : null}
      <View className="flex-row items-center justify-between gap-2">
        <Text className="font-goat-semibold text-xs text-foreground">
          {running ? gt("Generating") : gt("Generation failed")}
        </Text>
        {running ? (
          <Pressable
            accessibilityRole="button"
            accessibilityLabel={gt("Cancel")}
            hitSlop={10}
            onPress={() => store.cancel(job.id)}
            className="items-center justify-center rounded-full bg-card p-1.5 active:opacity-70"
          >
            <SymbolView name="xmark" size={14} tintColorClassName="accent-icon" />
          </Pressable>
        ) : null}
      </View>
      <View className="gap-1">
        {running ? (
          <>
            <Text className="font-goat-semibold text-sm text-foreground">
              {gt("{seconds}s", { seconds: elapsedSeconds })}
            </Text>
            <Text className="text-xs text-foreground-muted" numberOfLines={2}>
              {job.prompt}
            </Text>
          </>
        ) : (
          <>
            <Text className="text-xs text-foreground-muted" numberOfLines={2}>
              {sanitizeMobileMediaError(job.error, gt("Generation failed"), gt)}
            </Text>
            <View className="mt-1 flex-row gap-2">
              <Pressable
                accessibilityRole="button"
                hitSlop={8}
                onPress={() => store.retry(job.id)}
                className="rounded-lg border border-border bg-card px-2.5 py-1.5 active:opacity-70"
              >
                <Text className="text-xs text-foreground">{gt("Retry")}</Text>
              </Pressable>
              <Pressable
                accessibilityRole="button"
                hitSlop={8}
                onPress={() => store.dismiss(job.id)}
                className="rounded-lg border border-border bg-card px-2.5 py-1.5 active:opacity-70"
              >
                <Text className="text-xs text-foreground">{gt("Dismiss")}</Text>
              </Pressable>
            </View>
          </>
        )}
      </View>
    </View>
  );
}
