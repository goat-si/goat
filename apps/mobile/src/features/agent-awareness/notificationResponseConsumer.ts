import type { NotificationResponse } from "expo-notifications";
import * as Schema from "effect/Schema";

export class NotificationNavigationError extends Schema.TaggedError<NotificationNavigationError>()(
  "NotificationNavigationError",
  {
    operation: Schema.Literals(["read", "route", "clear"]),
    notificationId: Schema.optional(Schema.String),
    cause: Schema.Defect(),
  },
) {
  override get message(): string {
    return `Failed to ${this.operation} the last notification response.`;
  }
}

interface LastAgentNotificationResponseOptions {
  readonly getLastResponse: () => Promise<NotificationResponse | null>;
  readonly clearLastResponse: () => Promise<void>;
  readonly handleResponse: (response: NotificationResponse) => void | Promise<void>;
}

export function subscribeToAgentNotificationResponses(
  input: LastAgentNotificationResponseOptions & {
    readonly subscribeToResponses: (
      listener: (response: NotificationResponse) => void,
    ) => { remove(): void };
    readonly subscribeToFocus?: (listener: () => void) => { remove(): void };
  },
): () => void {
  let stopped = false;
  const handleResponse = (response: NotificationResponse) => {
    if (!stopped) return input.handleResponse(response);
  };
  const readPendingResponse = () => {
    void consumeLastAgentNotificationResponse({
      getLastResponse: input.getLastResponse,
      clearLastResponse: async () => {
        if (!stopped) await input.clearLastResponse();
      },
      handleResponse,
    });
  };
  const live = input.subscribeToResponses((response) => {
    void Promise.resolve()
      .then(() => handleResponse(response))
      .catch((cause) => console.warn("GOAT Bot could not open the alert", cause));
  });
  const focus = input.subscribeToFocus?.(readPendingResponse);
  readPendingResponse();
  return () => {
    stopped = true;
    live.remove();
    focus?.remove();
  };
}

export async function consumeLastAgentNotificationResponse(
  input: LastAgentNotificationResponseOptions,
): Promise<void> {
  let response: NotificationResponse | null;
  try {
    response = await input.getLastResponse();
  } catch (cause) {
    console.error(new NotificationNavigationError({ operation: "read", cause }));
    return;
  }

  if (!response) {
    return;
  }

  try {
    await input.handleResponse(response);
  } catch (cause) {
    console.error(
      new NotificationNavigationError({
        operation: "route",
        notificationId: response.notification.request.identifier,
        cause,
      }),
    );
    return;
  }

  try {
    // Another tap can replace Expo's cached response while a route waits for the catalog.
    const current = await input.getLastResponse();
    if (
      current?.notification.request.identifier === response.notification.request.identifier &&
      current?.actionIdentifier === response.actionIdentifier
    ) {
      await input.clearLastResponse();
    }
  } catch (cause) {
    console.error(
      new NotificationNavigationError({
        operation: "clear",
        notificationId: response.notification.request.identifier,
        cause,
      }),
    );
  }
}
