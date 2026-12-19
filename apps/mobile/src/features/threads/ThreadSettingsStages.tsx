import { useEffect, useState } from "react";
import { BackHandler, Platform, ScrollView, useWindowDimensions } from "react-native";
import Animated, { FadeIn, useReducedMotion } from "react-native-reanimated";
import { useSafeAreaInsets } from "react-native-safe-area-context";

import { ScreenContent } from "../../components/ui/ScreenContent";
import { useReduceMotionEnabled } from "../../lib/appState";
import { useUniwindTheme } from "../../lib/useUniwindTheme";
import { NativeStackScreenOptions } from "../../native/StackHeader";
import { ThreadSettingsModelStage } from "./ThreadSettingsModelStage";
import { ThreadSettingsTraits } from "./ThreadSettingsTraits";
import { useThreadSettingsSession } from "./thread-settings-session";
import { expandedSheetHeight, popoverSheetHeight } from "./thread-settings-sheet-state";

// The last measured effort stage height, so a reopened sheet starts at its size instead of resizing.
let lastPopoverHeight = 320;
const STAGE_ENTERING = FadeIn.duration(160);

export type ThreadSettingsStage = "effort" | "models";

/**
 * The composer's reasoning popover: one sheet in two stages. The effort stage sizes the
 * "fitToContents" sheet to its content; the model stage grows the same sheet to its expanded
 * height, so picking a model never stacks a second sheet over the first.
 * On iOS the flex:1 layers between the sheet's content-sized wrapper and this content (Screens'
 * SafeAreaView on iOS 26+, the card stack and column views) collapse to zero, so the sheet would
 * measure nothing. Each stage sets the wrapper's height via contentStyle.
 */
export function ThreadSettingsStages(props: { readonly onClose: () => void }) {
  const session = useThreadSettingsSession();
  const theme = useUniwindTheme();
  const sheetToken = theme["--color-sheet"];
  // The sheet's column falls back to bg-screen; naming bg-sheet keeps the strip under the home
  // indicator the same surface as the stages instead of a lighter band.
  const sheetBackground = typeof sheetToken === "string" ? sheetToken : undefined;
  const insets = useSafeAreaInsets();
  const { height } = useWindowDimensions();
  // Reanimated reads the setting once; the app-state hook follows it while the sheet is open.
  const reanimatedReducedMotion = useReducedMotion();
  const reduceMotionEnabled = useReduceMotionEnabled();
  const reducedMotion = reanimatedReducedMotion || reduceMotionEnabled;
  const [stage, setStage] = useState<ThreadSettingsStage>("effort");
  const [contentHeight, setContentHeight] = useState(lastPopoverHeight);
  const isPad = Platform.OS === "ios" && Platform.isPad;
  const expandedHeight = expandedSheetHeight({ windowHeight: height, isPad, platform: Platform.OS });
  const sheetHeight =
    stage === "models"
      ? expandedHeight
      : popoverSheetHeight({ contentHeight, windowHeight: height, isPad });
  // The picker opens on the provider of the model in use, with an empty search.
  const expand = () => {
    session.setSearchQuery("");
    session.setFavoritesOnly(false);
    session.setProviderFilter(null);
    setStage("models");
  };
  // Android Back folds the picker back into the effort stage before it closes the sheet.
  useEffect(() => {
    if (Platform.OS !== "android" || stage !== "models") return;
    const subscription = BackHandler.addEventListener("hardwareBackPress", () => {
      setStage("effort");
      return true;
    });
    return () => subscription.remove();
  }, [stage]);
  return (
    <>
      {Platform.OS === "ios" ? (
        <NativeStackScreenOptions
          options={{ contentStyle: { height: sheetHeight, backgroundColor: sheetBackground } }}
          optionsVersion={[sheetHeight, sheetBackground]}
        />
      ) : null}
      <ScreenContent fitToContents>
        {stage === "models" ? (
          <Animated.View key="models" entering={reducedMotion ? undefined : STAGE_ENTERING}>
            <ThreadSettingsModelStage
              height={expandedHeight}
              onCollapse={() => setStage("effort")}
              onClose={props.onClose}
            />
          </Animated.View>
        ) : (
          <Animated.View
            key="effort"
            className="ios:flex-1"
            entering={reducedMotion ? undefined : STAGE_ENTERING}
          >
            <ScrollView
              className="bg-sheet ios:flex-1"
              style={Platform.OS === "android" ? { flexGrow: 0, maxHeight: height * 0.85 } : undefined}
              contentContainerStyle={{ paddingBottom: Math.max(insets.bottom, 12) }}
              onContentSizeChange={(_width, nextHeight) => {
                lastPopoverHeight = nextHeight;
                setContentHeight(nextHeight);
              }}
              showsVerticalScrollIndicator={false}
            >
              <ThreadSettingsTraits onOpenModelPicker={expand} />
            </ScrollView>
          </Animated.View>
        )}
      </ScreenContent>
    </>
  );
}
