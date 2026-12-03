//! Serveur MCP (Model Context Protocol) en lecture seule sur les sessions de révision.
//!
//! JSON-RPC 2.0, un message par ligne sur stdin/stdout (`cydera --mcp`). Aucun réseau, aucune
//! écriture, pas de notes : seulement les sessions et leurs totaux, relus à chaque appel.
//! `handle` est pur (il reçoit les sessions par une fonction) pour rester testable.

use crate::export::{Filtre, select, session_json, totaux, totaux_json};
use crate::study::Session;
use chrono::{Datelike, Duration, NaiveDate};
use serde_json::{Value, json};

const PROTOCOL: &str = "2025-06-18";
/// Nombre maximal de sessions renvoyées par appel (évite de noyer le contexte de l'IA).
const LIMITE: usize = 500;

fn tools() -> Value {
    let date = json!({"type": "string", "description": "Date AAAA-MM-JJ"});
    json!([
        {
            "name": "get_sessions",
            "description": "Sessions de révision (chronométrées ou ajoutées à la main), de la plus ancienne à la plus récente. Durées en minutes.",
            "inputSchema": {"type": "object", "properties": {
                "from": date, "to": date,
                "subject": {"type": "string", "description": "Matière exacte (insensible à la casse)"},
                "limit": {"type": "integer", "description": format!("Nombre max de sessions, les plus récentes (défaut 100, max {LIMITE})")}
            }}
        },
        {
            "name": "get_totals",
            "description": "Temps net de révision par matière, partie et jour sur une période.",
            "inputSchema": {"type": "object", "properties": {
                "period": {"type": "string", "enum": ["today", "week", "month", "all"], "description": "Période (défaut all) ; ignorée si from/to sont donnés"},
                "from": date, "to": date,
                "subject": {"type": "string"}
            }}
        },
        {
            "name": "list_subjects",
            "description": "Matières révisées, avec leur temps net total en minutes, décroissant.",
            "inputSchema": {"type": "object", "properties": {}}
        }
    ])
}

fn date_arg(a: &Value, k: &str) -> Result<Option<NaiveDate>, String> {
    match a.get(k).and_then(Value::as_str) {
        None => Ok(None),
        Some(s) => NaiveDate::parse_from_str(s, "%Y-%m-%d").map(Some).map_err(|_| format!("« {k} » doit être au format AAAA-MM-JJ")),
    }
}

fn filtre(a: &Value, today: NaiveDate) -> Result<Filtre, String> {
    let (mut from, mut to) = (date_arg(a, "from")?, date_arg(a, "to")?);
    if from.is_none() && to.is_none() {
        let monday = today - Duration::days(today.weekday().num_days_from_monday() as i64);
        match a.get("period").and_then(Value::as_str).unwrap_or("all") {
            "today" => (from, to) = (Some(today), Some(today)),
            "week" => from = Some(monday),
            "month" => from = today.with_day(1),
            "all" => {}
            p => return Err(format!("période inconnue : {p}")),
        }
    }
    Ok(Filtre { from, to, subject: a.get("subject").and_then(Value::as_str).map(str::to_string) })
}

fn call(name: &str, a: &Value, sessions: &[Session], today: NaiveDate) -> Result<Value, String> {
    match name {
        "get_sessions" => {
            let f = filtre(a, today)?;
            let limit = a.get("limit").and_then(Value::as_u64).unwrap_or(100).clamp(1, LIMITE as u64) as usize;
            let sel = select(sessions, &f);
            let skip = sel.len().saturating_sub(limit);
            Ok(
                json!({"count": sel.len(), "returned": sel.len() - skip, "sessions": sel[skip..].iter().map(|s| session_json(s)).collect::<Vec<_>>()}),
            )
        }
        "get_totals" => {
            let f = filtre(a, today)?;
            Ok(totaux_json(&totaux(&select(sessions, &f))))
        }
        "list_subjects" => {
            let all: Vec<&Session> = sessions.iter().collect();
            let mut v: Vec<_> = totaux(&all).by_subject.into_iter().collect();
            v.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
            Ok(json!({"subjects": v.iter().map(|(s, t)| json!({"subject": s, "minutes": (t + 30) / 60})).collect::<Vec<_>>()}))
        }
        _ => Err(format!("outil inconnu : {name}")),
    }
}

fn ok(id: &Value, result: Value) -> String {
    json!({"jsonrpc": "2.0", "id": id, "result": result}).to_string()
}

fn err(id: &Value, code: i64, msg: &str) -> String {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": msg}}).to_string()
}

/// Traite une ligne JSON-RPC. `None` pour une notification (pas de réponse).
pub fn handle(line: &str, sessions: &dyn Fn() -> Vec<Session>, today: NaiveDate) -> Option<String> {
    let Ok(req) = serde_json::from_str::<Value>(line) else {
        return Some(err(&Value::Null, -32700, "JSON invalide"));
    };
    let id = req.get("id").cloned()?; // sans `id` : notification
    let Some(method) = req.get("method").and_then(Value::as_str) else {
        return Some(err(&id, -32600, "requête invalide"));
    };
    let params = req.get("params").cloned().unwrap_or(Value::Null);
    Some(match method {
        "initialize" => ok(
            &id,
            json!({
                "protocolVersion": params.get("protocolVersion").and_then(Value::as_str).unwrap_or(PROTOCOL),
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "cydera", "version": env!("CARGO_PKG_VERSION")},
                "instructions": "Données de révision de l'élève (lecture seule). Durées en minutes."
            }),
        ),
        "ping" => ok(&id, json!({})),
        "tools/list" => ok(&id, json!({"tools": tools()})),
        "tools/call" => {
            let name = params.get("name").and_then(Value::as_str).unwrap_or("");
            let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
            let (text, is_error) = match call(name, &args, &sessions(), today) {
                Ok(v) => (serde_json::to_string_pretty(&v).unwrap_or_default(), false),
                Err(e) => (e, true),
            };
            ok(&id, json!({"content": [{"type": "text", "text": text}], "isError": is_error}))
        }
        _ => err(&id, -32601, "méthode inconnue"),
    })
}

/// Boucle stdio : une requête par ligne, une réponse par ligne. Rend la main à la fin de stdin.
pub fn run_stdio(today: impl Fn() -> NaiveDate) {
    use std::io::{BufRead, Write};
    let (stdin, mut out) = (std::io::stdin().lock(), std::io::stdout().lock());
    for line in stdin.lines().map_while(Result::ok) {
        if line.trim().is_empty() {
            continue;
        }
        if let Some(r) = handle(&line, &crate::export::load_sessions, today()) {
            let _ = writeln!(out, "{r}");
            let _ = out.flush();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::study::SessionKind;

    fn today() -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 11, 5).unwrap()
    }
    fn data() -> Vec<Session> {
        let start = today().and_hms_opt(9, 0, 0).unwrap();
        vec![Session {
            id: "a".into(),
            start,
            end: start + Duration::minutes(30),
            secs: 1800,
            subject: "Algo".into(),
            part: "TD".into(),
            kind: SessionKind::Work,
        }]
    }
    fn rpc(m: &str, p: Value) -> Value {
        let line = json!({"jsonrpc": "2.0", "id": 1, "method": m, "params": p}).to_string();
        serde_json::from_str(&handle(&line, &data, today()).unwrap()).unwrap()
    }

    #[test]
    fn protocole() {
        assert_eq!(rpc("initialize", json!({}))["result"]["serverInfo"]["name"], "cydera");
        assert_eq!(rpc("tools/list", json!({}))["result"]["tools"].as_array().unwrap().len(), 3);
        assert!(handle(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#, &data, today()).is_none());
        assert_eq!(rpc("nope", json!({}))["error"]["code"], -32601);
        assert!(handle("pas du json", &data, today()).unwrap().contains("-32700"));
    }

    #[test]
    fn outils() {
        let t = rpc("tools/call", json!({"name": "get_totals", "arguments": {"period": "today"}}));
        let txt = t["result"]["content"][0]["text"].as_str().unwrap();
        assert!(txt.contains("\"total_minutes\": 30"), "{txt}");
        let s = rpc("tools/call", json!({"name": "list_subjects", "arguments": {}}));
        assert!(s["result"]["content"][0]["text"].as_str().unwrap().contains("Algo"));
        let bad = rpc("tools/call", json!({"name": "get_sessions", "arguments": {"from": "hier"}}));
        assert_eq!(bad["result"]["isError"], true);
    }
}
