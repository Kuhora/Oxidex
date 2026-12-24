import { catalogLimits } from "./catalog-model";
import type { ExecutionEvent, Field, TerminalReport } from "./ipc/results";
import { consume, exchange, loseTransport, requireReply } from "./renderer-transport";

type ErTransport = { exchange: typeof exchange; consume: typeof consume; loseTransport: typeof loseTransport };
const renderer = { exchange, consume, loseTransport };

// A cancelled or over-budget page is abandoned through the existing transport.
// Never return its rows, and always verify the terminal and session state.
export async function readErPage(id: bigint, opcode: number, scope: number, after: number,
  stale: () => boolean, charge: (bytes: number) => boolean, value?: unknown, transport: ErTransport = renderer): Promise<Field[][]> {
  if (stale() || !charge(0)) return [];
  const reply = requireReply(await transport.exchange(opcode, id, (BigInt(scope) << 32n) | BigInt(after), value));
  if (reply.tag !== 3 || reply.body.length !== 8) throw new Error("catalogProtocol");
  const query = new DataView(reply.body.buffer, reply.body.byteOffset, 8).getBigUint64(0);
  if (!query) throw new Error("catalogProtocol");
  let terminal: TerminalReport | undefined;
  let budgetExceeded = false, invalid = false;
  const rows: Field[][] = [];
  const valid = (event: ExecutionEvent | undefined) => event?.queryId === query.toString() && event.requestId === "1";
  const admit = (bytes: number) => {
    if (!charge(bytes)) budgetExceeded = true;
    return !budgetExceeded;
  };
  const abandoned = () => stale() || invalid || !admit(0);
  try {
    await transport.consume(id, query, () => false, abandoned, text => {
      if (!text) { invalid = true; return; }
      try {
        const event = JSON.parse(text) as ExecutionEvent;
        if (!valid(event)) { invalid = true; return; }
        const kind = event.kind;
        if (typeof kind === "object" && "batch" in kind) {
          if (kind.batch.command !== "0" || !Array.isArray(kind.batch.rows)
            || rows.length + kind.batch.rows.length > catalogLimits.page + 1
            || !kind.batch.rows.every(Array.isArray)) { invalid = true; return; }
          rows.push(...kind.batch.rows);
        } else if (kind === "encodingChanged" || (typeof kind === "object" && ("truncated" in kind || "outputOmitted" in kind))) {
          invalid = true;
        }
      } catch { invalid = true; }
    }, text => { terminal = JSON.parse(text) as TerminalReport; }, admit);
  } catch (error) {
    // Once accepted, an unconfirmed terminal must not allow more requests.
    transport.loseTransport();
    throw error;
  }
  const status = terminal?.event?.kind;
  if (!terminal || !valid(terminal.event) || !status || typeof status !== "object" || !("terminal" in status) || !status.terminal?.report)
    throw new Error("catalogProtocol");
  const { outcome, report } = status.terminal;
  if (report.session !== "reusable" || report.transaction !== "idle") throw new Error("catalogRetired");
  if (invalid) throw new Error("catalogProtocol");
  if (stale() || budgetExceeded) return [];
  if (terminal.deliveryComplete !== true || terminal.transportOutputOmitted !== false || report.outputComplete !== true || outcome !== "succeeded")
    throw new Error("graphUnavailable");
  return rows;
}
