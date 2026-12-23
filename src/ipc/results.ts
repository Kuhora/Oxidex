import type { PgArray, QueryId, RequestId, Scalar } from "./requests";

export type PublicError =
  | "unauthorized" | "rawRequired" | "limitExceeded" | "invalidInput" | "busy"
  | "unavailable" | "authentication" | "readOnlyRoleRequired" | "tls" | "transport" | "timeout" | "shutdown"
  | "invalidParameters" | "invalidSql" | "unsupported" | "protocol" | "serverRejected" | "cleanupUnconfirmed";

export type SessionState = "disconnected" | "connecting" | "connected" | "closing" | "closed";
export type TransactionState = "idle" | "inTransaction" | "failedTransaction" | "unknown";
type Origin = "user" | "timeout";
export type Cancellation = "notActive" | { requested: Origin };

export type Label =
  | { ascii: string }
  | { assumedUtf8: string }
  | { uninterpreted: string }
  | { invalidUtf8: string };

type ResultScalar =
  | Scalar
  | { unverifiedText: { format: "text" | "script" | "json" | "jsonb"; view: Label } }
  | { scriptField: string }
  | { unsigned: string }
  | { undecodable: "unsupportedType" | "unsupportedFormat" | "invalidEncoding" };

export type Field = ResultScalar | PgArray<ResultScalar>;

export interface Column {
  name: Label;
  oid: number;
  schema: Label;
  typeName: Label;
  typeModifier: number;
  tableOid: number | null;
  columnId: number | null;
}

export interface ScriptColumn {
  name: Label;
  oid: number;
  typeModifier: number;
  builtinType: string | null;
}

export interface MysqlColumn {
  name: Label;
  typeCode: number;
  flags: number;
  collation: number;
}

export interface ExecutionReport {
  submission: "unknown" | "none" | "prepare" | "execute";
  cancellation: Origin | null;
  delivery: "unknown" | "notAttempted" | "interrupted" | "failed" | "timedOut" | "sent" | "acknowledged";
  sqlstate: string | null;
  outputComplete: boolean;
  previousTransaction: TransactionState;
  transaction: TransactionState;
  session: "reusable" | "retired";
}

export type Outcome =
  | "cancelledBeforeSubmission" | "stoppedBeforeBind" | "succeeded"
  | "timedOutBeforeSubmission" | "cancelled"
  | { failed: PublicError }
  | { unknown: "transportLost" | "serverUncertain" | "deadlineExpired"
      | "cancellationUnconfirmed" | "protocolLost" | "sessionClosing" };

export interface ExecutionEvent {
  requestId: RequestId;
  queryId: QueryId;
  kind:
    | "started"
    | { described: { command: string; columns: { statement: Column[] } | { script: ScriptColumn[] } | { mysql: MysqlColumn[] } } }
    | { batch: { command: string; rows: Field[][] } }
    | { truncated: { command: string; reason: "rowBudget" | "byteBudget" | "batchBytes" | "executionBudget" } }
    | { commandComplete: { command: string; driverCount: string | null } }
    | { outputOmitted: { from: string; reason: "commandLimit" | "metadataLimit" | "consumerStalled" | "interrupted" } }
    | "encodingChanged"
    | { cancelRequested: Origin }
    | { terminal: { outcome: Outcome; report: ExecutionReport } };
}

export interface TerminalReport {
  event: ExecutionEvent;
  transportOutputOmitted: boolean;
  deliveryComplete: boolean;
}
