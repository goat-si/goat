import { createContext, useContext, type ReactNode } from "react";
import { vi } from "vite-plus/test";

// The presenting screen has consumed both bars. Only a provider inside the modal
// can supply its own window's insets to the native safe view.
vi.mock("react-native-safe-area-context", () => {
  const Insets = createContext({ top: 0, bottom: 0, left: 0, right: 0 });
  return {
    useSafeAreaInsets: () => useContext(Insets),
    SafeAreaProvider: ({ children }: { children: ReactNode }) => (
      <Insets value={{ top: 59, bottom: 34, left: 0, right: 0 }}>
        <div data-safe-provider>{children}</div>
      </Insets>
    ),
    SafeAreaView: ({ children, edges }: { children: ReactNode; edges?: string[] }) => {
      const insets = useContext(Insets);
      return (
        <div data-safe-view style={{
          paddingTop: !edges || edges.includes("top") ? insets.top : 0,
          paddingBottom: !edges || edges.includes("bottom") ? insets.bottom : 0,
        }}>
          {children}
        </div>
      );
    },
  };
});
