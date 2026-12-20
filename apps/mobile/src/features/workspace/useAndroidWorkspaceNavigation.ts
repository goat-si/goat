import { StackActions, useFocusEffect, useNavigation } from "@react-navigation/native";
import { useCallback } from "react";
import { BackHandler, Platform } from "react-native";
import { dismissAndroidKeyboardIfVisible } from "../../lib/android-keyboard-back";
import { returnToAndroidWorkspaceList } from "../../lib/android-workspace-navigation";

export function useWorkspaceBackNavigation() {
  const navigation = useNavigation();
  return useCallback(() => {
    if (Platform.OS === "android") return returnToAndroidWorkspaceList(navigation);
    if (navigation.canGoBack()) {
      navigation.goBack();
      return true;
    }
    navigation.dispatch(StackActions.replace("Home"));
    return true;
  }, [navigation]);
}

export function useAndroidWorkspaceBack() {
  const goBack = useWorkspaceBackNavigation();
  useFocusEffect(
    useCallback(() => {
      if (Platform.OS !== "android") return;
      const subscription = BackHandler.addEventListener("hardwareBackPress", () => {
        if (dismissAndroidKeyboardIfVisible()) return true;
        return goBack();
      });
      return () => subscription.remove();
    }, [goBack]),
  );
  return goBack;
}
