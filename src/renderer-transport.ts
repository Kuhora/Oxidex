import type { TransactionState } from "./ipc/results";

const frameLimit = 262144;
const fieldsSize = 8;
const headerSize = fieldsSize + 32;
const eventLimit = 16 * 1024 * 1024;
const decoder = new TextDecoder("utf-8", { fatal: true });
const encoder = new TextEncoder();

type SharedBufferEvent = Event & { additionalData: unknown; getBuffer(): ArrayBuffer };
type WebViewWindow = Window & { chrome?: { webview?: EventTarget } };
type Frame = { tag: number; body: Uint8Array<ArrayBuffer> };

const delay = (ms: number) => new Promise<void>((resolve) => window.setTimeout(resolve, ms));

let request: ArrayBuffer | undefined;
let reply: ArrayBuffer | undefined;
let sequence = 0;
let pending = false;
let failed = false;
let heartbeat: number | undefined;
let policy: { readOnly: boolean; production: boolean; mysql: boolean; mongo: boolean } | undefined;

export class TransportLost extends Error {
  constructor() { super("Database transport lost"); }
}

export function loseTransport() {
  if (failed) return;
  failed = true;
  window.clearInterval(heartbeat);
  window.dispatchEvent(new Event("oxidex-renderer-lost"));
}

(window as WebViewWindow).chrome?.webview?.addEventListener("sharedbufferreceived", (event) => {
  const shared = event as SharedBufferEvent;
  if (shared.additionalData !== "oxidex-request" && shared.additionalData !== "oxidex-reply") return;
  const buffer = shared.getBuffer();
  if (buffer.byteLength !== frameLimit + headerSize || (shared.additionalData === "oxidex-request" ? request : reply)) {
    loseTransport();
    return;
  }
  if (shared.additionalData === "oxidex-request") request = buffer;
  else reply = buffer;
  if (request && reply) {
    void checkPolicy().then(() => {
      if (failed) return;
      heartbeat = window.setInterval(() => {
        if (!pending) void checkPolicy().catch(loseTransport);
      }, 1_000);
      window.dispatchEvent(new Event("oxidex-renderer-ready"));
    }).catch(loseTransport);
  }
});

async function checkPolicy() {
  const frame = requireReply(await exchange(0));
  const flags = frame.body[0];
  if (frame.tag !== 4 || frame.body.length !== 1 || flags > 15 || ((flags & 8) && (flags & 5) !== 1)) throw new TransportLost();
  const next = { readOnly: Boolean(flags & 1), production: Boolean(flags & 2), mysql: Boolean(flags & 4), mongo: Boolean(flags & 8) };
  if (policy && (policy.readOnly !== next.readOnly || policy.production !== next.production || policy.mysql !== next.mysql || policy.mongo !== next.mongo)) throw new TransportLost();
  policy = next;
}

export function rendererPolicy() {
  return rendererReady() ? policy : undefined;
}

export function rendererReady() {
  return Boolean(policy && !failed);
}

export async function exchange(kind: number, session?: bigint, query = 0n, value?: unknown): Promise<Frame> {
  if (!request || !reply || failed) throw new TransportLost();
  const deadline = performance.now() + 10_000;
  while (pending) {
    if (failed) throw new TransportLost();
    if (performance.now() >= deadline) throw new Error("busy");
    await delay(10);
  }
  const payload = value === undefined ? new Uint8Array() : encoder.encode(JSON.stringify(value));
  const size = session === undefined ? 1 : 33 + payload.length;
  if (size > frameLimit) throw new Error("limitExceeded");
  const current = ++sequence;
  if (current >= 0xffffffff) {
    loseTransport();
    throw new TransportLost();
  }
  pending = true;
  const record = new Uint8Array(fieldsSize + size);
  const bytes = record.subarray(fieldsSize);
  try {
    bytes[0] = kind;
    if (session !== undefined) {
      const fields = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
      fields.setBigUint64(17, session);
      fields.setBigUint64(25, query);
      bytes.set(payload, 33);
    }
    const fields = new DataView(record.buffer);
    fields.setUint32(0, current, true);
    fields.setUint32(4, size, true);
    const digest = new Uint8Array(await crypto.subtle.digest("SHA-256", record));
    new Uint8Array(request, headerSize, size).set(bytes);
    new Uint8Array(request, fieldsSize, digest.length).set(digest);
    new DataView(request).setUint32(4, size, true);
    Atomics.store(new Uint32Array(request, 0, 1), 0, current);
    const header = new DataView(reply);
    const published = new Uint32Array(reply, 0, 1);
    for (;;) {
      if (performance.now() >= deadline) throw new Error("transport");
      if (Atomics.load(published, 0) === current) {
        const length = header.getUint32(4, true);
        if (length >= 9 && length <= frameLimit) {
          const checksum = new Uint8Array(reply, fieldsSize, 32).slice();
          const snapshot = new Uint8Array(fieldsSize + length);
          snapshot.set(new Uint8Array(reply, 0, fieldsSize));
          snapshot.set(new Uint8Array(reply, headerSize, length), fieldsSize);
          const data = new DataView(snapshot.buffer);
          if (data.getUint32(0, true) === current && data.getUint32(4, true) === length &&
              data.getBigUint64(fieldsSize) === BigInt(current) &&
              Atomics.load(published, 0) === current && header.getUint32(4, true) === length) {
            const observed = new Uint8Array(await crypto.subtle.digest("SHA-256", snapshot));
            if (observed.every((byte, i) => byte === checksum[i])) {
              return { tag: snapshot[fieldsSize + 8], body: snapshot.subarray(fieldsSize + 9) };
            }
          }
        }
      }
      await delay(10);
    }
  } catch {
    loseTransport();
    throw new TransportLost();
  } finally {
    record.fill(0);
    if (request.byteLength >= headerSize + size) new Uint8Array(request, headerSize, size).fill(0);
    pending = false;
  }
}

export function requireReply(frame: Frame) {
  if (frame.tag === 9) throw new Error(JSON.parse(decoder.decode(frame.body)) as string);
  return frame;
}

export const transactionCodes = { Begin: 1n, Commit: 2n, Rollback: 3n };
export type TransactionCommand = keyof typeof transactionCodes;
const transactionStates: readonly TransactionState[] = ["unknown", "idle", "inTransaction", "failedTransaction"];

export async function observeTransaction(session: bigint) {
  const reply = requireReply(await exchange(16, session));
  const state = transactionStates[reply.body[0]];
  if (reply.tag !== 14 || reply.body.length !== 1 || !state) throw new Error("protocol");
  return state;
}

export async function consume(
  session: bigint, query: bigint, paused: () => boolean, abandoned: () => boolean,
  event: (text: string | undefined, bytes: number) => void, terminal: (text: string) => void,
  charge?: (bytes: number) => boolean,
) {
  let staged: Uint8Array | undefined;
  let nextOffset = 0;
  let eventId = 0n;
  let reported = false;
  const report = async () => {
    const frame = requireReply(await exchange(5, session, query));
    if (frame.tag === 10) {
      charge?.(frame.body.byteLength);
      terminal(decoder.decode(frame.body));
      return true;
    }
    if (frame.tag !== 4) throw new Error("protocol");
    return false;
  };
  while (!abandoned()) {
    if (paused()) {
      if (!reported) reported = await report();
      await delay(100);
      continue;
    }
    const { tag, body } = requireReply(await exchange(4, session, query));
    if (tag === 7 && !staged) break;
    if (tag === 4) { await delay(15); continue; }
    if (tag === 8 && !staged) {
      if (!charge || charge(body.byteLength)) event(decoder.decode(body), body.byteLength);
      continue;
    }
    if (tag === 6 && !staged) { event(undefined, 0); continue; }
    if (tag !== 11 || body.length <= 16) throw new Error("protocol");
    const fields = new DataView(body.buffer, body.byteOffset, body.byteLength);
    const id = fields.getBigUint64(0);
    const offset = fields.getUint32(8);
    const total = fields.getUint32(12);
    if (!staged) {
      if (offset !== 0 || id <= eventId || total === 0 || total > eventLimit) throw new Error("protocol");
      if (charge && !charge(total)) continue;
      staged = new Uint8Array(total);
      eventId = id;
      nextOffset = 0;
    }
    const chunk = body.subarray(16);
    if (eventId !== id || offset !== nextOffset || total !== staged.length || offset + chunk.length > total) {
      throw new Error("protocol");
    }
    staged.set(chunk, offset);
    nextOffset += chunk.length;
    if (nextOffset === total) {
      event(decoder.decode(staged), staged.byteLength);
      staged = undefined;
    }
  }
  if (abandoned()) requireReply(await exchange(8, session, query));
  const deadline = performance.now() + 10_000;
  while (!await report()) {
    if (performance.now() >= deadline) {
      loseTransport();
      throw new TransportLost();
    }
    await delay(20);
  }
}
