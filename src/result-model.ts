import type { Column, ExecutionEvent, Field, Label, MysqlColumn, ScriptColumn, TerminalReport } from "./ipc/results";

export const resultBudget = { bytes: 4 * 1024 * 1024, cells: 65_536, rows: 4096, commands: 128 };
export interface ResultColumn { name: string; type: string; numeric: boolean }
export interface ResultSet {
  command: string;
  columns: ResultColumn[];
  rows: Field[][];
  received: number;
  truncated?: string;
}
export interface Results {
  sets: ResultSet[];
  completed: { command: string; driverCount: string | null }[];
  bytes: number;
  cells: number;
  rows: number;
  localLimit: boolean;
  omitted?: string;
  cancellationRequested: boolean;
}

export function emptyResults(): Results {
  return { sets: [], completed: [], bytes: 0, cells: 0, rows: 0, localLimit: false, cancellationRequested: false };
}

function label(value: Label): string {
  if ("ascii" in value) return value.ascii;
  if ("assumedUtf8" in value) return value.assumedUtf8;
  return JSON.stringify(value);
}

const mysqlTypes: Record<number, string> = {
  0: "DECIMAL", 1: "TINYINT", 2: "SMALLINT", 3: "INT", 4: "FLOAT", 5: "DOUBLE",
  6: "NULL", 7: "TIMESTAMP", 8: "BIGINT", 9: "MEDIUMINT", 10: "DATE", 11: "TIME",
  12: "DATETIME", 13: "YEAR", 15: "VARCHAR", 16: "BIT", 245: "JSON", 246: "DECIMAL",
  247: "ENUM", 248: "SET", 249: "TINYBLOB", 250: "MEDIUMBLOB", 251: "LONGBLOB",
  252: "BLOB", 253: "VARSTRING", 254: "STRING", 255: "GEOMETRY",
};

function column(value: Column | ScriptColumn | MysqlColumn): ResultColumn {
  if ("typeCode" in value) {
    const numeric = [0, 1, 2, 3, 4, 5, 8, 9, 13, 246].includes(value.typeCode);
    const type = mysqlTypes[value.typeCode] ?? `MySQL type ${value.typeCode}`;
    return { name: label(value.name), type: numeric && (value.flags & 32) ? `${type} UNSIGNED` : type, numeric };
  }
  const type = "typeName" in value ? label(value.typeName) : value.builtinType ?? `OID ${value.oid}`;
  return { name: label(value.name), type, numeric: [20, 21, 23, 26, 700, 701, 1700].includes(value.oid) };
}

export function receiveResult(current: Results, text: string | undefined, bytes: number, query: bigint): Results {
  if (text === undefined) return { ...current, omitted: "The host omitted result output." };
  if (bytes > resultBudget.bytes) return { ...current, localLimit: true };
  const event = JSON.parse(text) as ExecutionEvent;
  if (event.queryId !== query.toString() || event.requestId !== "1") throw new Error("protocol");
  const kind = event.kind;
  if (typeof kind === "string") return kind === "encodingChanged" ? { ...current, omitted: "The server reported an encoding change." } : current;
  if ("cancelRequested" in kind) return { ...current, cancellationRequested: true };
  if ("outputOmitted" in kind) return { ...current, omitted: `The engine omitted output (${kind.outputOmitted.reason}).` };
  if ("commandComplete" in kind) return current.completed.length < resultBudget.commands
    ? { ...current, completed: [...current.completed, kind.commandComplete] } : { ...current, localLimit: true };
  if ("described" in kind) {
    const { command, columns } = kind.described;
    if (current.sets.some((set) => set.command === command)) throw new Error("protocol");
    if (current.bytes + bytes > resultBudget.bytes || current.sets.length >= resultBudget.commands) return { ...current, localLimit: true };
    const metadata = ("statement" in columns ? columns.statement : "script" in columns ? columns.script : columns.mysql).map(column);
    return { ...current, bytes: current.bytes + bytes, sets: [...current.sets, { command, columns: metadata, rows: [], received: 0 }] };
  }
  if ("batch" in kind) {
    const { command, rows } = kind.batch;
    const set = current.sets.find((set) => set.command === command);
    if (!set) return { ...current, omitted: current.omitted ?? "Result metadata is unavailable for a received batch." };
    if (rows.some((row) => row.length !== set.columns.length)) throw new Error("protocol");
    const cells = set.columns.length * rows.length;
    const retain = !current.localLimit && current.bytes + bytes <= resultBudget.bytes
      && current.rows + rows.length <= resultBudget.rows && current.cells + cells <= resultBudget.cells;
    const updated = { ...set, received: set.received + rows.length, rows: retain ? [...set.rows, ...rows] : set.rows };
    return { ...current, sets: current.sets.map((item) => item === set ? updated : item), localLimit: !retain,
      bytes: current.bytes + (retain ? bytes : 0), cells: current.cells + (retain ? cells : 0), rows: current.rows + (retain ? rows.length : 0) };
  }
  if ("truncated" in kind) {
    return { ...current, sets: current.sets.map((set) => set.command === kind.truncated.command
      ? { ...set, truncated: kind.truncated.reason } : set) };
  }
  return current;
}

export function valueText(value: Exclude<Field, null>): string {
  if ("unverifiedText" in value) return label(value.unverifiedText.view);
  if ("array" in value || "undecodable" in value || "float32Bits" in value || "float64Bits" in value
    || "date" in value || "timestamp" in value || "timestampTz" in value) return JSON.stringify(value);
  const scalar: unknown = Object.values(value)[0];
  return typeof scalar === "string" || typeof scalar === "number" || typeof scalar === "boolean" ? String(scalar) : JSON.stringify(value);
}

export function copyRow(row: Field[]): string {
  return row.map((value) => {
    if (value === null) return "NULL";
    const text = valueText(value);
    return text === "" || text === "NULL" || /[\t\r\n"]/.test(text) ? `"${text.replaceAll('"', '""')}"` : text;
  }).join("\t");
}

export function terminalLabel(terminal: TerminalReport | undefined, unknown: boolean): string | undefined {
  if (!terminal) return unknown ? "Outcome unknown" : undefined;
  const kind = terminal.event.kind;
  if (typeof kind !== "object" || !("terminal" in kind)) throw new Error("protocol");
  const { outcome, report } = kind.terminal;
  if (typeof outcome === "object") return "unknown" in outcome ? "Outcome unknown" : "Query failed";
  if (outcome === "succeeded") return "Query completed";
  if (outcome === "timedOutBeforeSubmission" || (outcome === "cancelled" && report.cancellation === "timeout")) return "Query timed out";
  if (outcome === "cancelled" || outcome === "cancelledBeforeSubmission") return "Cancellation confirmed";
  return "Stopped before execution";
}
