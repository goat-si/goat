import { HeaderHeightContext } from "@react-navigation/elements";
import { Activity, use, useState, type ReactNode } from "react";
import { View, type ColorValue } from "react-native";
import { SafeAreaProvider, SafeAreaView } from "react-native-safe-area-context";
import { NativeColumnLayoutMetricsContext } from "./native-layout-metrics";
import type { NativeLayoutMetrics } from "../lib/reserved-regions";
import { TransitionRows } from "../components/ui/TransitionRows";
import { NativeWorkspaceTabActivityContext } from "./v5-workspace-context";
import { NativeLayoutObserver } from "./NativeLayoutObserver";

export function NativeColumnContent(props: {
  readonly children: ReactNode;
  readonly primary?: boolean;
  readonly insetHorizontally?: boolean;
  readonly backgroundColor?: ColorValue;
}) {
  const tab = use(NativeWorkspaceTabActivityContext);
  const visible = tab === null || tab.active || tab.presented;
  const [metrics, setMetrics] = useState<NativeLayoutMetrics | null>(null);
  return (
    <View
      className={props.primary ? "flex-1 bg-drawer" : "flex-1 bg-screen"}
      style={
        props.backgroundColor === undefined ? undefined : { backgroundColor: props.backgroundColor }
      }
    >
      <SafeAreaProvider style={{ flex: 1 }}>
        <SafeAreaView
          edges={props.insetHorizontally === false ? [] : ["left", "right"]}
          style={{ flex: 1 }}
        >
          {/* Observe the inset body. UIKit can reserve other columns in its safe area. */}
          <View collapsable={false} style={{ flex: 1 }}>
            <NativeLayoutObserver onChange={setMetrics} />
            <NativeColumnLayoutMetricsContext value={metrics}>
              <HeaderHeightContext value={metrics?.safeArea.top ?? undefined}>
                {/* Disconnect only RN content, never the native controller, header or inset owner.
                    Keep a static surface during handoff and never evaluate an idle page's body. */}
                {tab === null ? props.children : (
                  <>
                    {!visible ? <TransitionRows insetTop /> : null}
                    {tab.prewarming ? null : (
                      <Activity mode={visible ? "visible" : "hidden"}>{props.children}</Activity>
                    )}
                  </>
                )}
              </HeaderHeightContext>
            </NativeColumnLayoutMetricsContext>
          </View>
        </SafeAreaView>
      </SafeAreaProvider>
    </View>
  );
}
