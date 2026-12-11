import { useEffect, useSyncExternalStore } from "react";
import { View } from "react-native";
import { Toast } from "../../components/ui/Toast";
import { getArtifactNotice, setArtifactNotice, subscribeArtifactNotice } from "./artifactNoticeStore";

export function ArtifactNotice() {
  const message = useSyncExternalStore(subscribeArtifactNotice, getArtifactNotice, getArtifactNotice);
  useEffect(() => {
    if (message === null) return;
    const timer = setTimeout(() => setArtifactNotice(null), 4000);
    return () => clearTimeout(timer);
  }, [message]);
  if (message === null) return null;
  return <View className="absolute bottom-24 left-4 right-4"><Toast message={message} onDismiss={() => setArtifactNotice(null)} /></View>;
}
