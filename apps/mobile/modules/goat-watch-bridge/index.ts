export const WATCH_APPLICATION_CONTEXT_MAX_BYTES = 4096;

export interface GoatWatchSessionState {
  readonly supported: boolean;
  readonly paired: boolean;
  readonly watchAppInstalled: boolean;
  readonly reachable: boolean;
}

interface GoatWatchBridgeNativeModule {
  getSessionState(): Promise<GoatWatchSessionState>;
  updateApplicationContext(contextJson: string): Promise<boolean>;
  acknowledgeApprovalReply?(replyId: string, accepted: boolean, status: string): Promise<boolean>;
  addListener?(
    eventName: "onWatchApprovalReply" | "onWatchReachabilityChanged",
    listener: (payload: unknown) => void,
  ): { remove(): void };
}

export interface GoatWatchBridgeAdapter {
  readonly isSupported: () => boolean;
  readonly getSessionState: () => Promise<GoatWatchSessionState>;
  readonly updateApplicationContext: (contextJson: string) => Promise<boolean>;
  readonly acknowledgeApprovalReply?: (
    replyId: string,
    accepted: boolean,
    status: string,
  ) => Promise<boolean>;
  readonly addApprovalReplyListener: (listener: (payload: unknown) => void) => () => void;
}

const UNSUPPORTED_SESSION: GoatWatchSessionState = {
  supported: false,
  paired: false,
  watchAppInstalled: false,
  reachable: false,
};

function getNativeModule(): GoatWatchBridgeNativeModule | null {
  const host = globalThis as unknown as {
    readonly expo?: { readonly modules?: { readonly GoatWatchBridge?: GoatWatchBridgeNativeModule } };
  };
  return host.expo?.modules?.GoatWatchBridge ?? null;
}

export function createNativeWatchBridgeAdapter(): GoatWatchBridgeAdapter {
  return {
    isSupported: () => getNativeModule() !== null,
    getSessionState: async () => {
      const mod = getNativeModule();
      if (!mod) return UNSUPPORTED_SESSION;
      try {
        return await mod.getSessionState();
      } catch {
        return UNSUPPORTED_SESSION;
      }
    },
    updateApplicationContext: async (contextJson: string) => {
      const byteLength = new TextEncoder().encode(contextJson).byteLength;
      if (byteLength > WATCH_APPLICATION_CONTEXT_MAX_BYTES) {
        throw new Error(
          `Watch applicationContext payload is ${byteLength} UTF-8 bytes; maximum is ${WATCH_APPLICATION_CONTEXT_MAX_BYTES} bytes.`,
        );
      }
      const mod = getNativeModule();
      if (!mod) return false;
      return mod.updateApplicationContext(contextJson);
    },
    acknowledgeApprovalReply: async (replyId: string, accepted: boolean, status: string) => {
      const mod = getNativeModule();
      if (!mod || typeof mod.acknowledgeApprovalReply !== "function") return false;
      return mod.acknowledgeApprovalReply(replyId, accepted, status);
    },
    addApprovalReplyListener: (listener) => {
      const mod = getNativeModule();
      if (!mod || typeof mod.addListener !== "function") return () => {};
      const sub = mod.addListener("onWatchApprovalReply", listener);
      return () => sub.remove();
    },
  };
}
