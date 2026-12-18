// IDs are canonical nonzero decimal u64 strings. Only Rust validates authority.
export type ProfileId = string & { readonly profile: unique symbol };
export type SessionId = string & { readonly session: unique symbol };
export type QueryId = string & { readonly query: unique symbol };
export type RequestId = string & { readonly request: unique symbol };

export interface ConnectionConfig {
  host: string;
  port: number;
  database: string;
  username: string;
  password?: string | null;
  tls: "verifyFull" | "disable";
  privateCaHex?: string | null;
  timeoutMs: number;
  frameBytes: number;
}

export interface Dimension {
  lowerBound: number;
  length: number;
}

// Decimal text for 64-bit words, NUMERIC and PostgreSQL epoch offsets.
// UUID and BYTEA are hex. JSON source stays text, including its numbers.
export type Scalar =
  | null
  | { bool: boolean }
  | { int16: number }
  | { int32: number }
  | { bigInt: string }
  | { numeric: string }
  | { float32Bits: number }
  | { float64Bits: string }
  | { text: string }
  | { uuid: string }
  | { bytea: string }
  | { json: string }
  | { jsonb: string }
  | { date: string }
  | { timestamp: string }
  | { timestampTz: string };

export type PgArray<T> = { array: { dimensions: Dimension[]; elements: T[] } };
export type Parameter = Scalar | PgArray<Scalar>;

export interface ExecutionOptions {
  timeoutMs: number;
  maxRows: number;
  maxBytes: number;
  batchRows: number;
}

export type Request =
  | { connect: { profileId: ProfileId; config: ConnectionConfig } }
  | { execute: {
      sessionId: SessionId;
      requestId: RequestId;
      options: ExecutionOptions;
      sql: { statement: { text: string; parameters: Parameter[] } } | { script: string };
    } }
  | { cancel: { sessionId: SessionId; queryId: QueryId } }
  | { close: { sessionId: SessionId } };
