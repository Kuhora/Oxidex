import { Database } from "lucide-react";
import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import "./styles.css";

function App() {
  return (
    <main className="grid min-h-dvh place-items-center px-6 py-12">
      <section aria-labelledby="app-title" className="w-full max-w-sm">
        <div className="mb-7 grid size-12 place-items-center rounded-xl border border-emerald-800 bg-emerald-950 text-emerald-300">
          <Database className="size-5" />
        </div>
        <h1 id="app-title" className="text-4xl font-semibold tracking-tight">
          Oxidex
        </h1>
        <p className="mt-3 text-base text-slate-300">Desktop shell is ready.</p>
        <p className="mt-6 flex items-center gap-2.5 border-t border-slate-800 pt-5 text-sm text-slate-400">
          <span aria-hidden="true" className="size-2 rounded-full bg-emerald-400" />
          No database connections
        </p>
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
