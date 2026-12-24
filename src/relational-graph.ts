// A generation-local read model, never an authorization or SQL execution token.
export const graphLimits = {
  entities: 100, attributes: 2000, constraints: 512, foreignKeys: 256,
  keyColumns: 4096, pairsPerForeignKey: 64, retainedBytes: 2 * 1024 * 1024,
  receivedBytes: 8 * 1024 * 1024, pages: 128, pageBytes: 256 * 1024,
  pageMs: 5000, loadMs: 60000,
} as const;

export type RelationalBackend = "postgresql" | "mysql";
export type GraphScope = { backend: RelationalBackend; database: string; schema: string };
export type RelationIdentity =
  | { backend: "postgresql"; oid: number }
  | { backend: "mysql"; schema: string; table: string };
export type ColumnRef = { position: number; name: string };
export type Attribute = ColumnRef & { type: string; typeShortened: boolean; nullable: boolean };
export type Entity = { id: RelationIdentity; schema: string; name: string; columns: Attribute[]; external: boolean };
type EntityInput = Omit<Entity, "external">;
type ConstraintBase = { name: string; source: RelationIdentity };
export type Constraint = ConstraintBase & (
  | { kind: "primary" | "unique"; columns: ColumnRef[] }
  | { kind: "foreign"; target: RelationIdentity; pairs: { source: ColumnRef; target: ColumnRef }[] }
);
export type GraphLimit = keyof typeof graphLimits;
export type PartialReason = GraphLimit | "incomplete" | "inconsistent";
export type RelationalGraph = {
  scope: GraphScope; entities: Entity[]; constraints: Constraint[];
  status: "ready" | "partial"; reasons: PartialReason[];
};

const encoder = new TextEncoder();
const bytes = (value: unknown) => encoder.encode(JSON.stringify(value)).byteLength;
const invalid = (): never => { throw new Error("graphProtocol"); };
const positive = (n: number, max = 0xffffffff) => Number.isInteger(n) && n > 0 && n <= max;
function label(value: string, max = 64): string {
  if (typeof value !== "string" || value.length > max * 2 || !value || value.includes("\0")
    || Array.from(value).length > max) invalid();
  return value;
}
function relation(id: RelationIdentity, backend: RelationalBackend): RelationIdentity {
  if (!id || id.backend !== backend) return invalid();
  if (id.backend === "postgresql") {
    if (!positive(id.oid)) invalid();
    return { backend: id.backend, oid: id.oid };
  }
  return { backend: id.backend, schema: label(id.schema), table: label(id.table) };
}
export function relationKey(id: RelationIdentity): string {
  return id.backend === "postgresql" ? JSON.stringify([id.backend, id.oid])
    : JSON.stringify([id.backend, id.schema, id.table]);
}
export function constraintKey(constraint: Constraint): string {
  return JSON.stringify([relationKey(constraint.source), constraint.kind, constraint.name]);
}
function column(ref: ColumnRef): ColumnRef {
  if (!ref || !positive(ref.position)) return invalid();
  return { position: ref.position, name: label(ref.name) };
}
function distinctColumns(columns: ColumnRef[]) {
  if (new Set(columns.map(c => c.position)).size !== columns.length
    || new Set(columns.map(c => c.name)).size !== columns.length) invalid();
}

// The adapters must supply complete authorized entities and constraints. Raw catalog
// fragments are not admitted, and this model cannot be used to authorize a request.
export class RelationalGraphBuilder {
  readonly #scope: GraphScope;
  readonly #entities = new Map<string, Entity>();
  readonly #names = new Set<string>();
  readonly #constraints = new Map<string, Constraint>();
  readonly #reasons = new Set<PartialReason>();
  #attributes = 0;
  #foreignKeys = 0;
  #keyColumns = 0;
  #retained = 1024; // Conservative allowance for scope, status, reasons and separators.
  #finished = false;

  constructor(scope: GraphScope) {
    if (scope.backend !== "postgresql" && scope.backend !== "mysql") invalid();
    this.#scope = { backend: scope.backend, database: label(scope.database), schema: label(scope.schema) };
    // The fixed envelope also includes the exact, escaped scope.
    this.#retained += bytes(this.#scope);
  }

  #open() { if (this.#finished) invalid(); }

  markPartial(reason: PartialReason): false {
    this.#open();
    this.#reasons.add(reason);
    return false;
  }

  #reserve(value: Entity | Constraint): boolean {
    const charge = bytes(value) + 1;
    if (this.#retained + charge > graphLimits.retainedBytes) return this.markPartial("retainedBytes");
    this.#retained += charge;
    return true;
  }

  addEntity(input: EntityInput): boolean {
    this.#open();
    const id = relation(input.id, this.#scope.backend);
    const key = relationKey(id);
    const schema = label(input.schema), name = label(input.name);
    if (id.backend === "mysql" && (id.schema !== schema || id.table !== name)) invalid();
    if (!Array.isArray(input.columns)) invalid();
    if (this.#entities.has(key)) invalid();
    const qualified = JSON.stringify([schema, name]);
    if (this.#names.has(qualified)) return this.markPartial("inconsistent");
    if (this.#entities.size >= graphLimits.entities) return this.markPartial("entities");
    if (input.columns.length > graphLimits.attributes - this.#attributes) return this.markPartial("attributes");
    const columns = input.columns.map(c => {
      if (typeof c.nullable !== "boolean" || typeof c.typeShortened !== "boolean") invalid();
      return { ...column(c), type: label(c.type, 256), typeShortened: c.typeShortened, nullable: c.nullable };
    });
    distinctColumns(columns);
    columns.sort((a, b) => a.position - b.position);
    const entity = { id, schema, name, columns, external: schema !== this.#scope.schema };
    if (!this.#reserve(entity)) return false;
    this.#entities.set(key, entity);
    this.#names.add(qualified);
    this.#attributes += columns.length;
    return true;
  }

  addConstraint(input: Constraint): boolean {
    this.#open();
    const name = label(input.name), source = relation(input.source, this.#scope.backend);
    const entity = this.#entities.get(relationKey(source));
    if (!entity) return this.markPartial("incomplete");
    if (this.#constraints.size >= graphLimits.constraints) return this.markPartial("constraints");
    const matches = (e: Entity, ref: ColumnRef) => e.columns.some(c => c.position === ref.position && c.name === ref.name);
    let constraint: Constraint;
    let count: number;
    if (input.kind === "foreign") {
      if (!Array.isArray(input.pairs) || !input.pairs.length) invalid();
      if (input.pairs.length > graphLimits.pairsPerForeignKey) return this.markPartial("pairsPerForeignKey");
      if (this.#foreignKeys >= graphLimits.foreignKeys) return this.markPartial("foreignKeys");
      count = input.pairs.length * 2;
      if (count > graphLimits.keyColumns - this.#keyColumns) return this.markPartial("keyColumns");
      const target = relation(input.target, this.#scope.backend);
      const referenced = this.#entities.get(relationKey(target));
      if (!referenced) return this.markPartial("incomplete");
      if (entity.external && referenced.external) invalid();
      const pairs = input.pairs.map(p => ({ source: column(p.source), target: column(p.target) }));
      distinctColumns(pairs.map(p => p.source));
      distinctColumns(pairs.map(p => p.target));
      if (!pairs.every(p => matches(entity, p.source) && matches(referenced, p.target))) {
        return this.markPartial("inconsistent");
      }
      constraint = { kind: "foreign", name, source, target, pairs };
    } else if (input.kind === "primary" || input.kind === "unique") {
      if (!Array.isArray(input.columns) || !input.columns.length) invalid();
      count = input.columns.length;
      if (count > graphLimits.keyColumns - this.#keyColumns) return this.markPartial("keyColumns");
      const columns = input.columns.map(column);
      distinctColumns(columns);
      if (!columns.every(c => matches(entity, c))) return this.markPartial("inconsistent");
      if (input.kind === "primary" && [...this.#constraints.values()].some(c =>
        c.kind === "primary" && relationKey(c.source) === relationKey(source))) invalid();
      constraint = { kind: input.kind, name, source, columns };
    } else return invalid();
    const key = constraintKey(constraint);
    if (this.#constraints.has(key)) invalid();
    if (!this.#reserve(constraint)) return false;
    this.#constraints.set(key, constraint);
    this.#keyColumns += count;
    if (constraint.kind === "foreign") this.#foreignKeys++;
    return true;
  }

  finish(): RelationalGraph {
    this.#open();
    this.#finished = true;
    const linked = new Set<string>();
    for (const constraint of this.#constraints.values()) {
      if (constraint.kind === "foreign") {
        linked.add(relationKey(constraint.source));
        linked.add(relationKey(constraint.target));
      }
    }
    const entities = [...this.#entities.values()].filter(e => !e.external || linked.has(relationKey(e.id)));
    const retained = new Set(entities.map(e => relationKey(e.id)));
    if (entities.length !== this.#entities.size) this.#reasons.add("incomplete");
    const constraints = [...this.#constraints.values()].filter(c => retained.has(relationKey(c.source)));
    const reasons = [...this.#reasons];
    return { scope: this.#scope, entities, constraints, status: reasons.length ? "partial" : "ready", reasons };
  }
}

// A single in-flight page; charge actual encoded bytes before retaining decoded rows.
// Cancellation and terminal/ownership validation remain the catalog transport's duty.
export class GraphLoadBudget {
  readonly #started: number;
  #pages = 0;
  #received = 0;
  #page: { started: number; received: number } | undefined;
  #failure: GraphLimit | undefined;
  #now: number;

  constructor(now: number) {
    if (!Number.isFinite(now)) invalid();
    this.#started = this.#now = now;
  }

  get failure() { return this.#failure; }

  #check(now: number): boolean {
    if (!Number.isFinite(now) || now < this.#now) return invalid();
    this.#now = now;
    if (this.#failure) return false;
    if (now - this.#started >= graphLimits.loadMs) this.#failure = "loadMs";
    else if (this.#page && now - this.#page.started >= graphLimits.pageMs) this.#failure = "pageMs";
    return !this.#failure;
  }

  startPage(now: number): boolean {
    if (this.#page) return invalid();
    if (!this.#check(now)) return false;
    if (this.#pages >= graphLimits.pages) { this.#failure = "pages"; return false; }
    this.#pages++;
    this.#page = { started: now, received: 0 };
    return true;
  }

  receive(byteCount: number, now: number): boolean {
    if (!this.#page || !Number.isSafeInteger(byteCount) || byteCount < 0) return invalid();
    if (!this.#check(now)) return false;
    if (byteCount > graphLimits.pageBytes - this.#page.received) this.#failure = "pageBytes";
    else if (byteCount > graphLimits.receivedBytes - this.#received) this.#failure = "receivedBytes";
    if (this.#failure) return false;
    this.#page.received += byteCount;
    this.#received += byteCount;
    return true;
  }

  endPage(now: number): boolean {
    if (!this.#page) return invalid();
    const accepted = this.#check(now);
    this.#page = undefined;
    return accepted;
  }
}
