import { exchange, requireReply } from "./renderer-transport";

export type HistoryStatus = {
  kind: "status";
  available: boolean;
  enabled: boolean;
  days: number;
  pending: boolean;
  reconcile?: boolean;
  notice?: string | null;
};
export type HistoryEntry = {
  id: string;
  sql: string;
  mode: "statement" | "script";
  outcome: string;
  created: number;
};
type HistoryPage = { kind: "page"; entries: HistoryEntry[]; next: string | null };
type HistoryCommand = { op: "status" | "clear" | "clearAll" } |
  { op: "policy"; enabled: boolean; days: number } |
  { op: "page"; search: string; before: string | null } |
  { op: "delete"; id: string } |
  { op: "read"; id: string };

const decoder = new TextDecoder("utf-8", { fatal: true });
const encoder = new TextEncoder();

export function exceedsHistoryLimit(sql: string) {
  return encoder.encode(sql).length > 4096;
}

export async function historyStatus(command: Exclude<HistoryCommand, { op: "page" | "read" }>): Promise<HistoryStatus> {
  const reply = await requestHistory(command);
  if (reply.kind !== "status") throw new Error("protocol");
  return reply;
}

export async function historyPage(search: string, before: string | null): Promise<HistoryPage> {
  const reply = await requestHistory({ op: "page", search, before });
  if (reply.kind !== "page") throw new Error("protocol");
  return reply;
}

export async function historyEntry(id: string): Promise<HistoryEntry> {
  const reply = await requestHistory({ op: "read", id });
  if (reply.kind !== "entry") throw new Error("protocol");
  return reply.entry;
}

type HistoryReply = HistoryStatus | HistoryPage | { kind: "entry"; entry: HistoryEntry };

async function requestHistory(command: HistoryCommand): Promise<HistoryReply> {
  const reply = requireReply(await exchange(20, 0n, 0n, command));
  if (reply.tag !== 14) throw new Error("protocol");
  return JSON.parse(decoder.decode(reply.body)) as HistoryReply;
}
