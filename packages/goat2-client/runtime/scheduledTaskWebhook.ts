import { type ScheduledTaskWebhookFilterOp } from "@goat2/contracts";
import type { WebhookFilterOp } from "@goat2/client/scheduled-task-webhook";

// The client's operator list must name exactly the server's operators.
type SameOps<A, B> = [A] extends [B] ? ([B] extends [A] ? true : never) : never;
const webhookFilterOpsMatch: SameOps<WebhookFilterOp, ScheduledTaskWebhookFilterOp> = true;
void webhookFilterOpsMatch;
