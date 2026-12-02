//! Rapprochement entre le nom d'une matière Celcat (abrégé : « IA : théorie et algo ») et les cours Moodle
//! (« Intelligence Artificielle : Théorie et Algorithmes »), plus les liens corrigés à la main et le cache disque.

use crate::moodle::{Course, Item};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

const STOP: &[&str] = &[
    "de", "du", "des", "la", "le", "les", "et", "en", "au", "aux", "d", "l", "a", "un", "une", "pour", "sur", "s1", "s2", "s3", "s4", "s5",
    "ing1", "ing2", "ing3",
];

fn fold(c: char) -> char {
    match c {
        'à' | 'â' | 'ä' => 'a',
        'é' | 'è' | 'ê' | 'ë' => 'e',
        'î' | 'ï' => 'i',
        'ô' | 'ö' => 'o',
        'ù' | 'û' | 'ü' => 'u',
        'ç' => 'c',
        c => c,
    }
}

/// Mots significatifs : minuscules, sans accents ni ponctuation, sans mots vides ni codes de semestre.
pub fn tokens(s: &str) -> Vec<String> {
    let lower: String = s.to_lowercase().chars().map(fold).map(|c| if c.is_alphanumeric() { c } else { ' ' }).collect();
    lower.split_whitespace().filter(|w| !STOP.contains(w)).map(str::to_string).collect()
}

/// Un mot Celcat couvre un mot Moodle s'il est égal, en est le début (« algo » → « algorithmes »),
/// ou est l'acronyme d'un début du nom (« ia » → « intelligence artificielle »).
fn covers(t: &str, moodle: &[String]) -> bool {
    if moodle.iter().any(|m| m == t || (t.len() >= 3 && m.starts_with(t))) {
        return true;
    }
    (2..=moodle.len().min(5)).any(|n| moodle.iter().take(n).filter_map(|m| m.chars().next()).collect::<String>() == t)
}

/// Score de 0 à 1 d'un cours Moodle pour une matière, et part des mots de la matière retrouvés.
pub fn score(matiere: &str, course: &str) -> (f32, f32) {
    let (a, b) = (tokens(matiere), tokens(course));
    if a.is_empty() || b.is_empty() {
        return (0.0, 0.0);
    }
    let hit = a.iter().filter(|t| covers(t, &b)).count() as f32;
    let cover = hit / a.len() as f32;
    let used = b.iter().filter(|m| a.iter().any(|t| *t == **m || (t.len() >= 3 && m.starts_with(t.as_str())))).count() as f32;
    let ratio = (used / b.len() as f32).min(1.0);
    (cover * 0.75 + ratio * 0.25, cover)
}

/// Cours Moodle les plus proches de la matière, du meilleur au moins bon (score > 0.5).
pub fn candidates<'a>(matiere: &str, courses: &'a [Course]) -> Vec<(f32, &'a Course)> {
    let mut v: Vec<_> = courses
        .iter()
        .map(|c| (score(matiere, &c.name), c))
        .filter(|((s, cov), _)| *s > 0.5 && *cov >= 0.5)
        .map(|((s, _), c)| (s, c))
        .collect();
    v.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.name.cmp(&b.1.name)));
    v
}

/// Cours choisi automatiquement : couverture totale et nettement meilleur que le suivant.
pub fn auto<'a>(matiere: &str, courses: &'a [Course]) -> Option<&'a Course> {
    let c = candidates(matiere, courses);
    let (best, course) = *c.first()?;
    let full = score(matiere, &course.name).1 >= 0.99;
    (full && c.get(1).is_none_or(|(s, _)| best - s >= 0.05)).then_some(course)
}

/// Données Moodle gardées sur disque (`<données>/cydera/moodle.json`), propres à chaque appareil.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Store {
    pub courses: Vec<Course>,
    /// Date (secondes Unix) de la dernière liste de cours.
    pub courses_at: i64,
    /// Documents par cours : (date de relevé, documents).
    pub contents: BTreeMap<u64, (i64, Vec<Item>)>,
    /// Liens choisis à la main : matière Celcat → id du cours Moodle (0 = « aucun cours »).
    pub links: BTreeMap<String, u64>,
    /// Fichiers déjà téléchargés : url Moodle → chemin local.
    pub files: BTreeMap<String, String>,
}

const FILE: &str = "moodle.json";

impl Store {
    pub fn load() -> Self {
        let mut s: Self = crate::files::read(FILE).and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
        // Relevés d'une ancienne version (sans type de fichier) : à refaire pour afficher les bons pictogrammes.
        s.contents.retain(|_, (_, v)| v.iter().all(|i| i.kind != crate::moodle::ItemKind::File || !i.ext.is_empty()));
        s
    }

    pub fn save(&self) {
        if let Ok(s) = serde_json::to_string(self) {
            crate::files::write_atomic(FILE, &s);
        }
    }

    /// Cours Moodle de la matière : lien manuel d'abord, sinon rapprochement automatique.
    pub fn course_for(&self, matiere: &str) -> Option<&Course> {
        match self.links.get(matiere) {
            Some(0) => None,
            Some(id) => self.courses.iter().find(|c| c.id == *id),
            None => auto(matiere, &self.courses),
        }
    }
}

/// Dossier des PDF téléchargés d'un cours (`<données>/cydera/moodle/<id>/`).
pub fn downloads_dir(course: u64) -> Option<std::path::PathBuf> {
    crate::files::dir().map(|d| d.join("moodle").join(course.to_string()))
}

/// Nom de fichier sûr : pas de séparateur de chemin ni de caractère de contrôle.
pub fn safe_name(name: &str) -> String {
    let n: String = name.chars().map(|c| if c == '/' || c == '\\' || c.is_control() || c == ':' { '_' } else { c }).collect();
    let n = n.trim().trim_start_matches('.').to_string();
    if n.is_empty() { "document".into() } else { n }
}

/// Enregistre un fichier téléchargé (écriture atomique) et renvoie son chemin.
pub fn save_download(course: u64, name: &str, bytes: &[u8]) -> std::io::Result<std::path::PathBuf> {
    let dir = downloads_dir(course).ok_or_else(|| std::io::Error::other("pas de dossier de données"))?;
    std::fs::create_dir_all(&dir)?;
    let (p, tmp) = (dir.join(safe_name(name)), dir.join(format!("{}.tmp", safe_name(name))));
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, &p)?;
    Ok(p)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cours(names: &[&str]) -> Vec<Course> {
        names.iter().enumerate().map(|(i, n)| Course { id: i as u64 + 1, name: n.to_string() }).collect()
    }

    fn liste() -> Vec<Course> {
        cours(&[
            "Cybersécurité operationnelle",
            "PIX+ cybersécurité (TALCYB à CY)",
            "Design Patterns",
            "Développement distribué Java EE",
            "DevOps",
            "Economie I",
            "ING2 LV1",
            "Intelligence Artificielle : Théorie et Algorithmes",
            "Programmation systèmes et réseaux",
            "Réseaux avancés",
            "Statistiques appliquées et modélisationées",
            "Test et vérification S3",
            "Test Logiciel",
        ])
    }

    fn pick(m: &str) -> Option<String> {
        auto(m, &liste()).map(|c| c.name.clone())
    }

    #[test]
    fn matieres_abregees() {
        assert_eq!(pick("Cybersécurité").as_deref(), Some("Cybersécurité operationnelle"));
        assert_eq!(pick("IA : théorie et algo").as_deref(), Some("Intelligence Artificielle : Théorie et Algorithmes"));
        assert_eq!(pick("Développement").as_deref(), Some("Développement distribué Java EE"));
        assert_eq!(pick("Programmation").as_deref(), Some("Programmation systèmes et réseaux"));
        assert_eq!(pick("Economie").as_deref(), Some("Economie I"));
        assert_eq!(pick("LV1").as_deref(), Some("ING2 LV1"));
        assert_eq!(pick("Statistiques appliquées").as_deref(), Some("Statistiques appliquées et modélisationées"));
        assert_eq!(pick("Test Logiciel").as_deref(), Some("Test Logiciel"));
        assert_eq!(pick("Réseaux avancés").as_deref(), Some("Réseaux avancés"));
        assert_eq!(pick("DevOps").as_deref(), Some("DevOps"));
    }

    #[test]
    fn pas_de_faux_lien() {
        assert_eq!(pick("Architecture"), None);
        assert_eq!(pick("Comm interculturelle"), None);
        assert_eq!(pick("Indisponibilité / Événement"), None);
    }

    #[test]
    fn lien_manuel_prioritaire() {
        let mut s = Store { courses: liste(), ..Default::default() };
        assert_eq!(s.course_for("Test Logiciel").map(|c| c.id), Some(13));
        s.links.insert("Test Logiciel".into(), 12);
        assert_eq!(s.course_for("Test Logiciel").map(|c| c.id), Some(12));
        s.links.insert("Test Logiciel".into(), 0);
        assert!(s.course_for("Test Logiciel").is_none());
    }

    #[test]
    fn nom_de_fichier_sur() {
        assert_eq!(safe_name("../../etc/passwd"), "_.._etc_passwd");
        assert!(!safe_name("a/b\\c:d.pdf").contains(['/', '\\', ':']));
        assert_eq!(safe_name("  "), "document");
    }
}
