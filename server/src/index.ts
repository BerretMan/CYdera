// Serveur de classement Cydera (Cloudflare Worker + D1). Aucune donnée en clair sensible :
// l'adresse mail n'est stockée que hachée, le jeton aussi. Les aspects masqués par l'utilisateur
// ne sont jamais envoyés par l'appli ; le serveur les refiltre à la lecture (défense en profondeur).

export interface Env {
  DB: D1Like;
  BREVO_API_KEY?: string;
  BREVO_SENDER?: string;
  /** Injectable en test. */
  SEND_MAIL?: (to: string, code: string) => Promise<void>;
  NOW?: () => number;
}

// Sous-ensemble de D1 utilisé ici (permet un faux D1 en test).
export interface D1Like {
  prepare(sql: string): {
    bind(...v: unknown[]): {
      first<T = Record<string, unknown>>(): Promise<T | null>;
      all<T = Record<string, unknown>>(): Promise<{ results: T[] }>;
      run(): Promise<unknown>;
    };
  };
  batch(stmts: unknown[]): Promise<unknown>;
}

const MAX_DAY = 16 * 3600;
const WEEKS = 8;
const EMAIL_RE = /^[a-z0-9][a-z0-9._-]{0,63}@(etu\.)?cyu\.fr$/;

const json = (body: unknown, status = 200) =>
  new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json", "access-control-allow-origin": "*" } });
const err = (status: number, msg: string) => json({ error: msg }, status);

export async function sha256(s: string): Promise<string> {
  const d = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(s));
  return [...new Uint8Array(d)].map((b) => b.toString(16).padStart(2, "0")).join("");
}
const rand = (n: number) => [...crypto.getRandomValues(new Uint8Array(n))].map((b) => b.toString(16).padStart(2, "0")).join("");

/** « jean-luc.dupont@etu.cyu.fr » → ["Jean-Luc", "Dupont"]. */
export function nameFromEmail(email: string): [string, string] | null {
  const local = email.split("@")[0];
  const i = local.indexOf(".");
  if (i < 1) return null;
  const cap = (s: string) => s.split("-").map((w) => w.charAt(0).toUpperCase() + w.slice(1).toLowerCase()).join("-");
  const p = cap(local.slice(0, i));
  const n = cap(local.slice(i + 1).replaceAll(".", " "));
  return p && n ? [p, n] : null;
}

/** Prénom/nom fournis par le client (lus dans sa messagerie CYU) : lettres, espaces, tirets, apostrophes, 40 max. */
export function cleanName(v: unknown): string | null {
  const s = String(v ?? "").trim().replace(/\s+/g, " ");
  return s.length >= 1 && s.length <= 40 && /^[\p{L}][\p{L} '’-]*$/u.test(s) ? s : null;
}

const flat = (s: string) => s.normalize("NFD").replace(/[\u0300-\u036f]/g, "").toLowerCase().replace(/[^a-z0-9]/g, "");

/** Le nom annoncé doit se retrouver dans l'adresse (prenom.nom@… ou e-initialenom@…) : on ne peut pas se faire passer pour un autre. */
export function nameMatchesEmail(email: string, p: string, n: string): boolean {
  const local = email.split("@")[0].toLowerCase();
  const fromDots = nameFromEmail(email);
  if (fromDots && flat(fromDots[0]) === flat(p) && flat(fromDots[1]) === flat(n)) return true;
  const rest = local.replace(/^e-/, "");
  const want = flat(p).charAt(0) + flat(n);
  return want.length > 1 && flat(rest).startsWith(want) && /^\d*$/.test(flat(rest).slice(want.length));
}

/** Noms donnés par le client (lus dans sa messagerie) s'ils sont valides et cohérents avec l'adresse, sinon ceux de l'adresse (prenom.nom@…). */
export function namesFrom(email: string, b: { prenom?: unknown; nom?: unknown }): [string, string] | null {
  const p = cleanName(b.prenom), n = cleanName(b.nom);
  if (p && n && nameMatchesEmail(email, p, n)) return [p, n];
  return nameFromEmail(email);
}

/** Lundi (YYYY-MM-DD) de la semaine de `d`. */
export function weekStart(d: string): string {
  const t = new Date(d + "T00:00:00Z");
  const back = (t.getUTCDay() + 6) % 7;
  t.setUTCDate(t.getUTCDate() - back);
  return t.toISOString().slice(0, 10);
}
const addDays = (d: string, n: number) => {
  const t = new Date(d + "T00:00:00Z");
  t.setUTCDate(t.getUTCDate() + n);
  return t.toISOString().slice(0, 10);
};
const isDay = (s: unknown): s is string => typeof s === "string" && /^\d{4}-\d{2}-\d{2}$/.test(s) && !isNaN(Date.parse(s));

interface Account {
  id: string; prenom: string; nom: string; display: string; verified: number; participe: number; is_public: number;
  show_total: number; show_subjects: number; show_hours: number; show_streak: number; streak: number | null;
}

async function auth(req: Request, env: Env): Promise<Account | null> {
  const t = /^Bearer ([0-9a-f]{64})$/.exec(req.headers.get("authorization") ?? "")?.[1];
  if (!t) return null;
  return env.DB.prepare("SELECT a.* FROM accounts a JOIN tokens t ON t.account_id = a.id WHERE t.token_hash = ?").bind(await sha256(t)).first<Account>();
}

async function sendMail(env: Env, to: string, code: string) {
  if (env.SEND_MAIL) return env.SEND_MAIL(to, code);
  const r = await fetch("https://api.brevo.com/v3/smtp/email", {
    method: "POST",
    headers: { "api-key": env.BREVO_API_KEY!, "content-type": "application/json" },
    body: JSON.stringify({
      sender: { name: "Cydera", email: env.BREVO_SENDER },
      to: [{ email: to }],
      subject: `Cydera : ton code ${code}`,
      textContent: `Ton code de vérification Cydera : ${code}\nIl expire dans 15 minutes. Si ce n'est pas toi, ignore ce message.`,
    }),
  });
  if (!r.ok) throw new Error("envoi du mail impossible");
}

async function newAccount(env: Env, email: string, names: [string, string], verified: number, now: number): Promise<{ id: string; token: string }> {
  const eh = await sha256(email);
  const token = rand(32);
  const th = await sha256(token);
  const old = await env.DB.prepare("SELECT id, verified FROM accounts WHERE email_hash = ?").bind(eh).first<{ id: string; verified: number }>();
  if (old) {
    // Sans vérification par mail, rien ne prouve que c'est le même élève : on refuse de reprendre le compte.
    if (!verified || !old.verified) throw new Error("adresse déjà utilisée");
    await env.DB.batch([env.DB.prepare("INSERT INTO tokens (token_hash, account_id) VALUES (?,?)").bind(th, old.id)]);
    return { id: old.id, token };
  }
  const id = rand(8);
  await env.DB.batch([
    env.DB.prepare("INSERT INTO accounts (id, email_hash, prenom, nom, display, verified, updated_at) VALUES (?,?,?,?,?,?,?)")
      .bind(id, eh, names[0], names[1], `${names[0]} ${names[1].charAt(0)}.`, verified, now),
    env.DB.prepare("INSERT INTO tokens (token_hash, account_id) VALUES (?,?)").bind(th, id),
  ]);
  return { id, token };
}

export async function handle(req: Request, env: Env): Promise<Response> {
  const url = new URL(req.url);
  const now = env.NOW ? env.NOW() : Date.now();
  const path = url.pathname;
  try {
    if (req.method === "OPTIONS") return new Response(null, { headers: { "access-control-allow-origin": "*", "access-control-allow-headers": "authorization,content-type", "access-control-allow-methods": "GET,POST,PUT,DELETE" } });

    if (path === "/auth/start" && req.method === "POST") {
      const b = (await req.json()) as { email?: string; prenom?: string; nom?: string };
      const email = String(b.email ?? "").trim().toLowerCase();
      if (!EMAIL_RE.test(email)) return err(400, "adresse CYU invalide (…@etu.cyu.fr)");
      const names = namesFrom(email, b);
      if (!names) return err(400, "nom et prénom introuvables : ouvre d'abord l'écran Mails");
      if (!env.BREVO_API_KEY && !env.SEND_MAIL) {
        // Mode « non vérifié » : pas d'envoi de mail possible.
        try { const a = await newAccount(env, email, names, 0, now); return json({ token: a.token, id: a.id, verified: false }); }
        catch (e) { return err(409, (e as Error).message); }
      }
      const eh = await sha256(email);
      const prev = await env.DB.prepare("SELECT sent_at, expires_at, tries FROM codes WHERE email_hash = ?").bind(eh).first<{ sent_at: number; expires_at: number; tries: number }>();
      if (prev && now - prev.sent_at < 60_000) return err(429, "attends une minute avant de redemander un code");
      // Trop d'essais ratés : pas de nouveau code avant l'expiration de l'ancien (sinon le compteur serait remis à zéro).
      if (prev && prev.tries >= 5 && prev.expires_at > now) return err(429, "trop d'essais : réessaie dans quelques minutes");
      // Plafond global d'envois (anti-spam de boîtes mail tierces).
      await env.DB.prepare("DELETE FROM codes WHERE expires_at < ?").bind(now - 3_600_000).run();
      const hourly = await env.DB.prepare("SELECT COUNT(*) AS n FROM codes WHERE sent_at > ?").bind(now - 3_600_000).first<{ n: number }>();
      if ((hourly?.n ?? 0) >= 300) return err(429, "trop de demandes, réessaie plus tard");
      const keepTries = prev && prev.expires_at > now ? prev.tries : 0;
      const code = String(new Uint32Array(crypto.getRandomValues(new Uint32Array(1)))[0] % 1_000_000).padStart(6, "0");
      await env.DB.prepare("INSERT OR REPLACE INTO codes (email_hash, code_hash, expires_at, tries, sent_at) VALUES (?,?,?,?,?)")
        .bind(eh, await sha256(eh + code), now + 15 * 60_000, keepTries, now).run();
      await sendMail(env, email, code);
      return json({ verification: true });
    }

    if (path === "/auth/verify" && req.method === "POST") {
      const b = (await req.json()) as { email?: string; code?: string; prenom?: string; nom?: string };
      const email = String(b.email ?? "").trim().toLowerCase();
      if (!EMAIL_RE.test(email)) return err(400, "adresse CYU invalide");
      const names = namesFrom(email, b);
      if (!names) return err(400, "nom et prénom introuvables");
      const eh = await sha256(email);
      const row = await env.DB.prepare("SELECT * FROM codes WHERE email_hash = ?").bind(eh).first<{ code_hash: string; expires_at: number; tries: number }>();
      if (!row || row.expires_at < now || row.tries >= 5) return err(400, "code expiré : redemande-en un");
      if (row.code_hash !== (await sha256(eh + String(b.code ?? "").trim()))) {
        await env.DB.prepare("UPDATE codes SET tries = tries + 1 WHERE email_hash = ?").bind(eh).run();
        return err(400, "code incorrect");
      }
      await env.DB.prepare("DELETE FROM codes WHERE email_hash = ?").bind(eh).run();
      const a = await newAccount(env, email, names, 1, now);
      return json({ token: a.token, id: a.id, verified: true });
    }

    if (path === "/top" && req.method === "GET") {
      const today = new Date(now).toISOString().slice(0, 10);
      const wk = weekStart(isDay(url.searchParams.get("week")) ? url.searchParams.get("week")! : today);
      const rows = await env.DB.prepare(
        `SELECT a.id, a.display, a.verified, SUM(d.secs) AS secs FROM accounts a JOIN days d ON d.account_id = a.id
         WHERE a.participe = 1 AND a.is_public = 1 AND a.show_total = 1 AND d.day >= ? AND d.day <= ?
         GROUP BY a.id HAVING secs > 0 ORDER BY secs DESC, a.id LIMIT 100`,
      ).bind(wk, addDays(wk, 6)).all<{ id: string; display: string; verified: number; secs: number }>();
      return json({ week: wk, entries: rows.results.map((r) => ({ id: r.id, name: r.display, verified: !!r.verified, secs: r.secs })) });
    }

    const m = /^\/u\/([0-9a-f]{16})$/.exec(path);
    if (m && req.method === "GET") {
      const a = await env.DB.prepare("SELECT * FROM accounts WHERE id = ?").bind(m[1]).first<Account>();
      if (!a || !a.participe || !a.is_public) return json({ private: true });
      const days = await env.DB.prepare("SELECT day, secs, subjects, hours FROM days WHERE account_id = ? ORDER BY day").bind(a.id).all<{ day: string; secs: number; subjects: string | null; hours: string | null }>();
      const out: Record<string, unknown> = { private: false, name: a.display, verified: !!a.verified };
      if (a.show_total) out.days = days.results.map((d) => ({ day: d.day, secs: d.secs }));
      if (a.show_subjects) out.subjects = days.results.filter((d) => d.subjects).map((d) => ({ day: d.day, subjects: JSON.parse(d.subjects!) }));
      if (a.show_hours) out.hours = days.results.filter((d) => d.hours).map((d) => ({ day: d.day, hours: JSON.parse(d.hours!) }));
      if (a.show_streak && a.streak !== null) out.streak = a.streak;
      return json(out);
    }

    if (path === "/me" && req.method === "DELETE") {
      const a = await auth(req, env);
      if (!a) return err(401, "non connecté");
      await env.DB.batch([
        env.DB.prepare("DELETE FROM days WHERE account_id = ?").bind(a.id),
        env.DB.prepare("DELETE FROM tokens WHERE account_id = ?").bind(a.id),
        env.DB.prepare("DELETE FROM accounts WHERE id = ?").bind(a.id),
      ]);
      return json({ ok: true });
    }

    if (path === "/me" && req.method === "PUT") {
      const a = await auth(req, env);
      if (!a) return err(401, "non connecté");
      const b = (await req.json()) as {
        participe: boolean; display: string; public: boolean; total: boolean; subjects: boolean; hours: boolean; streak: boolean;
        payload?: { days?: { day: string; secs: number; subjects?: Record<string, number>; hours?: number[] }[]; streak?: number | null };
      };
      // Retrait : tout est effacé, le compte reste (jeton conservé).
      const on = !!b.participe;
      const display = String(b.display ?? "").replace(/[\p{C}\p{Zl}\p{Zp}]/gu, "").trim().slice(0, 40) || `${a.prenom} ${a.nom.charAt(0)}.`;
      const f = (v: unknown) => (on && v ? 1 : 0);
      const lo = addDays(weekStart(new Date(now).toISOString().slice(0, 10)), -7 * (WEEKS - 1));
      const hi = addDays(new Date(now).toISOString().slice(0, 10), 1);
      const st = [
        env.DB.prepare("DELETE FROM days WHERE account_id = ?").bind(a.id),
        env.DB.prepare(
          "UPDATE accounts SET display=?, participe=?, is_public=?, show_total=?, show_subjects=?, show_hours=?, show_streak=?, streak=?, updated_at=? WHERE id=?",
        ).bind(display, on ? 1 : 0, f(b.public), f(b.total), f(b.subjects), f(b.hours), f(b.streak), on && b.streak && Number.isInteger(b.payload?.streak) ? b.payload!.streak! : null, now, a.id),
      ];
      if (on) {
        for (const d of (b.payload?.days ?? []).slice(0, WEEKS * 7)) {
          if (!isDay(d.day) || d.day < lo || d.day > hi) continue;
          const secs = Math.max(0, Math.min(MAX_DAY, Math.trunc(Number(d.secs) || 0)));
          const subj = b.subjects && d.subjects && typeof d.subjects === "object" && !Array.isArray(d.subjects) ? Object.fromEntries(Object.entries(d.subjects).slice(0, 40).map(([k, v]) => [k.slice(0, 60), Math.max(0, Math.trunc(Number(v) || 0))])) : null;
          const hrs = b.hours && Array.isArray(d.hours) && d.hours.length === 24 ? d.hours.map((v) => Math.max(0, Math.min(3600, Math.trunc(Number(v) || 0)))) : null;
          st.push(env.DB.prepare("INSERT OR REPLACE INTO days (account_id, day, secs, subjects, hours) VALUES (?,?,?,?,?)")
            .bind(a.id, d.day, b.total ? secs : 0, subj && JSON.stringify(subj), hrs && JSON.stringify(hrs)));
        }
      }
      await env.DB.batch(st);
      return json({ ok: true, id: a.id });
    }

    return err(404, "introuvable");
  } catch (e) {
    // Le détail d'une erreur interne (SQL, JSON…) ne sort pas du serveur.
    const msg = (e as Error).message ?? "";
    return err(400, /^(adresse|envoi)/.test(msg) ? msg : "requête invalide");
  }
}

export default { fetch: (req: Request, env: Env) => handle(req, env) };
