import { useId, useMemo, useRef, useState } from "react";
import type { PointerEvent } from "react";
import { edgePath, erGeometry, erKeyMarks, layoutErGraph } from "../er-layout";
import { constraintKey, relationKey } from "../relational-graph";
import type { ErLayout, ErNode } from "../er-layout";
import type { RelationalGraph } from "../relational-graph";

function shorten(value: string, length: number) {
  const chars = Array.from(value);
  return chars.length > length ? chars.slice(0, length - 1).join("") + "…" : value;
}

export function ErDiagram({ graph, layout: suppliedLayout }: { graph: RelationalGraph; layout?: ErLayout }) {
  const automatic = useMemo(() => layoutErGraph(graph), [graph]);
  const base = suppliedLayout ?? automatic;
  const [offsets, setOffsets] = useState<Record<string, { x: number; y: number }>>({});
  const [zoom, setZoom] = useState(1);
  const [selection, setSelection] = useState<{ kind: "node" | "edge"; key: string }>();
  const canvas = useRef<HTMLDivElement>(null);
  const drag = useRef<{ pointer: number; x: number; y: number; node?: ErNode; left: number; top: number } | undefined>(undefined);
  const layout = useMemo(() => ({ ...base, nodes: base.nodes.map(node => offsets[node.key] ? { ...node, ...offsets[node.key] } : node) }), [base, offsets]);
  const nodes = useMemo(() => new Map(layout.nodes.map(node => [node.key, node])), [layout]);
  const marks = useMemo(() => erKeyMarks(graph), [graph]);
  const arrow = useId();
  const selectedNode = selection?.kind === "node" ? nodes.get(selection.key) : undefined;
  const selectedEdge = selection?.kind === "edge" ? layout.edges.find(edge => edge.key === selection.key) : undefined;
  const related = selectedNode ? graph.constraints.filter(c => relationKey(c.source) === selectedNode.key
    || (c.kind === "foreign" && relationKey(c.target) === selectedNode.key)) : [];
  const clampZoom = (value: number) => Math.max(.005, Math.min(2, value));
  function fit() {
    const el = canvas.current;
    if (!el) return;
    setZoom(clampZoom(Math.min(el.clientWidth / layout.width, el.clientHeight / layout.height, 1)));
    el.scrollTo(0, 0);
  }
  function reset() {
    setOffsets({}); setSelection(undefined); setZoom(1);
    canvas.current?.scrollTo(0, 0);
  }
  function begin(event: PointerEvent<SVGElement>, node?: ErNode) {
    if (event.button !== 0 || !canvas.current) return;
    event.stopPropagation();
    if (node) setSelection({ kind: "node", key: node.key });
    if (node && (event.target instanceof SVGElement) && !event.target.closest(".er-node-header-hit")) return;
    const el = canvas.current;
    event.currentTarget.setPointerCapture(event.pointerId);
    drag.current = { pointer: event.pointerId, x: event.clientX, y: event.clientY, node, left: el.scrollLeft, top: el.scrollTop };
  }
  function move(event: PointerEvent<SVGElement>) {
    const d = drag.current;
    if (!d || d.pointer !== event.pointerId || !canvas.current) return;
    const dx = event.clientX - d.x, dy = event.clientY - d.y;
    if (!d.node) { canvas.current.scrollTo(d.left - dx, d.top - dy); return; }
    const n = d.node;
    setOffsets(current => ({ ...current, [n.key]: {
      x: Math.max(erGeometry.padding, Math.min(layout.width - n.width - erGeometry.padding, n.x + dx / zoom)),
      y: Math.max(erGeometry.padding, Math.min(layout.height - n.height - erGeometry.padding, n.y + dy / zoom)),
    } }));
  }
  function stop(event: PointerEvent<SVGElement>) {
    if (drag.current?.pointer === event.pointerId) drag.current = undefined;
  }
  const route = (edge: typeof layout.edges[number], source: ErNode, target: ErNode) => {
    if (!offsets[source.key] && !offsets[target.key]) return edgePath(edge, source, target);
    const right = source.x + source.width + 24 <= target.x;
    const left = target.x + target.width + 24 <= source.x;
    return edgePath({ ...edge, sourceSide: left ? "left" : "right", targetSide: right ? "left" : "right",
      laneX: right ? (source.x + source.width + target.x) / 2 : left ? (target.x + target.width + source.x) / 2
        : Math.min(layout.width - 4, Math.max(source.x + source.width, target.x + target.width) + 16) }, source, target);
  };
  function selectNode(key: string) {
    const node = nodes.get(key);
    setSelection(node ? { kind: "node", key } : undefined);
    if (node && canvas.current) canvas.current.scrollTo(Math.max(0, node.x * zoom - 24), Math.max(0, node.y * zoom - 24));
  }
  return <section className="er-diagram" aria-label="Entity relationship diagram">
    <header className="er-heading">
      <h2>{graph.scope.schema}</h2>
      <span>{layout.nodes.length} tables · {layout.edges.length} relationships</span>
      {graph.status === "partial" && <span className="er-partial" role="status">Partial metadata</span>}
    </header>
    {graph.status === "partial" && <p className="er-partial-notice" role="note">
      Some metadata could not be included. This can be caused by visibility, concurrent catalog changes or resource limits. Refresh to retry.
    </p>}
    <div className="er-controls">
      <button type="button" className="action" onClick={() => setZoom(z => clampZoom(z - .1))} disabled={zoom <= .005}>−</button>
      <label>Zoom <input type="range" aria-label="Diagram zoom" min=".005" max="2" step="any" value={zoom}
        onChange={event => setZoom(Number(event.target.value))}/></label>
      <span>{Math.round(zoom * 100)}%</span>
      <button type="button" className="action" onClick={() => setZoom(z => clampZoom(z + .1))} disabled={zoom >= 2}>+</button>
      <button type="button" className="action" onClick={fit}>Fit</button>
      <button type="button" className="action" onClick={reset}>Reset layout</button>
      <label>Table <select value={selectedNode?.key ?? ""} onChange={event => selectNode(event.target.value)}>
        <option value="">All tables</option>{layout.nodes.map(n => <option key={n.key} value={n.key}>{n.entity.schema}.{n.entity.name}</option>)}
      </select></label>
      <label>Relationship <select value={selectedEdge?.key ?? ""} onChange={event => setSelection(event.target.value ? { kind: "edge", key: event.target.value } : undefined)}>
        <option value="">All relationships</option>{layout.edges.map(e => <option key={e.key} value={e.key}>{nodes.get(e.source)?.entity.schema}.{nodes.get(e.source)?.entity.name}: {e.constraint.name}</option>)}
      </select></label>
    </div>
    {layout.nodes.length === 0 ? <p className="result-empty">No visible tables in this diagram.</p> :
      <div className="er-canvas" ref={canvas} tabIndex={0} aria-label="Scrollable diagram canvas">
        <svg className="er-graph" width={layout.width * zoom} height={layout.height * zoom}
          onPointerDown={event => begin(event)} onPointerMove={move} onPointerUp={stop} onPointerCancel={stop} onLostPointerCapture={stop}
          viewBox={`0 0 ${layout.width} ${layout.height}`} role="group" aria-label="Tables and declared foreign keys">
          <defs>
            <marker id={arrow} markerWidth="7" markerHeight="7" refX="6" refY="3" orient="auto" markerUnits="userSpaceOnUse">
              <path d="M0 0 L6 3 L0 6" className="er-arrow"/>
            </marker>
          </defs>
          {layout.edges.map(edge => {
            const source = nodes.get(edge.source), target = nodes.get(edge.target);
            if (!source || !target) return null;
            const detail = edge.constraint.pairs.map(pair => `${pair.source.name} → ${pair.target.name}`).join("; ");
            const path = route(edge, source, target);
            const highlighted = selectedEdge?.key === edge.key || selectedNode?.key === edge.source || selectedNode?.key === edge.target;
            return <g className="er-edge" data-highlighted={highlighted} key={edge.key} role="group"
              onPointerDown={event => { event.stopPropagation(); setSelection({ kind: "edge", key: edge.key }); }}
              aria-label={`${edge.constraint.name}: ${source.entity.name} to ${target.entity.name}; ${detail}`}>
              <title>{`${edge.constraint.name}: ${source.entity.schema}.${source.entity.name} → ${target.entity.schema}.${target.entity.name}; ${detail}`}</title>
              <path d={path} className="er-edge-hit"/>
              <path d={path} className="er-edge-line" markerEnd={`url(#${arrow})`}/>
            </g>;
          })}
          {layout.nodes.map(node => (
            <g key={node.key} transform={`translate(${node.x} ${node.y})`} className="er-node" data-highlighted={selectedNode?.key === node.key || selectedEdge?.source === node.key || selectedEdge?.target === node.key}
              onPointerDown={event => begin(event, node)} onPointerMove={move} onPointerUp={stop} onPointerCancel={stop} onLostPointerCapture={stop}
              role="group" aria-label={`${node.entity.schema}.${node.entity.name}${node.entity.external ? ", external table" : ""}`}>
              <title>{`${node.entity.schema}.${node.entity.name}`}</title>
              <rect width={node.width} height={node.height} rx="5" className="er-node-body"/>
              <path d={`M0 5 Q0 0 5 0 H${node.width - 5} Q${node.width} 0 ${node.width} 5 V${erGeometry.header} H0 Z`} className="er-node-header er-node-header-hit"/>
              <svg className="er-node-header-label" x="12" y="5" width={node.width - 24} height="39" overflow="hidden">
                <text x="0" y="13" className="er-schema">{shorten(node.entity.schema, 34)}{node.entity.external ? " · external" : ""}</text>
                <text x="0" y="32" className="er-table-name">{shorten(node.entity.name, 36)}</text>
              </svg>
              {node.entity.columns.length === 0 && <text x="12" y={erGeometry.header + 16} className="er-type">No visible columns</text>}
              {node.entity.columns.map((column, i) => {
                const y = erGeometry.header + i * erGeometry.row;
                const flags = marks.get(node.key)?.get(column.position);
                const labels = (["PK", "FK", "UQ"] as const).filter(mark => flags?.has(mark));
                const type = column.type + (column.typeShortened ? "…" : "");
                return <g key={column.position} transform={`translate(0 ${y})`} className="er-attribute">
                  <title>{`${column.name}: ${type}; ${column.nullable ? "nullable" : "not null"}${labels.length ? "; " + labels.join(", ") : ""}`}</title>
                  <line x1="0" x2={node.width} y1="0" y2="0" className="er-row-divider"/>
                  <text x="9" y="16" className="er-key-mark">{labels.join("·")}</text>
                  <svg x="76" y="0" width="136" height={erGeometry.row} overflow="hidden">
                    <text y="16" className="er-column-name">{shorten(column.name, 20)}</text>
                  </svg>
                  <svg x="220" y="0" width="88" height={erGeometry.row} overflow="hidden">
                    <text y="16" className="er-type">{shorten(type, 13)}</text>
                  </svg>
                  <text x={node.width - 9} y="16" textAnchor="end" className="er-nullability">{column.nullable ? "NULL" : "NN"}</text>
                </g>;
              })}
            </g>
          ))}
        </svg>
      </div>}
    {(selectedNode || selectedEdge) && <section className="er-details" aria-label="Selection details">
      {selectedEdge && <>
        <strong>{selectedEdge.constraint.name}</strong>
        <p>{nodes.get(selectedEdge.source)?.entity.schema}.{nodes.get(selectedEdge.source)?.entity.name} → {nodes.get(selectedEdge.target)?.entity.schema}.{nodes.get(selectedEdge.target)?.entity.name}</p>
        <ol>{selectedEdge.constraint.pairs.map(pair => <li key={pair.source.position}>{pair.source.name} → {pair.target.name}</li>)}</ol>
      </>}
      {selectedNode && <>
        <strong>{selectedNode.entity.schema}.{selectedNode.entity.name}</strong>
        <ul>{related.map(c => <li key={constraintKey(c)}>{c.kind === "foreign" ?
          <button type="button" className="catalog-more" onClick={() => setSelection({ kind: "edge", key: constraintKey(c) })}>{c.name} · FK</button>
          : <>{c.name} · {c.kind === "primary" ? "PK" : "UQ"} ({c.columns.map(col => col.name).join(", ")})</>}</li>)}</ul>
      </>}
    </section>}
    <footer className="er-legend">PK primary key · FK foreign key · UQ unique · NN not null · arrow points to referenced table</footer>
  </section>;
}
