// Narrow the generated unions and decode phone_hello via @goat2/client (shared with apps/web/src/host/wire.ts).
export type { ClientFrame, HostFrame, CommandError, CommandValue, CardCursor, ThreadCursor } from "@goat2/contracts-rs";
export {
  decodePhoneHello,
  type ClientRequestCommandBody as CommandBody,
  type ClientRequestCommandFrame as CommandFrame,
  type DecodedPhoneHello,
  type FrameOf,
  type PhoneHello,
  type PhoneHelloPush,
  type ReadBody,
  type ReadFrame,
  type SubscribeBody,
  type SubscribeFrame,
} from "@goat2/client";
