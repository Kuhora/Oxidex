import { useId, useMemo } from "react";
import { edgePath, erGeometry, erKeyMarks, layoutErGraph } from "../er-layout";
import type { ErLayout } from "../er-layout";
import type { RelationalGraph } from "../relational-graph";

function shorten(value: string, length: number) {
  const chars = Array.from(value);
  return chars.length > length ? chars.slice(0, length - 1).join("") + "…" : value;
}

export function ErDiagram({ graph, layout: suppliedLayout }: { graph: RelationalGraph; layout?: ErLayout }) {
  const automatic = useMemo(() => layoutErGraph(graph), [graph]);
  const layout = suppliedLayout ?? automatic;
  const nodes = useMemo(() => new Map(layout.nodes.map(node => [node.key, node])), [layout]);
  const marks = useMemo(() => erKeyMarks(graph), [graph]);
  const arrow = useId();
  return <section className="er-diagram" aria-label="Entity relationship diagram">
    <header className="er-heading">
      <h2>{graph.scope.schema}</h2>
      <span>{layout.nodes.length} tables · {layout.edges.length} relationships</span>
      {graph.status === "partial" && <span className="er-partial" role="status">Partial metadata</span>}
    </header>
    {layout.nodes.length === 0 ? <p className="result-empty">No visible tables in this diagram.</p> :
      <div className="er-canvas">
        <svg className="er-graph" width={layout.width} height={layout.height}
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
            return <g className="er-edge" key={edge.key} role="group"
              aria-label={`${edge.constraint.name}: ${source.entity.name} to ${target.entity.name}; ${detail}`}>
              <title>{edge.constraint.name}: {source.entity.schema}.{source.entity.name} → {target.entity.schema}.{target.entity.name}; {detail}</title>
              <path d={edgePath(edge, source, target)} className="er-edge-hit"/>
              <path d={edgePath(edge, source, target)} className="er-edge-line" markerEnd={`url(#${arrow})`}/>
            </g>;
          })}
          {layout.nodes.map(node => (
            <g key={node.key} transform={`translate(${node.x} ${node.y})`} className="er-node"
              role="group" aria-label={`${node.entity.schema}.${node.entity.name}${node.entity.external ? ", external table" : ""}`}>
              <title>{node.entity.schema}.{node.entity.name}</title>
              <rect width={node.width} height={node.height} rx="5" className="er-node-body"/>
              <path d={`M0 5 Q0 0 5 0 H${node.width - 5} Q${node.width} 0 ${node.width} 5 V${erGeometry.header} H0 Z`} className="er-node-header"/>
              <svg x="12" y="5" width={node.width - 24} height="39" overflow="hidden">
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
                  <title>{column.name}: {type}; {column.nullable ? "nullable" : "not null"}{labels.length ? "; " + labels.join(", ") : ""}</title>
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
    <footer className="er-legend">PK primary key · FK foreign key · UQ unique · NN not null · arrow points to referenced table</footer>
  </section>;
}
