// Terminal card reads never enter the live subscription's full-sync tracker.
import type { ClientFrame, HostFrame, ProjectCardRequest, ThreadCard } from "@goat2/contracts-rs";
import type { ProjectPageAnswer } from "../projectPages.ts";
import type { TimerPort } from "../ports.ts";

/** A read the host never answered in time. Its cards may have been taken out of the held set. */
export class ProjectReadTimeout extends Error {}

interface Read {
  cards: ThreadCard[];
  finish: (result: ProjectPageAnswer | Error, unsubscribe: boolean) => void;
}

export class ProjectReads {
  private readonly reads = new Map<string, Read>();

  private readonly send: (frame: ClientFrame) => void;
  private readonly timers: TimerPort;
  private readonly nextId: () => string;

  private readonly rows: (frame: Extract<HostFrame, { type: "group_rollups" }>) => void;

  constructor(send: (frame: ClientFrame) => void, timers: TimerPort, nextId: () => string, rows: (frame: Extract<HostFrame, { type: "group_rollups" }>) => void) {
    this.rows = rows;
    this.send = send;
    this.timers = timers;
    this.nextId = nextId;
  }

  request(projectPage: ProjectCardRequest, timeout: number): Promise<ProjectPageAnswer> {
    return new Promise((resolve, reject) => {
      const subId = this.nextId();
      const finish = (result: ProjectPageAnswer | Error, unsubscribe: boolean) => {
        if (!this.reads.delete(subId)) return;
        this.timers.clearTimeout(timer);
        if (result instanceof Error) reject(result);
        else resolve(result);
        if (unsubscribe) this.send({ type: "unsubscribe", subId });
      };
      const timer = this.timers.setTimeout(() => finish(new ProjectReadTimeout("Project page timed out"), true), timeout);
      this.reads.set(subId, { cards: [], finish });
      try {
        this.send({ type: "subscribe_cards", subId, after: null, includeRemote: true, projectPage });
      } catch (error) {
        finish(error instanceof Error ? error : new Error("Project page send failed"), false);
      }
    });
  }

  receive(frame: HostFrame): boolean {
    if (this.reads.size === 0 || !("subId" in frame) || !frame.subId) return false;
    const read = this.reads.get(frame.subId);
    if (!read) return false;
    switch (frame.type) {
      case "card_changed":
        read.cards.push(frame.card);
        break;
      case "cards_changed":
        read.cards.push(...frame.cards);
        break;
      case "group_rollups":
        // the rows under the page's cards
        this.rows(frame);
        break;
      case "card_page":
        read.finish({ cards: read.cards, pages: frame.pages }, true);
        break;
      default:
        read.finish(new Error(frame.type === "error" ? frame.message : "Unexpected project page frame"), true);
    }
    return true;
  }

  /** A live frame for this card is newer than an answer still arriving. */
  dropCard(id: string, nodeId?: string) {
    for (const read of this.reads.values()) {
      if (read.cards.length) read.cards = read.cards.filter(card => card.id !== id || card.machine?.nodeId !== nodeId);
    }
  }

  /** A machine, or without one every machine, starts over: the cards received so far belong to its old copy. */
  dropMachine(nodeId?: string) {
    for (const read of this.reads.values()) read.cards = nodeId === undefined ? [] : read.cards.filter(card => card.machine?.nodeId !== nodeId);
  }

  cancel(unsubscribe: boolean) {
    for (const read of this.reads.values()) read.finish(new Error("Project page invalidated"), unsubscribe);
  }
}
