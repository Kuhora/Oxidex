import { constraintKey, relationKey } from "./relational-graph";
import type { Constraint, Entity, RelationalGraph } from "./relational-graph";

export const erGeometry = { width: 344, header: 48, row: 24, padding: 24, verticalGap: 32, lane: 8 } as const;
export type ErNode = { key: string; entity: Entity; x: number; y: number; width: number; height: number };
export type ErEdge = {
  key: string; constraint: Extract<Constraint, { kind: "foreign" }>;
  source: string; target: string; sourceSide: "left" | "right"; targetSide: "left" | "right"; laneX: number;
};
export type ErLayout = { nodes: ErNode[]; edges: ErEdge[]; width: number; height: number };
type Link = Pick<ErEdge, "key" | "constraint" | "source" | "target">;
const compare = (a: string, b: string) => a < b ? -1 : a > b ? 1 : 0;
const nodeHeight = (entity: Entity) => erGeometry.header + Math.max(1, entity.columns.length) * erGeometry.row;

export function layoutErGraph(graph: RelationalGraph): ErLayout {
  const { width, padding, verticalGap, lane } = erGeometry;
  const entities = new Map(graph.entities.map(entity => [relationKey(entity.id), entity]));
  const links: Link[] = graph.constraints.flatMap(constraint => {
    if (constraint.kind !== "foreign") return [];
    const source = relationKey(constraint.source), target = relationKey(constraint.target);
    return entities.has(source) && entities.has(target)
      ? [{ key: constraintKey(constraint), constraint, source, target }] : [];
  }).sort((a, b) => compare(a.key, b.key));
  const adjacent = new Map([...entities.keys()].map(key => [key, new Set<string>()]));
  for (const link of links) {
    if (link.source !== link.target) {
      adjacent.get(link.source)!.add(link.target);
      adjacent.get(link.target)!.add(link.source);
    }
  }
  const priority = (a: string, b: string) =>
    Number(entities.get(a)!.external) - Number(entities.get(b)!.external)
    || adjacent.get(b)!.size - adjacent.get(a)!.size || compare(a, b);
  const visited = new Set<string>();
  const components: { keys: string[]; rank: Map<string, number> }[] = [];
  for (const root of [...entities.keys()].sort(priority)) {
    if (visited.has(root)) continue;
    const keys = [root], rank = new Map([[root, 0]]);
    visited.add(root);
    // Undirected BFS gives every linked pair the same or adjacent rank, including cycles.
    for (let i = 0; i < keys.length; i++) {
      for (const next of [...adjacent.get(keys[i])!].sort(priority)) {
        if (visited.has(next)) continue;
        visited.add(next);
        rank.set(next, rank.get(keys[i])! + 1);
        keys.push(next);
      }
    }
    components.push({ keys, rank });
  }
  components.sort((a, b) => b.keys.length - a.keys.length || priority(a.keys[0], b.keys[0]));

  const nodes: ErNode[] = [], edges: ErEdge[] = [];
  let packX: number = padding, packY: number = padding, rowHeight = 0, maxX: number = padding, maxY: number = padding;
  const packWidth = 3 * width + 4 * padding;
  for (const component of components) {
    const { rank, keys } = component;
    const columns: string[][] = [];
    for (const key of keys) (columns[rank.get(key)!] ??= []).push(key);
    const members = new Set(keys);
    const componentLinks = links.filter(link => members.has(link.source));
    const gutters: Link[][] = columns.map(() => []);
    for (const link of componentLinks) gutters[Math.min(rank.get(link.source)!, rank.get(link.target)!)].push(link);
    // The final gutter is needed for same-rank and self links; empty final gutters add no space.
    const gaps = gutters.map((gutter, i) => gutter.length ? Math.max(64, 32 + lane * gutter.length)
      : i < columns.length - 1 ? padding : 0);
    const componentWidth = columns.length * width + gaps.reduce((sum, gap) => sum + gap, 0);
    const componentHeight = Math.max(...columns.map(keys => keys.reduce(
      (sum, key) => sum + nodeHeight(entities.get(key)!) + verticalGap, -verticalGap)));
    if (packX !== padding && packX + componentWidth + padding > packWidth) {
      packX = padding;
      packY += rowHeight + padding * 2;
      rowHeight = 0;
    }
    let x = packX;
    for (let i = 0; i < columns.length; i++) {
      let y = packY;
      for (const key of columns[i]) {
        const entity = entities.get(key)!, height = nodeHeight(entity);
        nodes.push({ key, entity, x, y, width, height });
        y += height + verticalGap;
      }
      for (let j = 0; j < gutters[i].length; j++) {
        const link = gutters[i][j], a = rank.get(link.source)!, b = rank.get(link.target)!;
        edges.push({ ...link, sourceSide: a > b ? "left" : "right", targetSide: b > a ? "left" : "right",
          laneX: x + width + 16 + j * lane });
      }
      x += width + gaps[i];
    }
    maxX = Math.max(maxX, packX + componentWidth);
    maxY = Math.max(maxY, packY + componentHeight);
    rowHeight = Math.max(rowHeight, componentHeight);
    packX += componentWidth + padding * 2;
  }
  return { nodes, edges, width: Math.max(320, maxX + padding), height: Math.max(180, maxY + padding) };
}

export function edgePath(edge: ErEdge, source: ErNode, target: ErNode): string {
  const pair = edge.constraint.pairs[0];
  const rowY = (node: ErNode, position: number) => {
    const index = node.entity.columns.findIndex(column => column.position === position);
    return node.y + (index < 0 ? erGeometry.header / 2 : erGeometry.header + (index + .5) * erGeometry.row);
  };
  let sy = rowY(source, pair.source.position), ty = rowY(target, pair.target.position);
  const sx = source.x + (edge.sourceSide === "right" ? source.width : 0);
  const tx = target.x + (edge.targetSide === "right" ? target.width : 0);
  if (source.key === target.key && sy === ty) { sy -= 5; ty += 5; }
  // Original lanes are outside all initially placed nodes. Keep a clearance
  // if a later interaction moves an endpoint beyond the lane.
  let laneX = edge.laneX;
  if (edge.sourceSide === "right" && edge.targetSide === "right") laneX = Math.max(laneX, sx + 12, tx + 12);
  else if (edge.sourceSide === "left" && edge.targetSide === "right") laneX = Math.min(sx - 12, Math.max(tx + 12, laneX));
  else laneX = Math.min(tx - 12, Math.max(sx + 12, laneX));
  return `M ${sx} ${sy} H ${laneX} V ${ty} H ${tx}`;
}

export type KeyMark = "PK" | "FK" | "UQ";
export function erKeyMarks(graph: RelationalGraph): Map<string, Map<number, Set<KeyMark>>> {
  const result = new Map<string, Map<number, Set<KeyMark>>>();
  for (const constraint of graph.constraints) {
    const key = relationKey(constraint.source);
    let columns = result.get(key);
    if (!columns) { columns = new Map(); result.set(key, columns); }
    const positions = constraint.kind === "foreign" ? constraint.pairs.map(pair => pair.source.position)
      : constraint.columns.map(column => column.position);
    const mark = constraint.kind === "primary" ? "PK" : constraint.kind === "foreign" ? "FK" : "UQ";
    for (const position of positions) {
      if (!columns.has(position)) columns.set(position, new Set());
      columns.get(position)!.add(mark);
    }
  }
  return result;
}
