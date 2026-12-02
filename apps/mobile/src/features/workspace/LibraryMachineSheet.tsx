import type { EnvironmentId } from "@goat/contracts";
import { useState } from "react";
import { Modal, Platform, Pressable, ScrollView, View } from "react-native";
import { useSafeAreaInsets } from "react-native-safe-area-context";

import { SymbolView } from "../../components/ui/AppSymbol";
import { AppText as Text, AppTextInput as TextInput } from "../../components/ui/AppText";
import { useSafeGT } from "../../i18n/safeGT";
import type { FleetMachineSummary } from "../fleet/fleetModel";

export function LibraryMachineSheet(props: {
  readonly open: boolean;
  readonly machines: ReadonlyArray<FleetMachineSummary>;
  readonly selectedEnvironmentId: EnvironmentId | null;
  readonly onSelectMachine: (id: EnvironmentId) => void;
  readonly onClose: () => void;
}) {
  const gt = useSafeGT();
  const insets = useSafeAreaInsets();
  const [query, setQuery] = useState("");
  const close = () => {
    setQuery("");
    props.onClose();
  };
  const machines = props.machines.filter((machine) =>
    machine.label.toLowerCase().includes(query.trim().toLowerCase()),
  );
  if (!props.open) return null;
  return (
    <Modal
      visible
      transparent={Platform.OS !== "ios"}
      presentationStyle={Platform.OS === "ios" ? "formSheet" : "overFullScreen"}
      allowSwipeDismissal={Platform.OS === "ios"}
      animationType="slide"
      onRequestClose={close}
    >
      <View
        className={
          Platform.OS === "ios" ? "flex-1 bg-sheet-solid" : "flex-1 justify-end bg-backdrop"
        }
      >
        <View
          testID="library-machine-sheet"
          className={
            Platform.OS === "ios"
              ? "flex-1 bg-sheet-solid"
              : "max-h-[88%] rounded-t-[28px] bg-sheet-solid"
          }
          style={{ paddingBottom: Math.max(insets.bottom, 16) }}
        >
          <View className="items-center pt-2.5">
            <View className="h-1 w-9 rounded-full bg-border" />
          </View>
          <View className="flex-row items-center justify-between border-b border-border px-4 py-3">
            <Text className="font-goat-semibold text-lg text-foreground">
              {gt("Choose a machine")}
            </Text>
            <Pressable
              accessibilityRole="button"
              accessibilityLabel={gt("Close")}
              onPress={close}
              className="size-11 items-center justify-center rounded-full bg-grouped-card"
            >
              <SymbolView name="xmark" size={14} tintColorClassName="accent-icon" />
            </Pressable>
          </View>
          {props.machines.length > 8 ? (
            <TextInput
              accessibilityLabel={gt("Search machines")}
              placeholder={gt("Search machines")}
              value={query}
              onChangeText={setQuery}
              autoCapitalize="none"
              autoCorrect={false}
              className="mx-4 mt-3 min-h-[44px] rounded-2xl border border-input-border bg-input px-3 text-foreground"
            />
          ) : null}
          <ScrollView keyboardShouldPersistTaps="handled">
            {machines.map((machine) => {
              const status = machine.status === "online" ? gt("Online") : gt("Offline");
              const selected = machine.environmentId === props.selectedEnvironmentId;
              return (
                <Pressable
                  key={machine.environmentId}
                  testID={`fleet-machine-${String(machine.environmentId)}`}
                  accessibilityRole="button"
                  accessibilityState={{ selected }}
                  accessibilityLabel={`${machine.label}, ${status}`}
                  onPress={() => {
                    props.onSelectMachine(machine.environmentId);
                    close();
                  }}
                  className="mx-3 min-h-[54px] flex-row items-center gap-3 rounded-2xl px-3.5 py-2.5 active:bg-row-hover"
                >
                  <View
                    className={
                      machine.status === "online"
                        ? "size-2.5 rounded-full bg-status-online"
                        : "size-2.5 rounded-full bg-icon-muted"
                    }
                  />
                  <View className="min-w-0 flex-1">
                    <Text className="font-goat-medium text-[15px] text-foreground">
                      {machine.label}
                    </Text>
                    <Text className="text-xs text-foreground-muted">{status}</Text>
                  </View>
                  {selected ? (
                    <SymbolView name="checkmark" size={15} tintColorClassName="accent-foreground" />
                  ) : null}
                </Pressable>
              );
            })}
            {machines.length === 0 ? (
              <Text className="p-4 text-foreground-muted">{gt("No matching machines")}</Text>
            ) : null}
          </ScrollView>
        </View>
      </View>
    </Modal>
  );
}
