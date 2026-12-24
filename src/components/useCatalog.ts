import { useEffect, useMemo, useRef, useState } from "react";
import { catalogCandidates, catalogDatabase, catalogKey, catalogLimits, catalogPage, catalogText, retainCatalogPage, roots } from "../catalog-model";
import type { CatalogAddress, CatalogCache, CatalogPage } from "../catalog-model";
import type { Column, ExecutionEvent, Field, TerminalReport, TransactionState } from "../ipc/results";
import { consume, exchange, observeTransaction, rendererPolicy, rendererReady, requireReply, transactionCodes, TransportLost } from "../renderer-transport";
import type { TransactionCommand } from "../renderer-transport";
import { useErDiagram } from "./useErDiagram";
import { loadPostgresGraph } from "../er-postgres";
import { readErPage } from "../er-transport";
import { emptyResults, receiveResult } from "../result-model";
import type { ResultSet } from "../result-model";

const tick = () => new Promise<void>((resolve) => window.setTimeout(resolve, 50));
const opcodes = { schemas: 11, relations: 12, columns: 13, keys: 14, indexes: 19 };
const messages: Record<string, string> = {
  designBusy: "Finish the Explorer transaction or reconnect before creating a table.",
  alterUnknown: "Table change outcome unknown. Reconnect and check the database before retrying.",
  importUnknown: "CSV import outcome unknown. Disconnect and check the table before retrying.",
  designUnknown: "Table creation outcome unknown. Reconnect and check the database before retrying.",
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
  editUnknown: "Record transaction outcome unknown. Reconnect and check the database before retrying.",
  invalidParameters: "The value cannot be sent to PostgreSQL without loss.",
  invalidInput: "The record or transaction state has changed. Check the Explorer session before retrying.",
};

type ColumnTarget = { number: number; column: string };
type KeyColumn = { name: string; number: number };
export type KeyPlan = { name: string; columns: KeyColumn[]; reference?: {
  schema: string; table: string; relation: number; columns: KeyColumn[]; onDelete: string; onUpdate: string;
} };
type AlterPlan = { schema: string; name: string; relation: number; change:
  | { createIndex: { name: string; unique: boolean; columns: (KeyColumn & { descending: boolean })[] } }
  | { dropIndex: { name: string; index: number; confirmation: string } }
  | { addKey: KeyPlan }
  | { dropTable: { confirmation: string } }
  | { dropColumn: ColumnTarget & { confirmation: string } }
  | { renameTable: { to: string } }
  | { addColumn: { name: string; kind: string; nullable: boolean } }
  | { renameColumn: ColumnTarget & { to: string } }
  | { setNullable: ColumnTarget & { nullable: boolean } }
};
export type TablePlan = AlterPlan | { schema: string; name: string; columns: { name: string; kind: string; primary: boolean; nullable: boolean }[] };
type Table = { schema: string; name: string; relation: number };
type Version = { token: string; columns: number[] };
type Records = Table & { index: number; set?: ResultSet; ordered?: boolean; next?: boolean; columns?: Column[]; versions?: (Version | undefined)[] };
export type RecordChange = { column: number; version: string; value: string | null };
export const recordsPageSize = 32;

export function identity(reply: ReturnType<typeof requireReply>, tag: number) {
  if (reply.tag !== tag || reply.body.length !== 8) throw new Error("catalogProtocol");
  const id = new DataView(reply.body.buffer, reply.body.byteOffset, 8).getBigUint64(0);
  if (id === 0n) throw new Error("catalogProtocol");
  return id;
}

export async function waitForState(id: bigint, pending: number, expected: number) {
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

export async function closeSession(id: bigint) {
  const reply = requireReply(await exchange(7, id));
  if (reply.tag !== 5 || reply.body.length) throw new Error("cleanupUnconfirmed");
  await waitForState(id, 3, 4);
}

export async function readPage(id: bigint, opcode: number, scope: number, after: number, stale: () => boolean, value?: unknown) {
  const query = identity(requireReply(await exchange(opcode, id, (BigInt(scope) << 32n) | BigInt(after), value)), 3);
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

async function collectRecords(id: bigint, query: bigint, stale: () => boolean) {
  let results = emptyResults();
  let terminal: TerminalReport | undefined;
  let columns: Column[] | undefined;
  await consume(id, query, () => false, stale, (text, bytes) => {
    results = receiveResult(results, text, bytes, query);
    if (text && !columns) {
      const { kind } = JSON.parse(text) as ExecutionEvent;
      if (typeof kind === "object" && "described" in kind && "statement" in kind.described.columns) {
        columns = kind.described.columns.statement;
      }
    }
  }, (text) => { terminal = JSON.parse(text) as TerminalReport; });
  if (stale()) return;
  const status = terminal?.event.kind;
  if (!terminal || terminal.event.queryId !== query.toString() || terminal.event.requestId !== "1"
    || typeof status !== "object" || !("terminal" in status)) throw new Error("catalogProtocol");
  return { results, terminal, status: status.terminal, columns };
}

function recordVersion(field: Field): Version | undefined {
  try {
    const token = catalogText(field, 8192);
    if (new TextEncoder().encode(token).length > 8192) return;
    const columns: unknown = JSON.parse(token)[3];
    if (Array.isArray(columns) && columns.every((id) => Number.isInteger(id) && id > 0)) return { token, columns };
  } catch { /* An unavailable version leaves the row read-only. */ }
}

async function readRecords(id: bigint, relation: number, index: number, stale: () => boolean) {
  const query = identity(requireReply(await exchange(15, id, (BigInt(relation) << 32n) | BigInt(index))), 3);
  const reply = await collectRecords(id, query, stale);
  if (!reply) return;
  const { results, terminal, columns, status: { report, outcome } } = reply;
  if (report.session === "retired") throw new Error("catalogRetired");
  if (report.sqlstate === "42501") throw new Error("recordsDenied");
  if (typeof outcome === "object" && "failed" in outcome && outcome.failed === "unsupported") throw new Error("unsupported");
  if (outcome !== "succeeded") throw new Error("recordsFailed");
  const set = results.sets[0];
  if (!terminal.deliveryComplete || results.localLimit || results.omitted || set?.truncated) throw new Error("recordsIncomplete");
  const marker = set?.columns.at(-1)?.name;
  const ordered = marker === "__oxidex_ordered";
  if (!set || !columns || set.columns.at(-2)?.name !== "__oxidex_version"
    || results.sets.length !== 1 || (!ordered && (marker !== "__oxidex_preview" || index !== 0))
    || set.rows.length > recordsPageSize + Number(ordered)) throw new Error("catalogProtocol");
  const rows = set.rows.slice(0, recordsPageSize);
  return {
    ordered, next: ordered && set.rows.length > recordsPageSize && index < 0xffffffff,
    columns: columns.slice(0, -2), versions: rows.map((row) => recordVersion(row.at(-2) ?? null)),
    set: { ...set, columns: set.columns.slice(0, -2), rows: rows.map((row) => row.slice(0, -2)) },
  };
}

export function useCatalog() {
  const er = useErDiagram();
  const [database, setDatabase] = useState<string>();
  const [connected, setConnected] = useState(false);
  const [loading, setLoading] = useState<string>();
  const [problem, setProblem] = useState("");
  const [cache, setCache] = useState<CatalogCache>({});
  const [records, setRecords] = useState<Records>();
  const [recordsTransaction, setRecordsTransaction] = useState<TransactionState>("unknown");
  const [recordsNotice, setRecordsNotice] = useState("");
  const [editPending, setEditPending] = useState(false);
  const recordCommandActive = useRef(false);
  const [designNotice, setDesignNotice] = useState("");
  const pendingDesign = useRef("");
  const [transferNotice, setTransferNotice] = useState("");
  const [csvCleanupPending, setCsvCleanupPending] = useState(false);
  const pendingImport = useRef(false);
  const [unknownNotice, setUnknownNotice] = useState("");
  const outcomeUnknown = Boolean(unknownNotice);
  const recordsGeneration = useRef(0);
  const pages = useRef<CatalogCache>({});
  const session = useRef<bigint | undefined>(undefined);
  const generation = useRef(0);
  const active = useRef(false);

  function invalidate() {
    er.close();
    generation.current++;
    pages.current = {};
    setCache(pages.current);
    setDatabase(undefined);
    recordsGeneration.current++;
    setRecords(undefined);
    setRecordsTransaction("unknown");
    setEditPending(false);
  }

  useEffect(() => {
    const loss = () => {
      if (pendingDesign.current) setUnknownNotice(pendingDesign.current);
      if (pendingImport.current) setUnknownNotice(messages.importUnknown);
      if (recordCommandActive.current) setUnknownNotice(messages.editUnknown);
      invalidate();
      setProblem(messages.unauthorized);
    };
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
      if (["unauthorized", "catalogRetired", "catalogProtocol", "graphProtocol", "cleanupUnconfirmed"].includes(code)) invalidate();
      if (label === "disconnect" && csvCleanupPending) {
        setProblem("Explorer cleanup could not be confirmed. Restart Oxidex before reconnecting.");
        return;
      }
      setProblem(label === "design" && code === "invalidInput" ? "Check names, key columns and the Explorer transaction, then preview again." : messages[code] ?? "The catalog request failed. Try loading the objects again.");
    }).finally(() => {
      setLoading(undefined);
      active.current = false;
    });
  }

  async function readCatalogPage(address: CatalogAddress, id: bigint, epoch: number, after: number) {
    const rows = await readPage(id, opcodes[address.kind], address.scope, after, () => epoch !== generation.current);
    if (epoch === generation.current) return catalogPage(address.kind, rows, after);
  }

  function loadOptions(address: CatalogAddress, after: number, accept: (page: CatalogPage) => void) {
    const id = session.current;
    if (!id || !database || outcomeUnknown) return;
    run("keyOptions", async (epoch) => {
      const page = await readCatalogPage(address, id, epoch, after);
      if (page && epoch === generation.current) accept(page);
    });
  }

  async function fetchPage(address: CatalogAddress, id: bigint, epoch: number) {
    const key = catalogKey(address);
    const existing = pages.current[key];
    if ((existing && existing.next === undefined) || epoch !== generation.current) return;
    const page = await readCatalogPage(address, id, epoch, existing?.next ?? 0);
    if (!page || epoch !== generation.current) return;
    const retained = retainCatalogPage(pages.current, address, page);
    pages.current = retained.cache;
    setCache(pages.current);
    if (retained.evicted) setProblem("Older pages left the Explorer cache. Refresh to browse from the beginning.");
  }

  function refresh() {
    if (outcomeUnknown || csvCleanupPending || active.current || !rendererReady()) return;
    setDesignNotice("");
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
      setUnknownNotice("");
      setDesignNotice("");
      if (!csvCleanupPending) setTransferNotice("");
      setCsvCleanupPending(false);
      session.current = undefined;
      setConnected(false);
    });
  }

  function loadEr(schema: string, oid: number) {
    const id = session.current;
    if (!id || !database || outcomeUnknown || csvCleanupPending || active.current || records
      || recordsTransaction === "inTransaction" || recordsTransaction === "failedTransaction") return;
    run("er", async epoch => {
      await er.load({ backend: "postgresql", database, schema }, () => epoch !== generation.current, async stale => {
        if (await observeTransaction(id) !== "idle") throw new Error("designBusy");
        return loadPostgresGraph({ backend: "postgresql", database, schema }, oid, async (opcode, scope, after, charge) => {
          if (stale()) throw new Error("graphCancelled");
          const rows = await readErPage(id, opcode, scope, after, stale, charge);
          if (stale()) throw new Error("graphCancelled");
          return rows;
        });
      });
    });
  }

  function load(address: CatalogAddress) {
    const id = session.current;
    if (id && database) run(catalogKey(address), (epoch) => fetchPage(address, id, epoch));
  }

  function transferCsv(table: Table, importing: boolean) {
    const id = session.current;
    if (!id || !database || active.current || outcomeUnknown
      || (importing && rendererPolicy()?.readOnly !== false)
      || recordsTransaction === "inTransaction" || recordsTransaction === "failedTransaction") return;
    run("csv", async (epoch) => {
      pendingImport.current = importing;
      setTransferNotice(importing ? "Importing CSV…" : "Exporting CSV…");
      try {
        const mode = (BigInt(table.relation) << 1n) | BigInt(importing);
        const started = requireReply(await exchange(21, id, mode));
        if (started.tag !== 16 || started.body.length) throw new Error("catalogProtocol");
        while (epoch === generation.current) {
          const reply = await exchange(22, id).then(requireReply).catch((error: unknown) => {
            if (error instanceof Error && error.message === "busy") return undefined;
            throw error;
          });
          if (!reply) {
            await tick();
            continue;
          }
          if (epoch !== generation.current) return;
          if (reply.tag === 4 && !reply.body.length) {
            await tick();
            continue;
          }
          if (reply.tag !== 18 || !reply.body.length || reply.body.length > 128) throw new Error("catalogProtocol");
          let completion: unknown;
          try {
            completion = JSON.parse(new TextDecoder().decode(reply.body));
          } catch {
            throw new Error("catalogProtocol");
          }
          if (!completion || typeof completion !== "object" || !("result" in completion)
            || !("retired" in completion) || typeof completion.retired !== "boolean") throw new Error("catalogProtocol");
          const { result: status, retired } = completion;
          pendingImport.current = false;
          if (status === "complete") {
            setTransferNotice(importing ? "CSV imported." : "CSV exported.");
            if (importing && records?.relation === table.relation) {
              recordsGeneration.current++;
              setRecords(undefined);
            }
          } else {
            setTransferNotice("");
            if (status === "cancelled") return;
            if (status === "unknown" && importing) {
              invalidate();
              setUnknownNotice(messages.importUnknown);
              return;
            } else if (status === "interrupted" || status === "unknown") {
              setProblem("CSV transfer interrupted. Connect the Explorer to try again.");
            } else if (status === "fileError") {
              setProblem("Could not use the CSV file. For export, choose a new file name in a writable folder.");
            } else if (status === "unsupported") {
              setProblem("CSV transfer does not support this table, column type, or record size.");
            } else if (status === "rejected") {
              setProblem(importing ? "PostgreSQL rejected the CSV import. Check permissions and table constraints."
                : "PostgreSQL rejected the CSV export. Check table permissions.");
            } else if (typeof status === "object" && status && "input" in status && importing) {
              const input = status.input;
              if (typeof input !== "object" || !input || !("record" in input) || !("line" in input) || !("column" in input)
                || typeof input.record !== "number" || typeof input.line !== "number" || typeof input.column !== "number"
                || !Number.isSafeInteger(input.record) || !Number.isSafeInteger(input.line) || !Number.isSafeInteger(input.column)
                || input.record < 1 || input.line < 1 || input.column < 1) throw new Error("catalogProtocol");
              setProblem(`Invalid CSV data on line ${input.line}, column ${input.column} (record ${input.record}). No rows were imported.`);
            } else {
              pendingImport.current = importing;
              throw new Error("catalogProtocol");
            }
          }
          if (retired) {
            try {
              await closeSession(id);
              session.current = undefined;
              setConnected(false);
              if (status === "complete") {
                setTransferNotice(notice => notice + " Load the database to reconnect.");
              }
            } catch {
              setCsvCleanupPending(true);
              setProblem(current => [current, "Use Disconnect Explorer to retry cleanup. If it still fails, restart Oxidex."].filter(Boolean).join(" "));
            }
            invalidate();
          }
          return;
        }
      } catch (error) {
        setTransferNotice("");
        if (pendingImport.current && (error instanceof TransportLost
          || (error instanceof Error && error.message === "catalogProtocol"))) {
          invalidate();
          setUnknownNotice(messages.importUnknown);
          return;
        }
        throw error;
      } finally {
        pendingImport.current = false;
      }
    });
  }

  function closeRecords() {
    if (recordsTransaction === "inTransaction" || recordsTransaction === "failedTransaction" || active.current) return;
    if (outcomeUnknown) {
      invalidate();
      return;
    }
    recordsGeneration.current++;
    setRecords(undefined);
  }

  function browse(table: Table, index = 0) {
    const id = session.current;
    if (active.current || !id || !database || !rendererReady()
      || recordsTransaction === "inTransaction" || recordsTransaction === "failedTransaction") return;
    const selection = ++recordsGeneration.current;
    const target = { schema: table.schema, name: table.name, relation: table.relation, index };
    if (!records) setRecords(target);
    setRecordsNotice("");
    run("records", async (epoch) => {
      const page = await readRecords(id, table.relation, index, () => epoch !== generation.current);
      if (page && epoch === generation.current && selection === recordsGeneration.current) {
        if (await observeTransaction(id) !== "idle") throw new Error("catalogProtocol");
        if (epoch !== generation.current || selection !== recordsGeneration.current) return;
        setRecords({ ...target, ...page });
        setRecordsTransaction("idle");
      }
    });
  }

  function changeRecords(command: TransactionCommand | RecordChange) {
    const id = session.current;
    if (!id || !records || rendererPolicy()?.readOnly || active.current || recordsTransaction === "unknown") return;
    const editing = typeof command !== "string";
    if (editing && (recordsTransaction !== "inTransaction" || editPending)) return;
    run("recordCommand", async (epoch) => {
      recordCommandActive.current = true;
      setRecordsNotice("");
      let accepted = false;
      try {
        const frame = requireReply(await (editing ? exchange(17, id, BigInt(records.relation), command) :
          exchange(16, id, transactionCodes[command])));
        accepted = true;
        const query = identity(frame, 3);
        const reply = await collectRecords(id, query, () => epoch !== generation.current);
        if (!reply) return;
        const { results, terminal, status: { outcome, report } } = reply;
        if (typeof outcome === "object" && "unknown" in outcome) throw new Error("editUnknown");
        setRecordsTransaction(report.session === "retired" ? "unknown" : report.transaction);
        if (report.sqlstate === "42501" || report.sqlstate === "25006") {
          setRecordsNotice("PostgreSQL denied permission to update the record.");
          return;
        }
        if (outcome !== "succeeded") {
          const code = typeof outcome === "object" && "failed" in outcome ? outcome.failed : "";
          setRecordsNotice(messages[code] ?? "PostgreSQL did not complete the record command.");
          return;
        }
        recordCommandActive.current = false;
        if (editing) {
          const count = results.completed[0]?.driverCount;
          if (!terminal.deliveryComplete || (count !== "0" && count !== "1")) throw new Error("editUnknown");
          setEditPending(true);
          setRecordsNotice(count === "1" ? "Update pending. Commit or Rollback." :
            "Record conflict. The row changed, was removed, or the update was suppressed. Finish the transaction to reload.");
        } else if (command !== "Begin") {
          setEditPending(false);
          const notice = command === "Commit" ? "Transaction committed." : "Transaction rolled back.";
          setRecordsNotice(notice);
          const { schema, name, relation, index } = records;
          const target = { schema, name, relation, index };
          setRecords(target);
          try {
            const page = await readRecords(id, relation, index, () => epoch !== generation.current);
            if (page && epoch === generation.current) setRecords({ ...target, ...page });
          } catch {
            if (epoch === generation.current) setRecordsNotice(`${notice} The page could not be reloaded.`);
          }
        }
      } catch (error) {
        if (epoch !== generation.current) return;
        const code = error instanceof Error ? error.message : "";
        if (accepted || error instanceof TransportLost || ["unavailable", "shutdown", "transport", "timeout", "protocol"].includes(code)) {
          er.close();
          setUnknownNotice(messages.editUnknown);
          setRecordsTransaction("unknown");
          setRecordsNotice(messages.editUnknown);
        } else {
          setRecordsNotice(messages[code] ?? "The record command could not be started.");
        }
      } finally {
        recordCommandActive.current = false;
      }
    });
  }

  function design(scope: number, plan: TablePlan, apply: boolean, preview: (sql: string) => void, close: () => void) {
    const id = session.current;
    if (!id || !database || outcomeUnknown || rendererPolicy()?.readOnly !== false) return;
    run("design", async (epoch) => {
      setDesignNotice("");
      if (await observeTransaction(id) !== "idle") throw new Error("designBusy");
      if (epoch !== generation.current) return;
      if (!apply) {
        const frame = requireReply(await exchange(18, id, 0n, plan));
        if (frame.tag !== 15 || !frame.body.length) throw new Error("catalogProtocol");
        preview(new TextDecoder("utf-8", { fatal: true }).decode(frame.body));
        return;
      }
      er.close();
      const altering = "change" in plan;
      pendingDesign.current = altering ? messages.alterUnknown : messages.designUnknown;
      let accepted = false;
      try {
        const frame = requireReply(await exchange(18, id, 1n, plan));
        accepted = true;
        const reply = await collectRecords(id, identity(frame, 3), () => epoch !== generation.current);
        if (!reply) return;
        const { outcome, report } = reply.status;
        if (typeof outcome === "object" && "unknown" in outcome) throw new Error("designUnknown");
        if (outcome !== "succeeded") {
          if (altering) {
            const reason: Record<string, string> = {
              OX004: "Index target changed. PostgreSQL rolled back the operation. Refresh Explorer.",
              OX005: "Index unavailable or protected. Refresh Explorer and check dependencies.",
              OX003: "The selected columns or referenced table changed. Refresh Explorer and select them again.",
              "42830": "Reference a primary key or a compatible unique key.",
              "42804": "Select matching data types for each column pair.",
              "23503": "Existing rows have no match in the referenced table. Correct them before retrying.",
              "23505": "Existing rows contain duplicates. Choose different columns or resolve duplicates.",
              "42710": "Constraint name already in use. Choose another name.",
              OX002: "Table identity changed. PostgreSQL rolled back the drop. Refresh Explorer.",
              OX001: "createIndex" in plan.change ? "Check for a name conflict or a changed table. Refresh Explorer." :
                "dropColumn" in plan.change ? "Drop blocked. Refresh Explorer and check column identity, inheritance, indexes, constraints and extended statistics." :
                "Selection changed or involves inheritance. Refresh Explorer and choose a standalone table.",
              "2BP01": "Other objects depend on this selection. Review dependencies before dropping it.",
              "42P01": "Table unavailable. Refresh Explorer.",
              "42703": "Column unavailable. Refresh Explorer.",
              "42701": "Column name already in use. Choose another name.",
              "42P07": "Table name already in use. Choose another name.",
              "42501": "PostgreSQL denied the change. Check ownership and privileges.",
              "23502": "Existing rows would contain NULL. Allow NULL or update those rows first.",
              "42P16": "Check primary key and identity constraints before allowing NULL.",
            };
            setProblem(reason[report.sqlstate ?? ""] ?? ("Table change failed. Check constraints and permissions. " + (report.sqlstate ?? "")));
            return;
          }
          setProblem(report.sqlstate === "42501" || report.sqlstate === "25006" ?
            "PostgreSQL denied table creation. Check CREATE privileges and write access." :
            report.sqlstate === "42P07" || report.sqlstate === "42710" ?
              "Name already in use. Choose another table name." :
              "Table creation failed. Check the schema and column definitions." + (report.sqlstate ? " SQLSTATE " + report.sqlstate : ""));
          return;
        }
      } catch (error) {
        const code = error instanceof Error ? error.message : "";
        if (!accepted && !(error instanceof TransportLost) && !["unavailable", "shutdown", "transport", "timeout", "protocol"].includes(code)) throw error;
        setUnknownNotice(pendingDesign.current);
        invalidate();
        return;
      } finally {
        pendingDesign.current = "";
      }
      const dropped = altering && "dropTable" in plan.change;
      const addingKey = altering && "addKey" in plan.change ? plan.change.addKey : undefined;
      const indexChange = altering && ("createIndex" in plan.change || "dropIndex" in plan.change);
      const notice = indexChange ? ("createIndex" in plan.change ? "Index created." : "Index dropped.") : addingKey ? "Constraint added." : dropped ? "Table dropped." : altering && "dropColumn" in plan.change ? "Column dropped." : altering ? "Table changed." : "Table created.";
      setDesignNotice(notice);
      const rename = altering && "renameTable" in plan.change ? plan.change.renameTable.to : undefined;
      const address: CatalogAddress = altering && !rename && !dropped ? { kind: indexChange ? "indexes" : addingKey ? "keys" : "columns", scope: plan.relation } : { kind: "relations", scope };
      const key = catalogKey(address);
      pages.current = { ...pages.current };
      delete pages.current[key];
      if (dropped) {
        // Outgoing FKs can protect indexes on tables outside the loaded key pages.
        for (const page of Object.keys(pages.current)) {
          if (page.startsWith("indexes:")) delete pages.current[page];
        }
      } else if (altering) {
        delete pages.current[catalogKey({ kind: "indexes", scope: plan.relation })];
        const target = addingKey?.reference;
        if (target) delete pages.current[catalogKey({ kind: "indexes", scope: target.relation })];
      }
      if (altering && !addingKey && !indexChange) {
        delete pages.current[catalogKey({ kind: "keys", scope: plan.relation })];
        delete pages.current[catalogKey({ kind: "columns", scope: plan.relation })];
      }
      setCache(pages.current);
      try {
        await fetchPage(address, id, epoch);
        if (altering && "createIndex" in plan.change && pages.current[key]?.next) {
          setDesignNotice("Index created. Load more indexes if it is not on the first page.");
        }
        if (!dropped && address.kind === "relations" && !pages.current[key]?.items.some((item) => item.name === (rename ?? plan.name))) {
          setDesignNotice(notice + " Load more objects or refresh to locate it.");
        }
      } catch {
        setDesignNotice(notice + " Explorer refresh failed. Reload the schema.");
      } finally {
        close();
      }
    });
  }

  const candidates = useMemo(() => catalogCandidates(cache), [cache]);
  return { er, loadEr, database, connected, loading, loadOptions, design, designNotice, problem: unknownNotice || problem, outcomeUnknown,
    cache, candidates, refresh, disconnect, load, records, browse, closeRecords, transferCsv, transferNotice, csvCleanupPending,
    recordsTransaction, recordsNotice, editPending, changeRecords };
}
