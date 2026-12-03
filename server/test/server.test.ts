import { test } from "node:test";
import assert from "node:assert/strict";
import { DatabaseSync } from "node:sqlite";
import { readFileSync } from "node:fs";
import { handle, nameFromEmail, namesFrom, periodRange, weekStart, type Env } from "../src/index.ts";

// Faux D1 au-dessus de node:sqlite.
function makeDb() {
  const db = new DatabaseSync(":memory:");
  db.exec("PRAGMA foreign_keys = ON");
  db.exec(readFileSync(new URL("../schema.sql", import.meta.url), "utf8"));
  const stmt = (sql: string) => ({
    bind: (...v: unknown[]) => {
      const run = () => db.prepare(sql).run(...(v as any[]));
      return {
        first: async () => (db.prepare(sql).get(...(v as any[])) as any) ?? null,
        all: async () => ({ results: db.prepare(sql).all(...(v as any[])) as any[] }),
        run: async () => run(),
        _run: run,
      };
    },
  });
  return {
    prepare: stmt,
    batch: async (l: any[]) => { db.exec("BEGIN"); try { l.forEach((s) => s._run()); db.exec("COMMIT"); } catch (e) { db.exec("ROLLBACK"); throw e; } },
    raw: db,
  };
}

const NOW = Date.parse("2026-11-12T10:00:00Z"); // jeudi ; lundi = 2026-11-09
function setup(over: Partial<Env> = {}) {
  const db = makeDb();
  const sent: { to: string; code: string }[] = [];
  const env: Env = { DB: db as any, NOW: () => NOW, SEND_MAIL: async (to, code) => { sent.push({ to, code }); }, ...over };
  const call = async (method: string, path: string, body?: unknown, token?: string) => {
    const r = await handle(new Request("https://x" + path, { method, body: body ? JSON.stringify(body) : undefined, headers: token ? { authorization: `Bearer ${token}` } : {} }), env);
    return { status: r.status, body: (await r.json()) as any };
  };
  return { db, env, sent, call };
}
const priv = (o: object = {}) => ({ participe: true, display: "Jean D.", public: true, total: true, subjects: true, hours: true, streak: true, ...o });
const payload = { days: [{ day: "2026-11-10", secs: 3600, subjects: { Maths: 3600 }, hours: Array.from({ length: 24 }, (_, i) => (i === 9 ? 3600 : 0)) }], streak: 3 };

async function signup(t: ReturnType<typeof setup>, email: string) {
  await t.call("POST", "/auth/start", { email });
  const code = t.sent.at(-1)!.code;
  return (await t.call("POST", "/auth/verify", { email, code })).body as { token: string; id: string };
}

test("utilitaires", () => {
  assert.deepEqual(nameFromEmail("jean-luc.dupont@etu.cyu.fr"), ["Jean-Luc", "Dupont"]);
  assert.equal(nameFromEmail("dupont@etu.cyu.fr"), null);
  assert.deepEqual(namesFrom("e-lserrano@etu.cyu.fr", { prenom: "Lucas", nom: "Serrano" }), ["Lucas", "Serrano"]);
  assert.equal(namesFrom("e-lserrano@etu.cyu.fr", {}), null);
  assert.equal(namesFrom("e-lserrano@etu.cyu.fr", { prenom: "Paul", nom: "Martin" }), null); // usurpation refusée
  assert.deepEqual(namesFrom("jean-luc.dupont@etu.cyu.fr", { prenom: "Jean-Luc", nom: "Dupont" }), ["Jean-Luc", "Dupont"]);
  assert.deepEqual(namesFrom("e-jmartin2@etu.cyu.fr", { prenom: "Jean-Luc", nom: "Martin" }), ["Jean-Luc", "Martin"]);
  assert.equal(namesFrom("e-lserrano@etu.cyu.fr", { prenom: "<b>", nom: "x" }), null);
  assert.equal(weekStart("2026-11-15"), "2026-11-09");
  assert.equal(weekStart("2026-11-09"), "2026-11-09");
});

test("vérification par code", async () => {
  const t = setup();
  assert.equal((await t.call("POST", "/auth/start", { email: "jean.dupont@gmail.com" })).status, 400);
  assert.equal((await t.call("POST", "/auth/start", { email: "jean.dupont@etu.cyu.fr" })).status, 200);
  assert.equal((await t.call("POST", "/auth/start", { email: "jean.dupont@etu.cyu.fr" })).status, 429);
  assert.equal((await t.call("POST", "/auth/verify", { email: "jean.dupont@etu.cyu.fr", code: "000000" })).status, 400);
  const ok = await t.call("POST", "/auth/verify", { email: "jean.dupont@etu.cyu.fr", code: t.sent[0].code });
  assert.equal(ok.status, 200);
  assert.equal(ok.body.verified, true);
  assert.match(ok.body.token, /^[0-9a-f]{64}$/);
  // le code est à usage unique
  assert.equal((await t.call("POST", "/auth/verify", { email: "jean.dupont@etu.cyu.fr", code: t.sent[0].code })).status, 400);
});

test("code expiré et trop d'essais", async () => {
  const t = setup();
  await t.call("POST", "/auth/start", { email: "a.b@etu.cyu.fr" });
  for (let i = 0; i < 5; i++) await t.call("POST", "/auth/verify", { email: "a.b@etu.cyu.fr", code: "111111" });
  assert.equal((await t.call("POST", "/auth/verify", { email: "a.b@etu.cyu.fr", code: t.sent[0].code })).status, 400);
  const t2 = setup({ NOW: () => NOW });
  await t2.call("POST", "/auth/start", { email: "a.b@etu.cyu.fr" });
  t2.env.NOW = () => NOW + 16 * 60_000;
  assert.equal((await t2.call("POST", "/auth/verify", { email: "a.b@etu.cyu.fr", code: t2.sent[0].code })).status, 400);
});

test("mode non vérifié : preuve d'accès à la boîte obligatoire et reprise du compte", async () => {
  const t = setup({ SEND_MAIL: undefined });
  const email = "e-lserrano@etu.cyu.fr", nm = { prenom: "Lucas", nom: "Serrano" };
  const proof = "a".repeat(64), autre = "b".repeat(64);
  assert.equal((await t.call("POST", "/auth/start", { email, ...nm })).status, 409); // sans preuve
  const a = await t.call("POST", "/auth/start", { email, ...nm, proof });
  assert.equal(a.body.verified, false);
  // autre appareil du même élève : même preuve → même compte, nouveau jeton
  const b = await t.call("POST", "/auth/start", { email, ...nm, proof });
  assert.equal(b.status, 200);
  assert.equal(b.body.id, a.body.id);
  assert.notEqual(b.body.token, a.body.token);
  // quelqu'un d'autre : mauvaise preuve → refusé
  assert.equal((await t.call("POST", "/auth/start", { email, ...nm, proof: autre })).status, 409);
});

test("périodes du classement", () => {
  assert.deepEqual(periodRange("day", "2026-11-12"), ["2026-11-12", "2026-11-12"]);
  assert.deepEqual(periodRange("week", "2026-11-12"), ["2026-11-09", "2026-11-15"]);
  assert.deepEqual(periodRange("month", "2026-02-10"), ["2026-02-01", "2026-02-28"]);
  assert.deepEqual(periodRange("semester", "2026-11-12"), ["2026-09-01", "2027-01-31"]);
  assert.deepEqual(periodRange("semester", "2027-01-05"), ["2026-09-01", "2027-01-31"]);
  assert.deepEqual(periodRange("semester", "2027-03-05"), ["2027-02-01", "2027-08-31"]);
});

test("/top par période", async () => {
  const t = setup();
  const a = await signup(t, "jean.dupont@etu.cyu.fr");
  await t.call("PUT", "/me", priv({ payload: { days: [{ day: "2026-11-02", secs: 600 }, { day: "2026-11-12", secs: 1200 }] } }), a.token);
  const secs = async (q: string) => (await t.call("GET", "/top?" + q)).body.entries[0]?.secs;
  assert.equal(await secs("period=day&date=2026-11-12"), 1200);
  assert.equal(await secs("period=week&date=2026-11-12"), 1200);
  assert.equal(await secs("period=month&date=2026-11-12"), 1800);
  assert.equal(await secs("period=semester&date=2026-11-12"), 1800);
  assert.equal((await t.call("GET", "/top?period=year")).status, 400);
});

test("classement : seuls les profils publics avec total", async () => {
  const t = setup();
  const a = await signup(t, "jean.dupont@etu.cyu.fr");
  const b = await signup(t, "paul.martin@etu.cyu.fr");
  const c = await signup(t, "lea.durand@etu.cyu.fr");
  await t.call("PUT", "/me", priv({ payload }), a.token);
  await t.call("PUT", "/me", priv({ display: "Paul M.", payload: { days: [{ day: "2026-11-11", secs: 7200 }] } }), b.token);
  await t.call("PUT", "/me", priv({ display: "Léa D.", public: false, payload }), c.token);
  const top = await t.call("GET", "/top?week=2026-11-12");
  assert.deepEqual(top.body.entries.map((e: any) => [e.name, e.secs]), [["Paul M.", 7200], ["Jean D.", 3600]]);
  assert.equal(top.body.week, "2026-11-09");
  // semaine précédente : vide
  assert.equal((await t.call("GET", "/top?week=2026-11-02")).body.entries.length, 0);
});

test("aspects masqués jamais stockés ni servis", async () => {
  const t = setup();
  const a = await signup(t, "jean.dupont@etu.cyu.fr");
  await t.call("PUT", "/me", priv({ subjects: false, hours: false, streak: false, payload }), a.token);
  const stored = JSON.parse(JSON.stringify(t.db.raw.prepare("SELECT subjects, hours FROM days").all()));
  assert.deepEqual(stored, [{ subjects: null, hours: null }]);
  const p = (await t.call("GET", `/u/${a.id}`)).body;
  assert.equal(p.subjects, undefined); assert.equal(p.hours, undefined); assert.equal(p.streak, undefined);
  assert.equal(p.days[0].secs, 3600);
  // tout visible
  await t.call("PUT", "/me", priv({ payload }), a.token);
  const q = (await t.call("GET", `/u/${a.id}`)).body;
  assert.equal(q.subjects[0].subjects.Maths, 3600);
  assert.equal(q.hours[0].hours[9], 3600);
  assert.equal(q.streak, 3);
});

test("profil privé ou retrait : plus rien", async () => {
  const t = setup();
  const a = await signup(t, "jean.dupont@etu.cyu.fr");
  await t.call("PUT", "/me", priv({ payload }), a.token);
  await t.call("PUT", "/me", priv({ public: false, payload }), a.token);
  assert.equal((await t.call("GET", `/u/${a.id}`)).body.private, true);
  await t.call("PUT", "/me", priv({ participe: false }), a.token);
  assert.equal((t.db.raw.prepare("SELECT COUNT(*) AS n FROM days").get() as any).n, 0);
  assert.equal((await t.call("GET", `/u/${a.id}`)).body.private, true);
});

test("bornes : 16 h max, jours hors fenêtre ignorés", async () => {
  const t = setup();
  const a = await signup(t, "jean.dupont@etu.cyu.fr");
  await t.call("PUT", "/me", priv({ payload: { days: [{ day: "2026-11-10", secs: 99999 }, { day: "2026-11-20", secs: 10 }, { day: "2020-01-01", secs: 10 }, { day: "n'importe", secs: 1 }] } }), a.token);
  const rows = JSON.parse(JSON.stringify(t.db.raw.prepare("SELECT day, secs FROM days").all()));
  assert.deepEqual(rows, [{ day: "2026-11-10", secs: 16 * 3600 }]);
});

test("authentification et suppression du compte", async () => {
  const t = setup();
  const a = await signup(t, "jean.dupont@etu.cyu.fr");
  assert.equal((await t.call("PUT", "/me", priv(), "0".repeat(64))).status, 401);
  assert.equal((await t.call("PUT", "/me", priv())).status, 401);
  await t.call("PUT", "/me", priv({ payload }), a.token);
  assert.equal((await t.call("DELETE", "/me", undefined, a.token)).status, 200);
  assert.equal((t.db.raw.prepare("SELECT COUNT(*) AS n FROM accounts").get() as any).n, 0);
  assert.equal((t.db.raw.prepare("SELECT COUNT(*) AS n FROM days").get() as any).n, 0);
  assert.equal((await t.call("PUT", "/me", priv(), a.token)).status, 401);
});

test("deuxième appareil : nouveau jeton, même compte", async () => {
  const t = setup();
  const a = await signup(t, "jean.dupont@etu.cyu.fr");
  t.env.NOW = () => NOW + 120_000;
  const b = await signup(t, "jean.dupont@etu.cyu.fr");
  assert.equal(a.id, b.id);
  assert.notEqual(a.token, b.token);
  assert.equal((await t.call("PUT", "/me", priv(), a.token)).status, 200);
  assert.equal((await t.call("PUT", "/me", priv(), b.token)).status, 200);
});

test("rang de l'appelant dans /top", async () => {
  const t = setup();
  const a = await signup(t, "jean.dupont@etu.cyu.fr");
  const b = await signup(t, "paul.martin@etu.cyu.fr");
  const c = await signup(t, "lea.durand@etu.cyu.fr");
  const day = (secs: number) => ({ payload: { days: [{ day: "2026-11-11", secs }] } });
  await t.call("PUT", "/me", priv(day(3000)), a.token);
  await t.call("PUT", "/me", priv({ display: "Paul M.", ...day(5000) }), b.token);
  await t.call("PUT", "/me", priv({ display: "Léa D.", ...day(4000) }), c.token);
  const q = "/top?period=week&date=2026-11-12";
  assert.equal((await t.call("GET", q)).body.me, undefined); // anonyme : pas de rang
  const ma = (await t.call("GET", q, undefined, a.token)).body.me;
  assert.deepEqual([ma.rank, ma.secs, ma.ahead.name, ma.ahead.secs], [3, 3000, "Léa D.", 4000]); // devant : le plus proche
  const mb = (await t.call("GET", q, undefined, b.token)).body.me;
  assert.deepEqual([mb.rank, mb.ahead], [1, null]);
  // pas visible au classement : pas de rang
  await t.call("PUT", "/me", priv({ public: false, ...day(3000) }), a.token);
  assert.equal((await t.call("GET", q, undefined, a.token)).body.me, null);
});

test("présence « en train de réviser »", async () => {
  const t = setup();
  const a = await signup(t, "jean.dupont@etu.cyu.fr");
  const b = await signup(t, "paul.martin@etu.cyu.fr");
  await t.call("PUT", "/me", priv({ payload }), a.token);
  await t.call("PUT", "/me", priv({ display: "Paul M.", payload }), b.token);
  assert.equal((await t.call("PUT", "/me/presence", { subject: "ALGO" })).status, 401);
  assert.equal((await t.call("PUT", "/me/presence", { subject: "ALGO" }, a.token)).body.live, true);
  await t.call("PUT", "/me/presence", { subject: "  Réseaux \n avancés très long " }, b.token);
  const live = (await t.call("GET", "/live")).body.entries;
  assert.deepEqual(live.map((e: any) => [e.name, e.subject]).sort(), [["Jean D.", "ALGO"], ["Paul M.", "Réseaux avan"]]);
  // signal périmé après 15 min
  t.env.NOW = () => NOW + 16 * 60_000;
  assert.equal((await t.call("GET", "/live")).body.entries.length, 0);
  t.env.NOW = () => NOW;
  // arrêt explicite
  await t.call("PUT", "/me/presence", { subject: null }, a.token);
  assert.deepEqual((await t.call("GET", "/live")).body.entries.map((e: any) => e.name), ["Paul M."]);
  // profil privé : jamais listé, et la présence existante est effacée
  await t.call("PUT", "/me", priv({ display: "Paul M.", public: false, payload }), b.token);
  assert.equal((await t.call("GET", "/live")).body.entries.length, 0);
  assert.equal((await t.call("PUT", "/me/presence", { subject: "ALGO" }, b.token)).body.live, false);
  assert.equal((await t.call("GET", "/live")).body.entries.length, 0);
});
