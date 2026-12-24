import { useEffect, useRef, useState } from "react";
import type { GraphScope, RelationalGraph } from "../relational-graph";

export type ErView = { scope: GraphScope; graph?: RelationalGraph; problem?: string };
export function useErDiagram() {
  const [view, setView] = useState<ErView>();
  const generation = useRef(0);
  function close() {
    generation.current++;
    setView(undefined);
  }
  useEffect(() => {
    const invalidate = () => { generation.current++; setView(undefined); };
    window.addEventListener("oxidex-renderer-lost", invalidate);
    window.addEventListener("oxidex-schema-activity", invalidate);
    return () => {
      generation.current++;
      window.removeEventListener("oxidex-renderer-lost", invalidate);
      window.removeEventListener("oxidex-schema-activity", invalidate);
    };
  }, []);
  async function load(scope: GraphScope, parentStale: () => boolean,
    loader: (stale: () => boolean) => Promise<RelationalGraph>) {
    const epoch = ++generation.current;
    setView({ scope });
    const stale = () => epoch !== generation.current || parentStale();
    try {
      const graph = await loader(stale);
      if (!stale()) setView({ scope, graph });
    } catch (error) {
      if (!stale()) setView({ scope, problem: "The diagram could not be loaded. Refresh or reconnect the Explorer." });
      // Parent retains responsibility for a retired or invalid catalog session.
      const code = error instanceof Error ? error.message : "";
      if (!stale() || ["catalogRetired", "catalogProtocol", "graphProtocol", "unauthorized", "cleanupUnconfirmed"].includes(code)) throw error;
    }
  }
  return { view, close, load };
}
