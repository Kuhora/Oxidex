import { Database } from "lucide-react";
import { StrictMode, useEffect, useRef, useState } from "react";
import { createRoot } from "react-dom/client";
import "./styles.css";
import { consume, exchange, loseTransport, rendererReady, requireReply, TransportLost } from "./renderer-transport";

function DatabaseControls({ panel }: { panel: number }) {
  const field = (name: string) => panel === 0 ? name : `${name}-${panel}`;
  const [session, setSession] = useState<bigint>();
  const [state, setState] = useState("Disconnected");
  const [sql, setSql] = useState("SELECT 42");
  const [mode, setMode] = useState("statement");
  const [params, setParams] = useState("[]");
  const [timeout, setTimeoutMs] = useState(5000);
  const [event, setEvent] = useState("");
  const [sample, setSample] = useState("");
  const [terminal, setTerminal] = useState("");
  const [active, setActive] = useState<bigint>();
  const [busy, setBusy] = useState(false);
  const [lost, setLost] = useState(false);
  const [paused, setPaused] = useState(false);
  const pause = useRef(false);
  const abandon = useRef(false);
  const working = useRef(false);
  const control = useRef(false);
  const states = ["Disconnected", "Connecting", "Connected", "Closing", "Closed"];
  useEffect(() => {
    const markLost = () => { setLost(true); setState("Database transport lost"); };
    window.addEventListener("oxidex-renderer-lost", markLost);
    return () => window.removeEventListener("oxidex-renderer-lost", markLost);
  }, []);
  function run(action: () => Promise<void>) {
    if (working.current) return;
    working.current = true;
    setBusy(true);
    void action().catch((err: unknown) => {
      setState(err instanceof Error ? err.message : "unavailable");
    }).finally(() => {
      working.current = false;
      setBusy(false);
    });
  }
  async function refresh(id: bigint) {
    const result = requireReply(await exchange(2, id));
    const name = states[result.body[0]];
    if (result.tag !== 2 || !name) throw new Error("protocol");
    setState(name);
    if (name === "Closed") setSession(undefined);
    return name;
  }
  async function open() {
    const result = requireReply(await exchange(1));
    if (result.tag !== 1 || result.body.length !== 8) throw new Error("protocol");
    const id = new DataView(result.body.buffer, result.body.byteOffset, 8).getBigUint64(0);
    setSession(id);
    let status = await refresh(id);
    while (status === "Connecting") {
      await new Promise<void>((resolve) => window.setTimeout(resolve, 50));
      status = await refresh(id);
    }
  }
  async function execute(id: bigint) {
    setEvent("");
    setSample("");
    setTerminal("");
    const sqlInput = mode === "script" ? { script: sql } : {
      statement: { text: sql, parameters: JSON.parse(params) as unknown[] },
    };
    let accepted = false;
    try {
      const result = requireReply(await exchange(3, id, 0n, {
        execute: { sessionId: id.toString(), requestId: "1", sql: sqlInput,
          options: { timeoutMs: timeout, maxRows: 1000, maxBytes: 16777216, batchRows: 1 } },
      }));
      accepted = true;
      if (result.tag !== 3 || result.body.length !== 8) throw new Error("protocol");
      const query = new DataView(result.body.buffer, result.body.byteOffset, 8).getBigUint64(0);
      pause.current = false;
      abandon.current = false;
      setPaused(false);
      setActive(query);
      await consume(id, query, () => pause.current, () => abandon.current, (text) => {
        setEvent(text.slice(0, 8192));
        if (text.includes('"batch"')) setSample(text.slice(0, 8192));
      }, setTerminal);
      let status = await refresh(id);
      while (status === "Closing") {
        await new Promise<void>((resolve) => window.setTimeout(resolve, 50));
        status = await refresh(id);
      }
    } catch (error) {
      if (accepted || error instanceof TransportLost ||
          (error instanceof Error && ["unavailable", "shutdown", "transport", "timeout", "protocol"].includes(error.message))) {
        setTerminal((known) => known || "Unknown query outcome. The engine could not confirm completion.");
        loseTransport();
      }
      throw error;
    } finally {
      setActive(undefined);
    }
  }
  return (
    <section className="space-y-3" aria-label={`PostgreSQL session ${panel + 1}`}>
      <p id={field("db-state")} role="status">{state}</p>
      {!lost && !session && <button onClick={() => run(open)} disabled={busy}>Open session</button>}
      {!lost && session && <>
        <button onClick={() => run(async () => { await refresh(session); })} disabled={busy}>Check state</button>
        <button onClick={() => run(async () => {
          requireReply(await exchange(7, session));
          while (await refresh(session) === "Closing") {
            await new Promise<void>((resolve) => window.setTimeout(resolve, 50));
          }
        })} disabled={busy}>Close session</button>
        <label>Mode <select id={field("db-mode")} value={mode} onChange={(e) => setMode(e.target.value)}>
          <option value="statement">Statement</option><option value="script">Script</option>
        </select></label>
        <label className="block">SQL <textarea id={field("sql")} maxLength={65536} value={sql} onChange={(e) => setSql(e.target.value)} /></label>
        {mode === "statement" && <label className="block">Parameters (typed JSON array)
          <textarea id={field("db-params")} maxLength={65536} value={params} onChange={(e) => setParams(e.target.value)} />
        </label>}
        <label>Timeout (ms) <input id={field("db-timeout")} type="number" min={1} value={timeout} onChange={(e) => setTimeoutMs(e.target.valueAsNumber)} /></label>
        <button disabled={busy || state !== "Connected"} onClick={() => run(() => execute(session))}>Run query</button>
      </>}
      {!lost && session && active && <>
        <button onClick={() => { pause.current = !pause.current; setPaused(pause.current); }}>{paused ? "Resume" : "Pause"}</button>
        <button onClick={() => { abandon.current = true; }}>Abandon</button>
        <button onClick={() => {
          if (control.current) return;
          control.current = true;
          void exchange(6, session, active).then(requireReply).catch(() => setState("cancelUnavailable"))
            .finally(() => { control.current = false; });
        }}>Cancel</button>
      </>}
      {event && <pre className="max-h-32 overflow-auto" aria-label="Latest event preview">{event}</pre>}
      {sample && <pre id={field("db-batch")} className="max-h-32 overflow-auto" aria-label="Latest batch preview">{sample}</pre>}
      {terminal && <pre id={field("db-terminal")} className="max-h-32 overflow-auto" aria-label="Terminal report">{terminal}</pre>}
    </section>
  );
}

function App() {
  const [ready, setReady] = useState(rendererReady);
  const [panels, setPanels] = useState(1);
  const [lost, setLost] = useState(false);
  useEffect(() => {
    const update = () => setReady(rendererReady());
    const markLost = () => setLost(true);
    window.addEventListener("oxidex-renderer-ready", update);
    window.addEventListener("oxidex-renderer-lost", markLost);
    update();
    return () => {
      window.removeEventListener("oxidex-renderer-ready", update);
      window.removeEventListener("oxidex-renderer-lost", markLost);
    };
  }, []);
  return (
    <main className="grid min-h-dvh place-items-center px-6 py-12">
      <section aria-labelledby="app-title" className="w-full max-w-sm">
        <div className="mb-7 grid size-12 place-items-center rounded-xl border border-emerald-800 bg-emerald-950 text-emerald-300">
          <Database className="size-5" />
        </div>
        <h1 id="app-title" className="text-4xl font-semibold tracking-tight">
          Oxidex
        </h1>
        <p className="mt-3 text-base text-slate-300">Native engine validation</p>
        {ready ? <div className="space-y-8">
          {Array.from({ length: panels }, (_, panel) => <DatabaseControls key={panel} panel={panel} />)}
          {!lost && panels < 4 && <button onClick={() => setPanels(panels + 1)}>Add session panel</button>}
        </div> :
        <p className="mt-6 flex items-center gap-2.5 border-t border-slate-800 pt-5 text-sm text-slate-400">
          <span aria-hidden="true" className="size-2 rounded-full bg-emerald-400" />
          Database access from this window is disabled
        </p>}
      </section>
    </main>
  );
}

const root = document.getElementById("root");
if (!root) throw new Error("Missing application root");

createRoot(root).render(
  <StrictMode>
    <App />
  </StrictMode>,
);
