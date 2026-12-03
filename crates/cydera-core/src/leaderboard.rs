//! Classement : agrégats de révision envoyés au serveur, filtrés par les réglages de confidentialité.
//!
//! La confidentialité est appliquée **à la source** : ce qui est masqué n'est jamais calculé dans
//! la charge utile, donc jamais envoyé. Les notes ne sortent jamais. Aucune entrée/sortie ici.

use crate::stats::{split_days, streak};
use crate::study::{Session, SessionKind};
use chrono::{Duration, NaiveDate, NaiveDateTime, Timelike};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Plafond par jour accepté (cohérent avec la borne du serveur).
pub const MAX_DAY_SECS: i64 = 16 * 3600;
/// Nombre de semaines d'historique envoyées.
/// Jours d'historique envoyés au serveur : un semestre et sa marge.
pub const KEEP_DAYS: i64 = 190;

/// Comment le nom est montré aux autres.
#[derive(Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug)]
#[serde(rename_all = "snake_case")]
pub enum NomAffiche {
    /// « Prénom Nom ».
    Complet,
    /// « Prénom N. ».
    #[default]
    Initiale,
    /// Pseudo libre (`Privacy::pseudo`).
    Pseudo,
}

/// Réglages de confidentialité. Tout élève connecté est inscrit d'office (nom abrégé, total de la semaine) ;
/// matières, horaires et série suivent le réglage unique « profil public ».
#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(default)]
pub struct Privacy {
    /// Participer au classement (non = rien n'est envoyé, le serveur efface tout).
    pub participe: bool,
    pub nom: NomAffiche,
    pub pseudo: String,
    /// Compte GitHub dont la photo s'affiche au classement (vide = pas de photo). Jamais vérifié :
    /// c'est un simple nom public, la photo est celle que GitHub publie pour lui.
    pub github: String,
    /// Profil visible des autres (non = absent du classement et profil fermé).
    pub profil_public: bool,
    pub total: bool,
    pub matieres: bool,
    pub horaires: bool,
    pub serie: bool,
    /// Compter les minutes ajoutées/retirées à la main (hors chrono).
    pub compter_manuel: bool,
    /// L'élève a supprimé son inscription : l'inscription automatique ne la refait pas toute seule.
    pub desinscrit: bool,
}

impl Default for Privacy {
    fn default() -> Self {
        Self {
            participe: true,
            nom: NomAffiche::default(),
            pseudo: String::new(),
            github: String::new(),
            profil_public: true,
            total: true,
            matieres: true,
            horaires: true,
            serie: true,
            compter_manuel: true,
            desinscrit: false,
        }
    }
}

impl Privacy {
    /// Réglage unique présenté à l'élève : « mon profil est public dans le classement ».
    pub fn public(&self) -> bool {
        self.participe && self.profil_public
    }

    /// Applique le réglage unique : participation, visibilité, temps total, matières, horaires et série
    /// suivent ensemble (tout ou rien) ; les minutes manuelles comptent.
    pub fn set_public(&mut self, v: bool) {
        self.participe = v;
        self.profil_public = v;
        self.total = v;
        self.matieres = v;
        self.horaires = v;
        self.serie = v;
        self.compter_manuel = true;
    }

    /// Vrai si les réglages détaillés suivent bien le réglage unique (sinon on les remet d'équerre).
    pub fn coherent(&self) -> bool {
        let v = self.public();
        self.total == v && self.matieres == v && self.horaires == v && self.serie == v && self.compter_manuel
    }
}

/// Agrégat d'une journée.
#[derive(Clone, PartialEq, Serialize, Deserialize, Debug, Default)]
pub struct DayAgg {
    pub day: NaiveDate,
    /// Secondes nettes (0 si « total » est masqué).
    pub secs: i64,
    /// Secondes par matière (vide si « matières » est masqué).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub subjects: BTreeMap<String, i64>,
    /// Secondes par heure de la journée, 24 valeurs (vide si « horaires » est masqué).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hours: Vec<i64>,
}

/// Ce que l'appareil envoie au serveur.
#[derive(Clone, PartialEq, Serialize, Deserialize, Debug, Default)]
pub struct Payload {
    pub days: Vec<DayAgg>,
    /// Série de jours consécutifs (absent si masquée).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub streak: Option<u32>,
}

/// Construit la charge utile des `KEEP_DAYS` derniers jours, filtrée par `p`.
/// Vide si l'utilisateur ne participe pas.
pub fn build(sessions: &[Session], today: NaiveDate, p: &Privacy) -> Payload {
    if !p.participe {
        return Payload::default();
    }
    let from = today - Duration::days(KEEP_DAYS);
    let mut days: BTreeMap<NaiveDate, DayAgg> = BTreeMap::new();
    for s in sessions {
        match s.kind {
            SessionKind::Work => {
                for (a, b) in split_days(s) {
                    let secs = (b - a).num_seconds();
                    if let Some(e) = entry(&mut days, a.date(), from, today) {
                        e.secs += secs;
                        if p.matieres {
                            *e.subjects.entry(s.subject.clone()).or_default() += secs;
                        }
                        if p.horaires {
                            add_hours(&mut e.hours, a, b);
                        }
                    }
                }
            }
            SessionKind::Manual | SessionKind::Adjust if p.compter_manuel => {
                if let Some(e) = entry(&mut days, s.day(), from, today) {
                    e.secs += s.secs;
                    if p.matieres {
                        *e.subjects.entry(s.subject.clone()).or_default() += s.secs;
                    }
                }
            }
            _ => {}
        }
    }
    let mut out: Vec<DayAgg> = days.into_values().collect();
    for e in &mut out {
        e.secs = e.secs.clamp(0, MAX_DAY_SECS);
        e.subjects.retain(|_, t| *t > 0);
        if !p.total {
            e.secs = 0;
        }
    }
    out.retain(|e| e.secs > 0 || !e.subjects.is_empty() || e.hours.iter().any(|h| *h > 0));
    Payload { days: out, streak: p.serie.then(|| streak(sessions, today)) }
}

fn entry(days: &mut BTreeMap<NaiveDate, DayAgg>, d: NaiveDate, from: NaiveDate, today: NaiveDate) -> Option<&mut DayAgg> {
    (d >= from && d <= today).then(|| days.entry(d).or_insert_with(|| DayAgg { day: d, ..Default::default() }))
}

fn add_hours(hours: &mut Vec<i64>, a: NaiveDateTime, b: NaiveDateTime) {
    if hours.is_empty() {
        hours.resize(24, 0);
    }
    let mut t = a;
    while t < b {
        let next = (t.date().and_hms_opt(t.hour(), 0, 0).unwrap() + Duration::hours(1)).min(b);
        hours[t.hour() as usize] += (next - t).num_seconds();
        t = next;
    }
}

/// Prénom et nom déduits d'une adresse `prenom.nom@…` (sans accent ni tiret perdus : « jean-luc.dupont »
/// donne « Jean-Luc » / « Dupont »). `None` si l'adresse n'a pas la forme attendue.
pub fn nom_depuis_adresse(addr: &str) -> Option<(String, String)> {
    let local = addr.split('@').next()?.trim();
    let (p, n) = local.split_once('.')?;
    let cap = |s: &str| {
        s.split('-')
            .map(|w| {
                let mut c = w.chars();
                c.next().map(|f| f.to_uppercase().collect::<String>() + &c.as_str().to_lowercase()).unwrap_or_default()
            })
            .collect::<Vec<_>>()
            .join("-")
    };
    let (p, n) = (cap(p), cap(&n.replace('.', " ")));
    (!p.is_empty() && !n.is_empty()).then_some((p, n))
}

/// Nom montré selon le réglage. `pseudo` retombe sur l'initiale s'il est vide.
pub fn nom_affiche(prenom: &str, nom: &str, p: &Privacy) -> String {
    let initiale = || format!("{prenom} {}.", nom.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_default());
    match p.nom {
        NomAffiche::Complet => format!("{prenom} {nom}"),
        NomAffiche::Initiale => initiale(),
        NomAffiche::Pseudo if !p.pseudo.trim().is_empty() => p.pseudo.trim().to_string(),
        NomAffiche::Pseudo => initiale(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reglage_unique() {
        let mut p = Privacy { matieres: true, horaires: true, serie: true, ..Privacy::default() };
        assert!(p.public());
        p.set_public(false);
        assert!(!p.public() && !p.participe && !p.total);
        p.set_public(true);
        assert!(p.public() && p.total && p.matieres && p.horaires && p.serie && p.compter_manuel && p.coherent());
    }

    fn d(day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 11, day).unwrap()
    }
    fn dt(day: u32, h: u32, m: u32) -> NaiveDateTime {
        d(day).and_hms_opt(h, m, 0).unwrap()
    }
    fn work(subject: &str, a: NaiveDateTime, b: NaiveDateTime) -> Session {
        Session {
            id: a.to_string(),
            start: a,
            end: b,
            secs: (b - a).num_seconds(),
            subject: subject.into(),
            part: "Cours".into(),
            kind: SessionKind::Work,
        }
    }
    fn all_on() -> Privacy {
        Privacy { participe: true, profil_public: true, total: true, matieres: true, horaires: true, serie: true, ..Default::default() }
    }

    #[test]
    fn par_defaut_tout_sort() {
        let s = [work("Maths", dt(10, 9, 0), dt(10, 10, 0))];
        let out = build(&s, d(10), &Privacy::default());
        assert_eq!(out.days.len(), 1);
        assert_eq!(out.days[0].secs, 3600);
        assert_eq!(out.days[0].subjects["Maths"], 3600);
        assert!(!out.days[0].hours.is_empty() && out.streak.is_some());
    }

    #[test]
    fn aspects_masques_jamais_envoyes() {
        let s = [work("Maths", dt(10, 9, 30), dt(10, 11, 0))];
        let p = Privacy { matieres: false, horaires: false, serie: false, ..all_on() };
        let out = build(&s, d(10), &p);
        assert_eq!(out.days.len(), 1);
        assert_eq!(out.days[0].secs, 5400);
        assert!(out.days[0].subjects.is_empty() && out.days[0].hours.is_empty());
        assert!(out.streak.is_none());
        let json = serde_json::to_string(&out).unwrap();
        assert!(!json.contains("Maths") && !json.contains("hours") && !json.contains("streak"));
    }

    #[test]
    fn total_masque_mais_matieres_visibles() {
        let s = [work("Maths", dt(10, 9, 0), dt(10, 10, 0))];
        let out = build(&s, d(10), &Privacy { total: false, ..all_on() });
        assert_eq!(out.days[0].secs, 0);
        assert_eq!(out.days[0].subjects["Maths"], 3600);
    }

    #[test]
    fn horaires_par_heure_et_minuit() {
        let s = [work("Maths", dt(10, 23, 30), dt(11, 0, 30))];
        let out = build(&s, d(11), &all_on());
        assert_eq!(out.days.len(), 2);
        assert_eq!(out.days[0].hours[23], 1800);
        assert_eq!(out.days[1].hours[0], 1800);
    }

    #[test]
    fn manuel_exclu_si_demande() {
        let mut m = work("Maths", dt(10, 9, 0), dt(10, 10, 0));
        m.kind = SessionKind::Manual;
        let p = Privacy { compter_manuel: false, ..all_on() };
        assert!(build(&[m.clone()], d(10), &p).days.is_empty());
        assert_eq!(build(&[m], d(10), &all_on()).days[0].secs, 3600);
    }

    #[test]
    fn borne_journaliere_et_fenetre() {
        let s = [work("Maths", dt(10, 0, 0), dt(10, 23, 0)), work("Vieux", dt(1, 9, 0), dt(1, 10, 0))];
        let mut early = s[1].clone();
        early.start -= Duration::weeks(30);
        early.end -= Duration::weeks(30);
        let out = build(&[s[0].clone(), early], d(10), &all_on());
        assert_eq!(out.days.len(), 1);
        assert_eq!(out.days[0].secs, MAX_DAY_SECS);
    }

    #[test]
    fn idempotent() {
        let s = [work("Maths", dt(10, 9, 0), dt(10, 10, 0)), work("Info", dt(9, 14, 0), dt(9, 15, 0))];
        assert_eq!(build(&s, d(10), &all_on()), build(&s, d(10), &all_on()));
    }

    #[test]
    fn noms() {
        assert_eq!(nom_depuis_adresse("jean-luc.dupont@etu.cyu.fr"), Some(("Jean-Luc".into(), "Dupont".into())));
        assert_eq!(nom_depuis_adresse("pdupont@etu.cyu.fr"), None);
        let p = Privacy::default();
        assert_eq!(nom_affiche("Jean", "Dupont", &p), "Jean D.");
        assert_eq!(nom_affiche("Jean", "Dupont", &Privacy { nom: NomAffiche::Complet, ..p.clone() }), "Jean Dupont");
        assert_eq!(nom_affiche("Jean", "Dupont", &Privacy { nom: NomAffiche::Pseudo, ..p.clone() }), "Jean D.");
        assert_eq!(nom_affiche("Jean", "Dupont", &Privacy { nom: NomAffiche::Pseudo, pseudo: "Zed".into(), ..p }), "Zed");
    }
}
