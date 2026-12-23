import { useEffect, useMemo, useRef, useState } from "react";
import { catalogCandidates, catalogDatabase, catalogKey, catalogLimits, catalogPage, retainCatalogPage, roots } from "../catalog-model";
import type { CatalogAddress, CatalogCache } from "../catalog-model";
import type { ExecutionEvent, Field, TerminalReport } from "../ipc/results";
import { consume, exchange, rendererReady, requireReply } from "../renderer-transport";
import { emptyResults, receiveResult } from "../result-model";
import type { ResultSet } from "../result-model";

const tick = () => new Promise<void>((resolve) => window.setTimeout(resolve, 50));
const opcodes = { schemas: 11, relations: 12, columns: 13, keys: 14 };
const messages: Record<string, string> = {
  busy: "Metadata is temporarily unavailable. Try again when an operation finishes.",
  limitExceeded: "Metadata is temporarily unavailable. The connection or request limit was reached.",
  catalogEncoding: "A catalog label could not be decoded.",
  catalogProtocol: "The catalog reply could not be verified.",
  catalogRetired: "Metadata session ended. Disconnect it before loading again.",
  unauthorized: "Metadata authorization lost. Session cleanup is unconfirmed.",
  cleanupUnconfirmed: "Metadata session cleanup is unconfirmed.",
  readOnlyRoleRequired: "Restricted PostgreSQL login required.",
  tls: "PostgreSQL TLS verification failed.",
  authentication: "PostgreSQL authentication failed.",
  recordsDenied: "PostgreSQL denied access to the table records.",
  recordsIncomplete: "The page exceeded the result limits or could not be delivered in full.",
  unsupported: "The table or its pagination order is no longer available. Refresh the Explorer and try again.",
  recordsFailed: "The records could not be loaded.",
};

type Table = { schema: string; name: string; relation: number };
type Records = Table & { index: number; set?: ResultSet; ordered?: boolean; next?: boolean };
export const recordsPageSize = 32;

function identity(reply: ReturnType<typeof requireReply>, tag: number) {
  if (reply.tag !== tag || reply.body.length !== 8) throw new Error("catalogProtocol");
  const id = new DataView(reply.body.buffer, reply.body.byteOffset, 8).getBigUint64(0);
  if (id === 0n) throw new Error("catalogProtocol");
  return id;
}

async function waitForState(id: bigint, pending: number, expected: number) {
  const deadline = performance.now() + 10_000;
  do {
    const reply = requireReply(await exchange(2, id));
    const state = reply.body[0];
    if (reply.tag !== 2 || reply.body.length !== 1 || state > 4) throw new Error("catalogProtocol");
    if (state === expected) return;
    if (state !== pending) throw new Error("catalogRetired");
    await tick();
  } while (performance.now() < deadline);
  throw new Error(expected === 4 ? "cleanupUnconfirmed" : "timeout");
}

async function closeSession(id: bigint) {
  const reply = requireReply(await exchange(7, id));
  if (reply.tag !== 5 || reply.body.length) throw new Error("cleanupUnconfirmed");
  await waitForState(id, 3, 4);
}

async function readPage(id: bigint, opcode: number, scope: number, after: number, stale: () => boolean) {
  const query = identity(requireReply(await exchange(opcode, id, (BigInt(scope) << 32n) | BigInt(after))), 3);
  let bytesRead = 0;
  let terminal: TerminalReport | undefined;
  const rows: Field[][] = [];
  const valid = (event: ExecutionEvent) => event.queryId === query.toString() && event.requestId === "1";
  let incomplete = false;
  await consume(id, query, () => false, () => stale() || incomplete, (text, bytes) => {
    bytesRead += bytes;
    if (!text || bytesRead > catalogLimits.bytesPerReply) { incomplete = true; return; }
    let event: ExecutionEvent;
    try { event = JSON.parse(text) as ExecutionEvent; } catch { incomplete = true; return; }
    if (!valid(event)) { incomplete = true; return; }
    const kind = event.kind;
    if (typeof kind === "object" && "batch" in kind) {
      if (kind.batch.command !== "0" || rows.length + kind.batch.rows.length > catalogLimits.page + 1) {
        incomplete = true;
        return;
      }
      rows.push(...kind.batch.rows);
    } else if (kind === "encodingChanged" || (typeof kind === "object" && ("truncated" in kind || "outputOmitted" in kind))) {
      incomplete = true;
    }
  }, (text) => { terminal = JSON.parse(text) as TerminalReport; });
  if (stale()) return [];
  const status = terminal?.event.kind;
  if (typeof status === "object" && "terminal" in status && status.terminal.report.session === "retired") throw new Error("catalogRetired");
  if (incomplete || !terminal?.deliveryComplete || !valid(terminal.event)
    || typeof status !== "object" || !("terminal" in status) || status.terminal.outcome !== "succeeded") {
    throw new Error("catalogProtocol");
  }
  return rows;
}

async function readRecords(id: bigint, relation: number, index: number, stale: () => boolean) {
  const query = identity(requireReply(await exchange(15, id, (BigInt(relation) << 32n) | BigInt(index))), 3);
  let results = emptyResults();
  let terminal: TerminalReport | undefined;
  await consume(id, query, () => false, stale, (text, bytes) => {
    results = receiveResult(results, text, bytes, query);
  }, (text) => { terminal = JSON.parse(text) as TerminalReport; });
  if (stale()) return;
  const status = terminal?.event.kind;
  if (!terminal || terminal.event.queryId !== query.toString() || terminal.event.requestId !== "1"
    || typeof status !== "object" || !("terminal" in status)) throw new Error("catalogProtocol");
  const { report, outcome } = status.terminal;
  if (report.session === "retired") throw new Error("catalogRetired");
  if (report.sqlstate === "42501") throw new Error("recordsDenied");
  if (typeof outcome === "object" && "failed" in outcome && outcome.failed === "unsupported") throw new Error("unsupported");
  if (outcome !== "succeeded") throw new Error("recordsFailed");
  const set = results.sets[0];
  if (!terminal.deliveryComplete || results.localLimit || results.omitted || set?.truncated) throw new Error("recordsIncomplete");
  const marker = set?.columns.at(-1)?.name;
  const ordered = marker === "__oxidex_ordered";
  if (!set || results.sets.length !== 1 || (!ordered && (marker !== "__oxidex_preview" || index !== 0))
    || set.rows.length > recordsPageSize + Number(ordered)) throw new Error("catalogProtocol");
  return {
    ordered, next: ordered && set.rows.length > recordsPageSize && index < 0xffffffff,
    set: { ...set, columns: set.columns.slice(0, -1), rows: set.rows.slice(0, recordsPageSize).map((row) => row.slice(0, -1)) },
  };
}

export function useCatalog() {
  const [database, setDatabase] = useState<string>();
  const [connected, setConnected] = useState(false);
  const [loading, setLoading] = useState<string>();
  const [problem, setProblem] = useState("");
  const [cache, setCache] = useState<CatalogCache>({});
  const [records, setRecords] = useState<Records>();
  const recordsGeneration = useRef(0);
  const pages = useRef<CatalogCache>({});
  const session = useRef<bigint | undefined>(undefined);
  const generation = useRef(0);
  const active = useRef(false);

  function invalidate() {
    generation.current++;
    pages.current = {};
    setCache(pages.current);
    setDatabase(undefined);
    closeRecords();
  }

  useEffect(() => {
    const loss = () => { invalidate(); setProblem(messages.unauthorized); };
    window.addEventListener("oxidex-renderer-lost", loss);
    return () => { window.removeEventListener("oxidex-renderer-lost", loss); generation.current++; };
  }, []);

  function run(label: string, operation: (epoch: number) => Promise<void>) {
    if (active.current || !rendererReady()) return;
    active.current = true;
    const epoch = generation.current;
    setLoading(label);
    setProblem("");
    void operation(epoch).catch((error: unknown) => {
      if (epoch !== generation.current) return;
      const code = error instanceof Error ? error.message : "unavailable";
      if (["unauthorized", "catalogRetired", "catalogProtocol", "cleanupUnconfirmed"].includes(code)) invalidate();
      setProblem(messages[code] ?? "The catalog request failed. Try loading the objects again.");
    }).finally(() => {
      setLoading(undefined);
      active.current = false;
    });
  }

  async function fetchPage(address: CatalogAddress, id: bigint, epoch: number) {
    const key = catalogKey(address);
    const existing = pages.current[key];
    if ((existing && existing.next === undefined) || epoch !== generation.current) return;
    const after = existing?.next ?? 0;
    const rows = await readPage(id, opcodes[address.kind], address.scope, after, () => epoch !== generation.current);
    if (epoch !== generation.current) return;
    const page = catalogPage(address.kind, rows, after);
    const retained = retainCatalogPage(pages.current, address, page);
    pages.current = retained.cache;
    setCache(pages.current);
    if (retained.evicted) setProblem("Older pages left the Explorer cache. Refresh to browse from the beginning.");
  }

  function refresh() {
    if (active.current || !rendererReady()) return;
    invalidate();
    run(catalogKey(roots), async (epoch) => {
      let id = session.current;
      if (!id) {
        id = identity(requireReply(await exchange(9)), 1);
        session.current = id;
        setConnected(true);
        try {
          await waitForState(id, 1, 2);
        } catch (error) {
          if (epoch === generation.current && rendererReady()) {
            await closeSession(id);
            session.current = undefined;
            setConnected(false);
          }
          throw error;
        }
      }
      const rows = await readPage(id, 10, 0, 0, () => epoch !== generation.current);
      if (epoch !== generation.current) return;
      setDatabase(catalogDatabase(rows));
      await fetchPage(roots, id, epoch);
    });
  }

  function disconnect() {
    if (active.current) return;
    const id = session.current;
    if (!id) return;
    invalidate();
    run("disconnect", async () => {
      await closeSession(id);
      session.current = undefined;
      setConnected(false);
    });
  }

  function load(address: CatalogAddress) {
    const id = session.current;
    if (id && database) run(catalogKey(address), (epoch) => fetchPage(address, id, epoch));
  }

  function closeRecords() {
    recordsGeneration.current++;
    setRecords(undefined);
  }

  function browse(table: Table, index = 0) {
    const id = session.current;
    if (active.current || !id || !database || !rendererReady()) return;
    const selection = ++recordsGeneration.current;
    const target = { schema: table.schema, name: table.name, relation: table.relation, index };
    setRecords(target);
    run("records", async (epoch) => {
      const page = await readRecords(id, table.relation, index, () => epoch !== generation.current);
      if (page && epoch === generation.current && selection === recordsGeneration.current) setRecords({ ...target, ...page });
    });
  }

  const candidates = useMemo(() => catalogCandidates(cache), [cache]);
  return { database, connected, loading, problem, cache, candidates, refresh, disconnect, load, records, browse, closeRecords };
}
