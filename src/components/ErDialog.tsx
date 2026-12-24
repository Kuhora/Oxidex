import { useEffect, useRef } from "react";
import { createPortal } from "react-dom";
import { ErDiagram } from "./ErDiagram";
import type { ErView } from "./useErDiagram";

export function ErDialog({ view, busy, close, refresh }: {
  view: ErView; busy: boolean; close: () => void; refresh: () => void;
}) {
  const dialog = useRef<HTMLDialogElement>(null);
  useEffect(() => {
    const modal = dialog.current;
    const previous = document.activeElement;
    modal?.showModal();
    return () => {
      modal?.close();
      if (previous instanceof HTMLElement && previous.isConnected && previous.getClientRects().length) previous.focus();
      if (document.activeElement !== previous) document.getElementById("explorer-toggle")?.focus();
    };
  }, []);
  // A responsive Explorer may become display:none while the modal is open.
  // Keep the native dialog independent of that DOM ancestor.
  return createPortal(<dialog ref={dialog} className="sql-warning er-dialog" aria-labelledby="er-dialog-title"
    onCancel={event => { event.preventDefault(); close(); }}>
    <header className="er-dialog-header">
      <h2 id="er-dialog-title">ER diagram · {view.scope.schema}</h2>
      <span className="er-readonly">Read-only</span>
      <button className="action" type="button" disabled={busy} onClick={refresh}>Refresh</button>
      <button className="action" type="button" onClick={close}>{busy ? "Cancel" : "Close"}</button>
    </header>
    {view.graph ? <ErDiagram graph={view.graph}/> :
      <p role="status" className="er-load-status">{view.problem ?? "Loading declared relationships…"}</p>}
  </dialog>, document.body);
}
