import type { CatalogCandidate } from "./catalog-model";

export function quoteIdentifier(value: string) {
  return '"' + value.replaceAll('"', '""') + '"';
}

const keywords = (`ADD ALL ALTER ANALYZE AND ANY AS ASC BEGIN BETWEEN BY CALL CASE CAST CHECK COLLATE COLUMN COMMIT CONFLICT CONSTRAINT
  COPY CREATE CROSS CURRENT_DATE CURRENT_TIMESTAMP CURRENT_USER DATABASE DEFAULT DELETE DESC DISTINCT DO DROP ELSE END EXCEPT EXECUTE
  EXISTS EXPLAIN FALSE FETCH FOR FOREIGN FROM FULL GENERATED GRANT GROUP HAVING ILIKE IN INDEX INNER INSERT INTERSECT INTO IS JOIN LATERAL
  LEFT LIKE LIMIT MATERIALIZED MERGE NOT NULL NULLS OFFSET ON ONLY OR ORDER OUTER OVER PARTITION PRIMARY RECURSIVE REFERENCES RELEASE
  RETURNING REVOKE RIGHT ROLLBACK SAVEPOINT SCHEMA SELECT SET SHOW TABLE THEN TRANSACTION TRIGGER TRUE TRUNCATE UNION UNIQUE UPDATE
  USING VALUES VIEW WHEN WHERE WINDOW WITH`).split(/\s+/).sort();
const keywordSet = new Set(keywords);
const cautions = new Set(["ALTER", "CALL", "COPY", "DELETE", "DO", "DROP", "EXECUTE", "GRANT", "INSERT", "INTO", "MERGE", "REVOKE", "TRUNCATE", "UPDATE"]);
const maxRuns = 4096;

type Kind = "comment" | "string" | "number" | "word" | "plain";
interface Token { kind: Kind; start: number; end: number }

function* tokens(sql: string): Generator<Token> {
  const word = /[\p{L}_\u0080-\uFFFF][\p{L}\d_$\u0080-\uFFFF]*/uy;
  const number = /(?:\d+(?:\.\d*)?|\.\d+)(?:e[+-]?\d+)?|\$\d+/iy;
  const dollar = /\$(?:[a-zA-Z_\u0080-\uFFFF][a-zA-Z_0-9\u0080-\uFFFF]*)?\$/y;
  let end = 0;
  while (end < sql.length) {
    const start = end;
    const first = sql[start];
    let kind: Kind = "plain";
    if (sql.startsWith("--", start)) {
      kind = "comment";
      const next = sql.indexOf("\n", start + 2);
      end = next === -1 ? sql.length : next;
    } else if (sql.startsWith("/*", start)) {
      kind = "comment";
      let depth = 1;
      end += 2;
      while (end < sql.length && depth) {
        if (sql.startsWith("/*", end)) { depth++; end += 2; }
        else if (sql.startsWith("*/", end)) { depth--; end += 2; }
        else end++;
      }
    } else {
      const escapedString = (first === "e" || first === "E") && sql[start + 1] === "'";
      dollar.lastIndex = start;
      const delimiter = first === "$" ? dollar.exec(sql)?.[0] : undefined;
      if (delimiter) {
        kind = "string";
        const next = sql.indexOf(delimiter, start + delimiter.length);
        end = next === -1 ? sql.length : next + delimiter.length;
      } else if (first === "'" || first === '"' || escapedString) {
        kind = "string";
        const quote = escapedString ? "'" : first;
        end += escapedString ? 2 : 1;
        while (end < sql.length) {
          const character = sql[end++];
          if (escapedString && character === "\\") end = Math.min(end + 1, sql.length);
          if (character === quote) {
            if (sql[end] !== quote) break;
            end++;
          }
        }
      } else {
        word.lastIndex = number.lastIndex = start;
        if (word.test(sql)) { kind = "word"; end = word.lastIndex; }
        else if (number.test(sql)) { kind = "number"; end = number.lastIndex; }
        else end++;
      }
    }
    yield { kind, start, end };
  }
}

export function highlightSql(sql: string) {
  const runs: { start: number; end: number; kind: "keyword" | "comment" | "string" | "number" }[] = [];
  for (const token of tokens(sql)) {
    if (token.kind === "plain") continue;
    if (token.kind === "word") {
      if (!keywordSet.has(sql.slice(token.start, token.end).toUpperCase())) continue;
      runs.push({ ...token, kind: "keyword" });
    } else runs.push({ ...token, kind: token.kind });
    if (runs.length === maxRuns) break;
  }
  return runs;
}

export function cautionedSql(sql: string) {
  const found = new Set<string>();
  for (const token of tokens(sql)) {
    if (token.kind !== "word") continue;
    const word = sql.slice(token.start, token.end).toUpperCase();
    if (cautions.has(word)) found.add(word);
  }
  return [...found];
}

export function completeSql(sql: string, cursor: number, catalog: readonly CatalogCandidate[] = []) {
  let start = cursor;
  let end = cursor;
  const preceding: Token[] = [];
  const identifier = (token: Token) => token.kind === "word" || (token.kind === "string" && sql[token.start] === '"');
  let last: Token | undefined;
  for (const token of tokens(sql)) {
    if (token.start >= cursor) {
      if (token.start === cursor && identifier(token)) last = token;
      break;
    }
    if (token.end >= cursor && (token.kind === "comment" || (token.kind === "string" && !identifier(token)))) {
      return { start, end, words: [] };
    }
    if (token.kind === "plain" && /[ \t\r\n\f\v]/.test(sql[token.start])) continue;
    preceding.push(token);
    if (preceding.length > 6) preceding.shift();
    if (token.end >= cursor && identifier(token)) last = token;
  }
  if (last) {
    if (last.start < cursor) preceding.pop();
    start = last.start;
    end = last.end;
  }
  if (/^[ \t\r\n\f\v]*\./.test(sql.slice(end))) return { start, end, words: [] };
  const parts = [sql.slice(start, cursor)];
  while (parts.length < 3) {
    const delimiter = preceding.pop();
    const prior = preceding.pop();
    if (!delimiter || !prior || delimiter.kind !== "plain" || sql[delimiter.start] !== "." || !identifier(prior)) break;
    start = prior.start;
    parts.unshift(sql.slice(prior.start, prior.end));
  }
  const prefix = parts[0].toUpperCase();
  const words = parts.length === 1 && !prefix.startsWith('"')
    ? keywords.filter((word) => word.startsWith(prefix) && word !== prefix).slice(0, 8) : [];
  if (parts.length > 1 || parts[0] !== "") {
    const relationPosition = /\b(?:from|join|update|into|table)\s+$/i.test(sql.slice(0, start));
    for (const { path, kind } of catalog) {
      if (relationPosition && kind === "column") continue;
      const suffix = path.slice(-parts.length);
      if (suffix.length !== parts.length || !parts.every((part, index) => {
        const quoted = part.startsWith('"');
        const query = quoted ? part.slice(1).replace(/""|"/g, (quote) => quote.length === 2 ? '"' : "") : part.toLowerCase();
        const name = quoted ? suffix[index] : suffix[index].toLowerCase();
        return index === parts.length - 1 ? name.startsWith(query) : name === query;
      })) continue;
      const choice = path.map(quoteIdentifier).join(".");
      if (words.includes(choice) || choice === sql.slice(start, end)) continue;
      if (words.length === 8) words.pop();
      words.push(choice);
      if (words.length === 8) break;
    }
  }
  return { start, end, words };
}

export function indentation(sql: string, cursor: number) {
  const start = cursor > 0 ? sql.lastIndexOf("\n", cursor - 1) + 1 : 0;
  const line = sql.slice(start, cursor);
  const indent = /^[\t ]*/.exec(line)?.[0] ?? "";
  return `\n${indent}${line.trimEnd().endsWith("(") ? "  " : ""}`;
}
