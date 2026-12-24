import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { registerHooks } from "node:module";
import { fileURLToPath } from "node:url";
import test from "node:test";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import ts from "typescript";
import { RelationalGraphBuilder } from "../src/relational-graph.ts";

const hook = registerHooks({
  resolve(specifier, context, next) {
    if (context.parentURL?.endsWith("/src/components/ErDiagram.tsx") && ["../er-layout", "../relational-graph"].includes(specifier)
      || context.parentURL?.endsWith("/src/er-layout.ts") && specifier === "./relational-graph") return next(specifier + ".ts", context);
    return next(specifier, context);
  },
  load(url, context, next) {
    if (url.endsWith("/src/components/ErDiagram.tsx")) return {
      shortCircuit: true, format: "module",
      source: ts.transpileModule(readFileSync(fileURLToPath(url), "utf8"), {
        compilerOptions: { jsx: ts.JsxEmit.ReactJSX, module: ts.ModuleKind.ESNext, target: ts.ScriptTarget.ES2022 },
      }).outputText,
    };
    return next(url, context);
  },
});
const { ErDiagram } = await import("../src/components/ErDiagram.tsx");
hook.deregister();
const scope = { backend: "postgresql", database: "fixture", schema: "main" };

test("renders qualified entities, keys, one composite edge and partial metadata safely", () => {
  const b = new RelationalGraphBuilder(scope);
  const id = oid => ({ backend: "postgresql", oid });
  const columns = [
    { position: 1, name: "id", type: "int", typeShortened: false, nullable: false },
    { position: 2, name: "tenant", type: "int", typeShortened: false, nullable: true },
  ];
  b.addEntity({ id: id(1), schema: "main", name: "<script>", columns });
  b.addEntity({ id: id(2), schema: "other", name: "parent", columns });
  b.addConstraint({ kind: "primary", name: "pk", source: id(1), columns });
  b.addConstraint({ kind: "foreign", name: "fk", source: id(1), target: id(2), pairs: columns.map(c => ({ source: c, target: c })) });
  b.markPartial("incomplete");
  const html = renderToStaticMarkup(createElement(ErDiagram, { graph: b.finish() }));
  assert.match(html, /Partial metadata/);
  assert.match(html, /2 tables · 1 relationships/);
  assert.match(html, /&lt;script&gt;/);
  assert.doesNotMatch(html, /<script>/);
  assert.match(html, /other\.parent/);
  assert.match(html, /PK·FK/);
  assert.match(html, /id → id; tenant → tenant/);
  assert.equal((html.match(/class="er-edge"/g) ?? []).length, 1);
  assert.match(html, /aria-label="Diagram zoom"/);
});

test("renders empty graph without SVG or invented relationships", () => {
  const html = renderToStaticMarkup(createElement(ErDiagram, { graph: new RelationalGraphBuilder(scope).finish() }));
  assert.match(html, /No visible tables/);
  assert.doesNotMatch(html, /<svg/);
  assert.doesNotMatch(html, /Partial metadata/);
});
