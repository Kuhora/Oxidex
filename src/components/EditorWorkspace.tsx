import { useEffect, useImperativeHandle, useRef, useState } from "react";
import type { Ref } from "react";
import { consume, exchange, loseTransport, requireReply, TransportLost } from "../renderer-transport";
import type { TerminalReport, TransactionState } from "../ipc/results";
import { emptyResults, receiveResult } from "../result-model";
import { cautionedSql } from "../sql-workspace";
import type { CatalogCandidate } from "../catalog-model";
import { QueryEditor, QueryToolbar } from "./QueryControls";
import type { TransactionCommand } from "./QueryControls";
import { ResultsPanel } from "./ResultsPanel";
import { Splitter } from "./Splitter";
import { exceedsHistoryLimit } from "../history-transport";

type Submission = { sql: string; mode: string; parameters: unknown[]; timeout: number };
export type WorkspaceHandle = { closeTab: () => Promise<boolean>; restoreSql: (sql: string, mode: string) => boolean };
const transactionText: Record<TransactionState, string> = {
  idle: "Transaction idle", inTransaction: "In transaction", failedTransaction: "Transaction aborted", unknown: "Transaction unknown",
};
const transactionStates: readonly TransactionState[] = ["unknown", "idle", "inTransaction", "failedTransaction"];
const transactionCodes: Record<TransactionCommand, bigint> = { Begin: 1n, Commit: 2n, Rollback: 3n };

export function EditorWorkspace({ ref, panel, selected, ready, production, catalog, reportClosable, resultsSize, resultsMax, resizeResults }: {
  ref: Ref<WorkspaceHandle>;
  panel: number; selected: boolean; ready: boolean; production: boolean;
  catalog: readonly CatalogCandidate[];
  reportClosable: (panel: number, closable: boolean) => void;
  resultsSize: number; resultsMax: number; resizeResults: (value: number) => void;
}) {
  const field = (name: string) => panel === 0 ? name : `${name}-${panel}`;
  const [session, setSession] = useState<bigint>();
  const [state, setState] = useState("Disconnected");
  const [sql, setSql] = useState("");
  const [mode, setMode] = useState("statement");
  const [params, setParams] = useState("[]");
  const [timeout, setTimeoutMs] = useState(60_000);
  const [results, setResults] = useState(emptyResults);
  const [execution, setExecution] = useState(0);
  const [terminal, setTerminal] = useState<TerminalReport>();
  const [unknown, setUnknown] = useState(false);
  const buffer = useRef(results);
  const publishTimer = useRef<number | undefined>(undefined);
  const [active, setActive] = useState<bigint>();
  const [busy, setBusy] = useState(false);
  const [lost, setLost] = useState(false);
  const [paused, setPaused] = useState(false);
  const [transaction, setTransaction] = useState<TransactionState>("unknown");
  const [feedback, setFeedback] = useState("");
  const [warning, setWarning] = useState<{ submission: Submission; operations: string[] }>();
  const pause = useRef(false);
  const abandon = useRef(false);
  const working = useRef(false);
  const control = useRef(false);
  const [cancelling, setCancelling] = useState(false);
  const runnable = ready && !lost && !busy && !warning && (!session || state === "Connected");
  const closable = !busy && !warning && (!session || (!lost && ready && state === "Connected" && transaction === "idle"));
  const states = ["Disconnected", "Connecting", "Connected", "Closing", "Closed"];
  useEffect(() => {
    const markLost = () => {
      setLost(true);
      setState("Database transport lost");
      setTransaction("unknown");
      setWarning(undefined);
    };
    window.addEventListener("oxidex-renderer-lost", markLost);
    return () => {
      window.removeEventListener("oxidex-renderer-lost", markLost);
      window.clearTimeout(publishTimer.current);
    };
  }, []);
  function run(action: () => Promise<void>) {
    if (working.current) return Promise.resolve(false);
    working.current = true;
    reportClosable(panel, false);
    setBusy(true);
    return action().then(() => true, (err: unknown) => {
      setState(err instanceof Error ? err.message : "unavailable");
      return false;
    }).finally(() => {
      working.current = false;
      setBusy(false);
    });
  }
  async function refresh(id: bigint) {
    setTransaction("unknown");
    const result = requireReply(await exchange(2, id));
    const name = states[result.body[0]];
    if (result.tag !== 2 || result.body.length !== 1 || !name) throw new Error("protocol");
    setState(name);
    if (name === "Closed") {
      setSession(undefined);
    } else if (name === "Connected") {
      const reply = requireReply(await exchange(16, id));
      const observed = transactionStates[reply.body[0]];
      if (reply.tag !== 14 || reply.body.length !== 1 || !observed) throw new Error("protocol");
      setTransaction(observed);
    }
    return name;
  }
  async function open() {
    const result = requireReply(await exchange(1));
    if (result.tag !== 1 || result.body.length !== 8) throw new Error("protocol");
    const id = new DataView(result.body.buffer, result.body.byteOffset, 8).getBigUint64(0);
    setSession(id);
    try {
      let status = await refresh(id);
      while (status === "Connecting") {
        await new Promise<void>((resolve) => window.setTimeout(resolve, 50));
        status = await refresh(id);
      }
      if (status !== "Connected") throw new Error("unavailable");
      return id;
    } catch (error) {
      if (!(error instanceof TransportLost)) await close(id);
      throw error;
    }
  }
  function publishResults() {
    window.clearTimeout(publishTimer.current);
    publishTimer.current = undefined;
    setResults(buffer.current);
  }
  function recordTerminal(text: string, query: bigint) {
    const report = JSON.parse(text) as TerminalReport;
    const { event } = report;
    if (event.queryId !== query.toString() || event.requestId !== "1" || typeof event.kind !== "object" || !("terminal" in event.kind)) {
      throw new Error("protocol");
    }
    setTerminal(report);
  }
  async function execute(id: bigint, submission: Submission | TransactionCommand) {
    buffer.current = emptyResults();
    publishResults();
    setExecution((current) => current + 1);
    setTerminal(undefined);
    setUnknown(false);
    let accepted = false;
    try {
      const result = requireReply(await (typeof submission === "string" ? exchange(16, id, transactionCodes[submission]) :
        exchange(3, id, 0n, {
          execute: { sessionId: id.toString(), requestId: "1",
            sql: submission.mode === "script" ? { script: submission.sql } :
              { statement: { text: submission.sql, parameters: submission.parameters } },
            options: { timeoutMs: submission.timeout, maxRows: 1000, maxBytes: 16777216, batchRows: 1 } },
        })));
      accepted = true;
      if (result.tag !== 3 || result.body.length !== 8) throw new Error("protocol");
      const query = new DataView(result.body.buffer, result.body.byteOffset, 8).getBigUint64(0);
      pause.current = false;
      abandon.current = false;
      setPaused(false);
      setActive(query);
      setTransaction("unknown");
      await consume(id, query, () => pause.current, () => abandon.current, (text, bytes) => {
        buffer.current = receiveResult(buffer.current, text, bytes, query);
        publishTimer.current ??= window.setTimeout(publishResults, 80);
      }, (text) => recordTerminal(text, query));
      let status = await refresh(id);
      while (status === "Closing") {
        await new Promise<void>((resolve) => window.setTimeout(resolve, 50));
        status = await refresh(id);
      }
    } catch (error) {
      if (accepted || error instanceof TransportLost ||
          (error instanceof Error && ["unavailable", "shutdown", "transport", "timeout", "protocol"].includes(error.message))) {
        setUnknown(true);
        loseTransport();
      }
      throw error;
    } finally {
      publishResults();
      setCancelling(false);
      setActive(undefined);
    }
  }
  useEffect(() => reportClosable(panel, closable), [panel, closable, reportClosable]);
  useImperativeHandle(ref, () => ({
    closeTab: async () => {
      if (!closable || working.current) return false;
      return session ? run(() => close(session)) : true;
    },
    restoreSql: (text, savedMode) => {
      if (working.current || warning) return false;
      setSql(text);
      setMode(savedMode);
      setParams("[]");
      setFeedback("SQL restored. Review it and supply any required parameters before running.");
      requestAnimationFrame(() => document.getElementById(field("sql"))?.focus());
      return true;
    },
  }));

  async function close(id: bigint) {
    try {
      const accepted = requireReply(await exchange(7, id));
      if (accepted.tag !== 5 || accepted.body.length !== 0) throw new Error("protocol");
      let status = await refresh(id);
      while (status === "Closing") {
        await new Promise<void>((resolve) => window.setTimeout(resolve, 50));
        status = await refresh(id);
      }
      if (status !== "Closed") throw new Error("unavailable");
    } catch (error) {
      setTransaction("unknown");
      if (error instanceof Error && error.message === "unauthorized") throw new Error("authorizationLost", { cause: error });
      throw new Error("cleanupUnconfirmed", { cause: error });
    }
  }
  function dispatch(submission: Submission) {
    if (exceedsHistoryLimit(submission.sql)) {
      setFeedback("This SQL exceeds the 4 KiB history limit. It will run without being saved.");
    }
    run(async () => execute(session ?? await open(), submission));
  }
  function submit(text: string) {
    if (!runnable || !text.trim()) return;
    let parameters: unknown = [];
    try {
      if (mode === "statement") parameters = JSON.parse(params);
    } catch {
      setFeedback("Parameters must be a valid JSON array.");
      return;
    }
    if (!Array.isArray(parameters)) {
      setFeedback("Parameters must be a valid JSON array.");
      return;
    }
    if (!Number.isInteger(timeout) || timeout < 1 || timeout > 0xffffffff) {
      setFeedback("Enter a positive timeout in milliseconds.");
      return;
    }
    setFeedback("");
    const submission = { sql: text, mode, parameters, timeout };
    const operations = production ? cautionedSql(text) : [];
    if (operations.length) setWarning({ submission, operations });
    else dispatch(submission);
  }
  function cancel(id: bigint, query: bigint) {
    if (control.current) return;
    control.current = true;
    void exchange(6, id, query).then(requireReply).then(({ body }) => {
      if (body[0] === 1) setCancelling(true);
    }).catch(() => setState("cancelUnavailable")).finally(() => { control.current = false; });
  }
  return <section className="workspace" id={`workspace-${panel}`} aria-label={`PostgreSQL session ${panel + 1}`} hidden={!selected}>
    <div className="editor-layout" id={`editor-panel-${panel}`} role="tabpanel" aria-labelledby={`tab-${panel}`}>
      <QueryToolbar ready={ready && !lost} session={Boolean(session)} busy={busy} state={state}
        runnable={runnable && Boolean(sql.trim())}
        transaction={session && runnable ? transaction : "unknown"}
        changeTransaction={(command) => {
          if (session && runnable && transaction !== "unknown") {
            setFeedback("");
            void run(() => execute(session, command));
          }
        }}
        active={Boolean(active) && !lost} paused={paused} cancelling={cancelling && Boolean(active)} stateId={field("db-state")}
        open={() => run(async () => { await open(); })} check={() => { if (session) run(async () => { await refresh(session); }); }}
        close={() => { if (session) run(() => close(session)); }}
        execute={() => submit(sql)}
        cancel={() => { if (session && active) cancel(session, active); }}
        togglePause={() => { pause.current = !pause.current; setPaused(pause.current); }}
        abandon={() => { abandon.current = true; }} />
      <QueryEditor field={field} sql={sql} mode={mode} params={params} timeout={timeout} catalog={catalog}
        execute={submit} setSql={setSql} setMode={setMode} setParams={setParams} setTimeoutMs={setTimeoutMs} />
      {(feedback || session) && <div className="editor-feedback" role="status">{feedback || transactionText[transaction]}</div>}
    </div>
    {warning && <dialog className="sql-warning" aria-labelledby={field("warning-title")} aria-describedby={field("warning-detail")}
      ref={(dialog) => { if (dialog && !dialog.open) dialog.showModal(); }} onCancel={() => setWarning(undefined)}>
      <h2 id={field("warning-title")}>Review production query</h2>
      <p id={field("warning-detail")}>{warning.operations.join(", ")} may change data or schema. PostgreSQL still applies the login’s permissions.</p>
      <div className="warning-actions">
        <button type="button" className="action" autoFocus onClick={() => setWarning(undefined)}>Go back</button>
        <button type="button" className="action run" onClick={() => {
          setWarning(undefined);
          if (ready && !lost) dispatch(warning.submission);
        }}>Run on production</button>
      </div>
    </dialog>}
    <Splitter kind="results" label="Resize results" controls={field("results")}
      value={resultsSize} minimum={105} maximum={resultsMax} onChange={resizeResults} />
    <ResultsPanel key={execution} field={field} results={results} terminal={terminal} unknown={unknown}
      executing={Boolean(active)} paused={paused} cancelling={cancelling} />
  </section>;
}
