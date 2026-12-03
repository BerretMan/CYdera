//! Détection des dépassements au classement : on compare le rang de l'élève à celui du relevé précédent,
//! période par période. Pur (le disque n'est touché que par `Rangs::load/save`).

use crate::classement::{Moi, Periode, Voisin};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

const FICHIER: &str = "classement-rangs.json";

/// Dernier rang connu sur une période donnée.
#[derive(Clone, Serialize, Deserialize, Debug, PartialEq)]
pub struct Rang {
    /// Début de la période (AAAA-MM-JJ) : un nouveau jour, une nouvelle semaine… repart de zéro, sans notification.
    pub fenetre: String,
    pub rank: u32,
    pub secs: i64,
}

/// Rangs mémorisés par période (clé : « day », « week »…).
#[derive(Default, Serialize, Deserialize, Debug, PartialEq)]
pub struct Rangs(pub BTreeMap<String, Rang>);

impl Rangs {
    pub fn load() -> Self {
        crate::files::read(FICHIER).and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
    }
    pub fn save(&self) {
        if let Ok(s) = serde_json::to_string(self) {
            crate::files::write_atomic(FICHIER, &s);
        }
    }

    /// Enregistre le relevé `moi` (`None` = absent du classement sur cette période) et renvoie celui qui vient
    /// de te dépasser, s'il y en a un. Le voisin juste devant toi est l'un de ceux qui ont gagné une place.
    pub fn releve(&mut self, p: Periode, fenetre: &str, moi: Option<&Moi>) -> Option<Voisin> {
        let cle = p.cle().to_string();
        let Some(m) = moi else {
            self.0.remove(&cle);
            return None;
        };
        let depasse = self
            .0
            .get(&cle)
            // ton propre temps ne baisse pas (sinon c'est un retrait de minutes, pas un dépassement)
            .filter(|r| r.fenetre == fenetre && m.rank > r.rank && m.secs >= r.secs)
            .and_then(|_| m.ahead.clone());
        self.0.insert(cle, Rang { fenetre: fenetre.to_string(), rank: m.rank, secs: m.secs });
        depasse
    }
}

/// « aujourd'hui », « cette semaine »… ; plusieurs périodes : « aujourd'hui, cette semaine et ce mois-ci ».
pub fn libelle(periodes: &[Periode]) -> String {
    let l = |p: &Periode| match p {
        Periode::Jour => "aujourd'hui",
        Periode::Semaine => "cette semaine",
        Periode::Mois => "ce mois-ci",
        Periode::Semestre => "ce semestre",
    };
    let v: Vec<&str> = periodes.iter().map(l).collect();
    match v.split_last() {
        None => String::new(),
        Some((dernier, [])) => dernier.to_string(),
        Some((dernier, debut)) => format!("{} et {dernier}", debut.join(", ")),
    }
}

/// Fichier lu par le contrôle en arrière-plan d'Android (`Depasse.java`) : adresse du serveur, jeton, phrases et libellés
/// des périodes (source unique des textes). Sans accès (`actif = false`) il ne contient ni jeton ni phrases.
pub fn config_arriere_plan(url: &str, token: &str, actif: bool) -> String {
    if !actif {
        return r#"{"enabled":false}"#.to_string();
    }
    let labels: BTreeMap<&str, String> = Periode::ALL.iter().map(|p| (p.cle(), libelle(&[*p]))).collect();
    serde_json::json!({ "enabled": true, "url": url, "token": token, "phrases": crate::taunts::PHRASES, "labels": labels }).to_string()
}

/// Nom du fichier de `config_arriere_plan` dans le dossier de données.
pub const FICHIER_ARRIERE_PLAN: &str = "bg-classement.json";

#[cfg(test)]
mod tests {
    use super::*;

    fn moi(rank: u32, secs: i64, devant: Option<&str>) -> Moi {
        Moi { id: "me".into(), rank, secs, ahead: devant.map(|n| Voisin { id: n.into(), name: n.into(), secs: secs + 60 }) }
    }

    #[test]
    fn premier_releve_sans_notification() {
        let mut r = Rangs::default();
        assert!(r.releve(Periode::Semaine, "2026-11-09", Some(&moi(3, 100, Some("Paul")))).is_none());
        assert_eq!(r.0["week"].rank, 3);
    }

    #[test]
    fn depassement_detecte_une_seule_fois() {
        let mut r = Rangs::default();
        r.releve(Periode::Semaine, "w1", Some(&moi(2, 100, Some("Lea"))));
        let d = r.releve(Periode::Semaine, "w1", Some(&moi(3, 100, Some("Paul")))).expect("dépassé");
        assert_eq!(d.name, "Paul");
        assert!(r.releve(Periode::Semaine, "w1", Some(&moi(3, 100, Some("Paul")))).is_none(), "pas de répétition");
        assert!(r.releve(Periode::Semaine, "w1", Some(&moi(2, 150, Some("Lea")))).is_none(), "tu remontes");
    }

    #[test]
    fn pas_de_faux_positifs() {
        let mut r = Rangs::default();
        r.releve(Periode::Jour, "d1", Some(&moi(1, 600, None)));
        // retrait de minutes : mon temps baisse, rang pire
        assert!(r.releve(Periode::Jour, "d1", Some(&moi(2, 300, Some("Paul")))).is_none());
        // nouveau jour : on repart de zéro
        r.releve(Periode::Jour, "d1", Some(&moi(1, 600, None)));
        assert!(r.releve(Periode::Jour, "d2", Some(&moi(4, 10, Some("Paul")))).is_none());
        // absent du classement : relevé oublié
        assert!(r.releve(Periode::Jour, "d2", None).is_none() && !r.0.contains_key("day"));
    }

    #[test]
    fn config_arriere_plan_sans_jeton_si_inactive() {
        assert_eq!(config_arriere_plan("https://x", "secret", false), r#"{"enabled":false}"#);
        let v: serde_json::Value = serde_json::from_str(&config_arriere_plan("https://x", "t", true)).unwrap();
        assert_eq!(v["labels"]["week"], "cette semaine");
        assert_eq!(v["phrases"].as_array().unwrap().len(), crate::taunts::PHRASES.len());
    }

    #[test]
    fn libelles() {
        assert_eq!(libelle(&[Periode::Jour, Periode::Semaine]), "aujourd'hui et cette semaine");
        assert_eq!(libelle(&[Periode::Jour, Periode::Semaine, Periode::Mois]), "aujourd'hui, cette semaine et ce mois-ci");
        assert_eq!(libelle(&[Periode::Mois]), "ce mois-ci");
    }
}
