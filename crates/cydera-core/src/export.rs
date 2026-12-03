//! Export des données de révision pour qu'une IA (ou un humain) les relise : JSON structuré et résumé Markdown.
//!
//! Pur : aucune entrée/sortie, sauf `load_sessions` qui lit `journal.json` en lecture seule.
//! Les notes de révision ne sont jamais exportées, seulement les sessions et leurs totaux.

use crate::stats::split_days;
use crate::study::{Session, SessionKind};
use chrono::{Duration, NaiveDate};
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// Version du schéma JSON de l'export (à incrémenter si un champ change de sens).
pub const SCHEMA: u32 = 1;

/// Sessions lues sans effet de bord depuis `journal.json` (ou, à défaut, `revisions.json`).
/// Aucun fichier n'est créé ni modifié : sert au mode `cydera --mcp` pendant que l'appli tourne.
pub fn load_sessions() -> Vec<Session> {
    if let Some(j) = crate::files::read("journal.json").and_then(|s| serde_json::from_str::<crate::journal::Journal>(&s).ok())
        && !j.device.is_empty()
    {
        return sorted(j.reindex().state().sessions);
    }
    #[derive(serde::Deserialize)]
    struct Old {
        #[serde(default)]
        sessions: Vec<Session>,
    }
    let old = crate::files::read("revisions.json").and_then(|s| serde_json::from_str::<Old>(&s).ok());
    sorted(old.map(|o| o.sessions).unwrap_or_default())
}

fn sorted(mut v: Vec<Session>) -> Vec<Session> {
    v.sort_by(|a, b| (a.start, &a.id).cmp(&(b.start, &b.id)));
    v
}

/// Filtre de sélection (bornes incluses, matière insensible à la casse).
#[derive(Default, Clone)]
pub struct Filtre {
    pub from: Option<NaiveDate>,
    pub to: Option<NaiveDate>,
    pub subject: Option<String>,
}

impl Filtre {
    fn garde(&self, s: &Session) -> bool {
        self.from.is_none_or(|f| s.day() >= f)
            && self.to.is_none_or(|t| s.day() <= t)
            && self.subject.as_ref().is_none_or(|m| s.subject.to_lowercase() == m.to_lowercase())
    }
}

/// Sessions retenues par le filtre, dans l'ordre chronologique.
pub fn select<'a>(sessions: &'a [Session], f: &Filtre) -> Vec<&'a Session> {
    sessions.iter().filter(|s| f.garde(s)).collect()
}

/// Totaux nets (secondes) d'une sélection : chronométré + ajouté − retiré, jour par jour jamais négatif.
#[derive(Default, Debug, PartialEq)]
pub struct Totaux {
    pub total: i64,
    pub by_subject: BTreeMap<String, i64>,
    pub by_part: BTreeMap<String, i64>,
    pub by_day: BTreeMap<NaiveDate, i64>,
    pub sessions: usize,
}

pub fn totaux(sel: &[&Session]) -> Totaux {
    // net par (jour, matière, partie) avant de borner à 0, pour qu'un retrait n'entame pas un autre jour.
    let mut cells: BTreeMap<(NaiveDate, String, String), i64> = BTreeMap::new();
    let mut t = Totaux::default();
    for s in sel {
        match s.kind {
            SessionKind::Work => {
                t.sessions += 1;
                for (a, b) in split_days(s) {
                    *cells.entry((a.date(), s.subject.clone(), s.part.clone())).or_default() += (b - a).num_seconds();
                }
            }
            SessionKind::Manual | SessionKind::Adjust => {
                *cells.entry((s.day(), s.subject.clone(), s.part.clone())).or_default() += s.secs;
            }
        }
    }
    for ((day, subject, part), secs) in cells {
        let secs = secs.max(0);
        t.total += secs;
        *t.by_subject.entry(subject).or_default() += secs;
        *t.by_part.entry(part).or_default() += secs;
        *t.by_day.entry(day).or_default() += secs;
    }
    t
}

fn minutes(secs: i64) -> i64 {
    (secs + 30).div_euclid(60)
}

fn kind_str(k: SessionKind) -> &'static str {
    match k {
        SessionKind::Work => "timed",
        SessionKind::Manual => "manual_add",
        SessionKind::Adjust => "manual_remove",
    }
}

/// Session au format JSON de l'export (durées en minutes, négatives pour un retrait).
pub fn session_json(s: &Session) -> Value {
    json!({
        "date": s.day().to_string(),
        "start": s.start.format("%Y-%m-%dT%H:%M:%S").to_string(),
        "end": s.end.format("%Y-%m-%dT%H:%M:%S").to_string(),
        "minutes": minutes(s.secs),
        "subject": s.subject,
        "part": s.part,
        "kind": kind_str(s.kind),
    })
}

fn map_minutes<K: ToString>(m: &BTreeMap<K, i64>) -> Value {
    Value::Object(m.iter().map(|(k, v)| (k.to_string(), json!(minutes(*v)))).collect())
}

/// Totaux au format JSON (minutes), sans la liste des sessions.
pub fn totaux_json(t: &Totaux) -> Value {
    json!({
        "total_minutes": minutes(t.total),
        "timed_sessions": t.sessions,
        "by_subject_minutes": map_minutes(&t.by_subject),
        "by_part_minutes": map_minutes(&t.by_part),
        "by_day_minutes": map_minutes(&t.by_day),
    })
}

fn legende() -> Value {
    json!({
        "minutes": "durée en minutes ; négative pour un retrait manuel",
        "kind": "timed = chronométré, manual_add = minutes ajoutées à la main, manual_remove = minutes retirées",
        "totals": "temps net par jour, jamais négatif ; retraits déduits",
    })
}

/// Export complet « depuis toujours » en JSON lisible (schéma versionné).
pub fn export_json(sessions: &[Session], today: NaiveDate) -> String {
    let all: Vec<&Session> = sessions.iter().collect();
    let t = totaux(&all);
    let v = json!({
        "app": "Cydera",
        "schema_version": SCHEMA,
        "exported_on": today.to_string(),
        "first_day": all.first().map(|s| s.day().to_string()),
        "legend": legende(),
        "totals": totaux_json(&t),
        "sessions": all.iter().map(|s| session_json(s)).collect::<Vec<_>>(),
    });
    serde_json::to_string_pretty(&v).unwrap_or_default()
}

fn hm(secs: i64) -> String {
    let m = minutes(secs);
    if m >= 60 { format!("{}h{:02}", m / 60, m % 60) } else { format!("{m} min") }
}

/// Résumé Markdown « depuis toujours » : totaux, matières, 8 dernières semaines, jours récents.
pub fn export_markdown(sessions: &[Session], today: NaiveDate) -> String {
    let all: Vec<&Session> = sessions.iter().collect();
    let t = totaux(&all);
    let mut o = String::new();
    o.push_str("# Journal de révisions (Cydera)\n\n");
    o.push_str(&format!("Export du {today} — {} sessions chronométrées, temps net total **{}**.\n", t.sessions, hm(t.total)));
    if let Some(first) = all.first() {
        o.push_str(&format!("Première session : {}.\n", first.day()));
    }
    o.push_str("\n## Par matière\n\n| Matière | Temps |\n|---|---|\n");
    let mut subj: Vec<_> = t.by_subject.iter().collect();
    subj.sort_by(|a, b| b.1.cmp(a.1).then_with(|| a.0.cmp(b.0)));
    for (s, v) in subj {
        o.push_str(&format!("| {s} | {} |\n", hm(*v)));
    }
    o.push_str("\n## Par partie\n\n| Partie | Temps |\n|---|---|\n");
    let mut parts: Vec<_> = t.by_part.iter().collect();
    parts.sort_by(|a, b| b.1.cmp(a.1).then_with(|| a.0.cmp(b.0)));
    for (p, v) in parts {
        o.push_str(&format!("| {p} | {} |\n", hm(*v)));
    }
    o.push_str("\n## Dernières semaines (lundi → dimanche)\n\n| Semaine du | Temps |\n|---|---|\n");
    let monday = |d: NaiveDate| d - Duration::days(d.format("%u").to_string().parse::<i64>().unwrap_or(1) - 1);
    let mut weeks: BTreeMap<NaiveDate, i64> = BTreeMap::new();
    for (d, v) in &t.by_day {
        *weeks.entry(monday(*d)).or_default() += v;
    }
    for (w, v) in weeks.iter().rev().take(8) {
        o.push_str(&format!("| {w} | {} |\n", hm(*v)));
    }
    o.push_str("\n## Jours récents\n\n| Jour | Temps |\n|---|---|\n");
    for (d, v) in t.by_day.iter().rev().take(14) {
        o.push_str(&format!("| {d} | {} |\n", hm(*v)));
    }
    o.push_str("\n## Sessions (60 dernières)\n\n| Début | Durée | Matière | Partie | Type |\n|---|---|---|---|---|\n");
    for s in all.iter().rev().take(60) {
        o.push_str(&format!(
            "| {} | {} | {} | {} | {} |\n",
            s.start.format("%Y-%m-%d %H:%M"),
            if s.secs < 0 { format!("−{}", hm(-s.secs)) } else { hm(s.secs) },
            s.subject,
            s.part,
            kind_str(s.kind)
        ));
    }
    o.push_str("\nLes données complètes (toutes les sessions) sont dans l'export JSON.\n");
    o
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 11, day).unwrap()
    }
    fn sess(id: &str, day: u32, h: u32, mins: i64, subject: &str, kind: SessionKind) -> Session {
        let start = d(day).and_hms_opt(h, 0, 0).unwrap();
        let (end, secs) = match kind {
            SessionKind::Adjust => (start, -mins * 60),
            _ => (start + Duration::minutes(mins), mins * 60),
        };
        Session { id: id.into(), start, end, secs, subject: subject.into(), part: "Cours".into(), kind }
    }

    fn jeu() -> Vec<Session> {
        vec![
            sess("a", 1, 9, 60, "Algo", SessionKind::Work),
            sess("b", 1, 14, 30, "Algo", SessionKind::Manual),
            sess("c", 1, 20, 10, "Algo", SessionKind::Adjust),
            sess("d", 2, 10, 45, "Réseaux", SessionKind::Work),
        ]
    }

    #[test]
    fn totaux_nets() {
        let s = jeu();
        let all: Vec<&Session> = s.iter().collect();
        let t = totaux(&all);
        assert_eq!(t.total, (60 + 30 - 10 + 45) * 60);
        assert_eq!(t.by_subject["Algo"], 80 * 60);
        assert_eq!(t.by_day[&d(1)], 80 * 60);
        assert_eq!(t.sessions, 2);
    }

    #[test]
    fn retrait_jamais_negatif() {
        let s = [sess("x", 3, 9, 20, "Algo", SessionKind::Adjust)];
        let all: Vec<&Session> = s.iter().collect();
        assert_eq!(totaux(&all).total, 0);
    }

    #[test]
    fn filtre() {
        let s = jeu();
        let f = Filtre { from: Some(d(2)), to: None, subject: Some("réseaux".into()) };
        assert_eq!(select(&s, &f).len(), 1);
        let f = Filtre { subject: Some("ALGO".into()), ..Default::default() };
        assert_eq!(select(&s, &f).len(), 3);
    }

    #[test]
    fn exports() {
        let s = jeu();
        let v: Value = serde_json::from_str(&export_json(&s, d(5))).unwrap();
        assert_eq!(v["schema_version"], SCHEMA);
        assert_eq!(v["sessions"].as_array().unwrap().len(), 4);
        assert_eq!(v["totals"]["total_minutes"], 125);
        assert_eq!(v["sessions"][2]["minutes"], -10);
        let md = export_markdown(&s, d(5));
        assert!(md.contains("| Algo | 1h20 |") && md.contains("2h05"));
        assert!(export_json(&[], d(5)).contains("\"sessions\": []"));
    }
}
