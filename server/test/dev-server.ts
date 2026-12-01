// Serveur de développement local (SQLite en mémoire, pas de vrai mail) : `node --experimental-strip-types test/dev-server.ts [port]`.
// `GET /__last_code` renvoie le dernier code « envoyé » (réservé aux tests ; absent du Worker déployé).
import { createServer } from "node:http";
import { DatabaseSync } from "node:sqlite";
import { readFileSync } from "node:fs";
import { handle, type Env } from "../src/index.ts";

const db = new DatabaseSync(":memory:");
db.exec("PRAGMA foreign_keys = ON");
db.exec(readFileSync(new URL("../schema.sql", import.meta.url), "utf8"));
const stmt = (sql: string) => ({
  bind: (...v: unknown[]) => ({
    first: async () => (db.prepare(sql).get(...(v as any[])) as any) ?? null,
    all: async () => ({ results: db.prepare(sql).all(...(v as any[])) as any[] }),
    run: async () => db.prepare(sql).run(...(v as any[])),
    _run: () => db.prepare(sql).run(...(v as any[])),
  }),
});
let last = "";
const env: Env = {
  DB: { prepare: stmt, batch: async (l: any[]) => { db.exec("BEGIN"); try { l.forEach((s) => s._run()); db.exec("COMMIT"); } catch (e) { db.exec("ROLLBACK"); throw e; } } } as any,
  SEND_MAIL: async (_to, code) => { last = code; },
};
const port = Number(process.argv[2] ?? 8787);
createServer(async (req, res) => {
  if (req.url === "/__last_code") { res.end(last); return; }
  const chunks: Buffer[] = [];
  for await (const c of req) chunks.push(c as Buffer);
  const body = chunks.length ? Buffer.concat(chunks) : undefined;
  const r = await handle(new Request(`http://localhost${req.url}`, { method: req.method, headers: req.headers as any, body: ["GET", "HEAD"].includes(req.method!) ? undefined : body }), env);
  res.writeHead(r.status, Object.fromEntries(r.headers));
  res.end(await r.text());
}).listen(port, "127.0.0.1", () => console.log(`écoute sur http://127.0.0.1:${port}`));
