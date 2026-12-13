import { View } from "react-native";
import { AppBar } from "../../components/ui/AppBar";
import { EmptyState } from "../../components/ui/EmptyState";
import { useSafeGT } from "../../i18n/safeGT";

export function FilesUnavailable({
  title,
  detail,
  onBack,
}: {
  readonly title?: string;
  readonly detail?: string;
  readonly onBack: () => void;
}) {
  const gt = useSafeGT();
  return (
    <View className="flex-1 bg-sheet">
      <AppBar title={gt("Files")} onBack={onBack} sidebar={false} />
      <View className="flex-1 items-center justify-center px-6">
        <EmptyState
          title={title ?? gt("Files unavailable")}
          detail={detail ?? gt("This thread does not have an active workspace path.")}
        />
      </View>
    </View>
  );
}
