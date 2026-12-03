//! Client du serveur de classement (voir `server/`) et compte local.
//!
//! Le jeton n'est jamais journalisé ni affiché. Le corps des requêtes ne contient que les
//! agrégats déjà filtrés par `leaderboard::build`.

use crate::leaderboard::{Payload, Privacy};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::time::Duration;

const FICHIER: &str = "classement-compte.json";

/// Compte local (jeton de cet appareil).
#[derive(Clone, Serialize, Deserialize, Debug, PartialEq)]
pub struct Compte {
    pub email: String,
    /// Prénom et nom complets (lus dans la messagerie) ; vides = déduits de l'adresse `prenom.nom@…`.
    #[serde(default)]
    pub prenom: String,
    #[serde(default)]
    pub nom: String,
    pub id: String,
    pub token: String,
    pub verified: bool,
}

impl Compte {
    pub fn load() -> Option<Self> {
        crate::files::read(FICHIER).and_then(|s| serde_json::from_str(&s).ok())
    }
    pub fn save(&self) {
        if let Ok(s) = serde_json::to_string(self) {
            crate::files::write_atomic(FICHIER, &s);
        }
    }
    pub fn forget() {
        crate::files::remove(FICHIER);
    }
}

#[derive(Deserialize, Debug, Default)]
pub struct Start {
    /// Un code a été envoyé par mail : il faut le saisir.
    #[serde(default)]
    pub verification: bool,
    /// Mode sans vérification : jeton directement.
    pub token: Option<String>,
    pub id: Option<String>,
    #[serde(default)]
    pub verified: bool,
}

#[derive(Deserialize, Debug, Clone, PartialEq)]
pub struct Entry {
    pub id: String,
    pub name: String,
    pub verified: bool,
    pub secs: i64,
    /// Compte GitHub choisi pour la photo (déjà validé par le serveur).
    #[serde(default)]
    pub github: Option<String>,
}

/// Rang de l'appelant (présent seulement avec un jeton et si son profil figure au classement).
#[derive(Deserialize, Debug, Clone, PartialEq)]
pub struct Moi {
    pub id: String,
    pub rank: u32,
    pub secs: i64,
    /// La personne juste devant lui, s'il n'est pas premier.
    pub ahead: Option<Voisin>,
}

#[derive(Deserialize, Debug, Clone, PartialEq)]
pub struct Voisin {
    pub id: String,
    pub name: String,
    pub secs: i64,
}

#[derive(Deserialize, Debug, Clone, Default)]
pub struct Top {
    pub week: String,
    pub entries: Vec<Entry>,
    #[serde(default)]
    pub me: Option<Moi>,
}

/// Quelqu'un qui révise en ce moment (matière déjà abrégée).
#[derive(Deserialize, Debug, Clone, PartialEq)]
pub struct Presence {
    pub id: String,
    pub name: String,
    pub subject: String,
}

#[derive(Deserialize, Debug, Default)]
struct Live {
    #[serde(default)]
    entries: Vec<Presence>,
}

#[derive(Deserialize, Debug, Clone, PartialEq)]
pub struct DayTotal {
    pub day: String,
    pub secs: i64,
}
#[derive(Deserialize, Debug, Clone, PartialEq)]
pub struct DaySubjects {
    pub day: String,
    pub subjects: BTreeMap<String, i64>,
}
#[derive(Deserialize, Debug, Clone, PartialEq)]
pub struct DayHours {
    pub day: String,
    pub hours: Vec<i64>,
}

/// Profil d'un autre élève : chaque bloc n'est présent que s'il est public.
#[derive(Deserialize, Debug, Clone, Default)]
pub struct Profil {
    #[serde(default)]
    pub private: bool,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub verified: bool,
    #[serde(default)]
    pub github: Option<String>,
    pub days: Option<Vec<DayTotal>>,
    pub subjects: Option<Vec<DaySubjects>>,
    pub hours: Option<Vec<DayHours>>,
    pub streak: Option<u32>,
}

fn client() -> Result<reqwest::Client, String> {
    crate::net::client_builder().timeout(Duration::from_secs(15)).build().map_err(|e| e.to_string())
}

fn base(url: &str) -> Result<String, String> {
    let u = url.trim().trim_end_matches('/');
    if u.is_empty() {
        return Err("serveur du classement non configuré".into());
    }
    if !u.starts_with("https://") && !u.starts_with("http://localhost") && !u.starts_with("http://127.0.0.1") {
        return Err("le serveur du classement doit être en https".into());
    }
    Ok(u.to_string())
}

async fn parse<T: for<'a> Deserialize<'a>>(r: reqwest::Response) -> Result<T, String> {
    let status = r.status();
    let text = r.text().await.map_err(|e| e.to_string())?;
    if !status.is_success() {
        let msg = serde_json::from_str::<serde_json::Value>(&text)
            .ok()
            .and_then(|v| v.get("error").and_then(|e| e.as_str().map(String::from)))
            .unwrap_or_else(|| format!("erreur {status}"));
        return Err(msg);
    }
    serde_json::from_str(&text).map_err(|e| format!("réponse illisible : {e}"))
}

async fn post<T: for<'a> Deserialize<'a>>(url: &str, path: &str, body: serde_json::Value) -> Result<T, String> {
    let r = client()?
        .post(format!("{}{path}", base(url)?))
        .header("content-type", "application/json")
        .body(body.to_string())
        .send()
        .await
        .map_err(|e| format!("serveur injoignable : {e}"))?;
    parse(r).await
}

/// `prenom`/`nom` vides : le serveur les déduit de l'adresse (si elle a la forme `prenom.nom@…`).
pub async fn start(url: &str, email: &str, prenom: &str, nom: &str, proof: &str) -> Result<Start, String> {
    post(url, "/auth/start", serde_json::json!({ "email": email, "prenom": prenom, "nom": nom, "proof": proof })).await
}

pub async fn verify(url: &str, email: &str, prenom: &str, nom: &str, proof: &str, code: &str) -> Result<Compte, String> {
    #[derive(Deserialize)]
    struct R {
        token: String,
        id: String,
        verified: bool,
    }
    let r: R = post(url, "/auth/verify", serde_json::json!({ "email": email, "code": code, "prenom": prenom, "nom": nom, "proof": proof }))
        .await?;
    Ok(Compte {
        email: email.to_string(),
        prenom: prenom.to_string(),
        nom: nom.to_string(),
        id: r.id,
        token: r.token,
        verified: r.verified,
    })
}

/// Corps de `PUT /me` : réglages + agrégats déjà filtrés.
pub fn push_body(display: &str, p: &Privacy, payload: &Payload) -> serde_json::Value {
    serde_json::json!({
        "participe": p.participe,
        "display": display,
        "public": p.profil_public,
        "total": p.total,
        "subjects": p.matieres,
        "hours": p.horaires,
        "streak": p.serie,
        "github": valid_github(&p.github).unwrap_or_default(),
        "payload": payload,
    })
}

/// Nom d'utilisateur GitHub propre : accepte `@nom`, `github.com/nom` ou l'URL complète.
/// 1 à 39 caractères alphanumériques ou tirets, sans tiret au début, à la fin ni doublé.
pub fn valid_github(saisie: &str) -> Option<String> {
    let mut s = saisie.trim();
    for pre in ["https://", "http://", "www."] {
        s = s.strip_prefix(pre).unwrap_or(s);
    }
    s = s.strip_prefix("github.com/").unwrap_or(s);
    let s = s.trim_start_matches('@').split(['/', '?', '#']).next().unwrap_or("").trim();
    let ok = !s.is_empty()
        && s.len() <= 39
        && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        && !s.starts_with('-')
        && !s.ends_with('-')
        && !s.contains("--");
    ok.then(|| s.to_string())
}

/// Photo de profil GitHub (octets PNG/JPEG, 1 Mo au plus). Public, sans jeton ni identifiant Cydera.
pub async fn avatar(login: &str) -> Result<Vec<u8>, String> {
    let login = valid_github(login).ok_or("nom GitHub invalide")?;
    let r =
        client()?.get(format!("https://github.com/{login}.png?size=256")).send().await.map_err(|e| format!("GitHub injoignable : {e}"))?;
    if !r.status().is_success() {
        return Err(format!("photo introuvable ({})", r.status()));
    }
    if r.content_length().is_some_and(|n| n > 1 << 20) {
        return Err("photo trop lourde".into());
    }
    let b = r.bytes().await.map_err(|e| e.to_string())?;
    if b.len() > 1 << 20 {
        return Err("photo trop lourde".into());
    }
    Ok(b.to_vec())
}

pub async fn push(url: &str, token: &str, body: serde_json::Value) -> Result<(), String> {
    let r = client()?
        .put(format!("{}/me", base(url)?))
        .bearer_auth(token)
        .header("content-type", "application/json")
        .body(body.to_string())
        .send()
        .await
        .map_err(|e| format!("serveur injoignable : {e}"))?;
    parse::<serde_json::Value>(r).await.map(|_| ())
}

pub async fn delete_account(url: &str, token: &str) -> Result<(), String> {
    let r =
        client()?.delete(format!("{}/me", base(url)?)).bearer_auth(token).send().await.map_err(|e| format!("serveur injoignable : {e}"))?;
    parse::<serde_json::Value>(r).await.map(|_| ())
}

/// Période d'un classement.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Periode {
    Jour,
    Semaine,
    Mois,
    Semestre,
}

impl Periode {
    pub const ALL: [Periode; 4] = [Periode::Jour, Periode::Semaine, Periode::Mois, Periode::Semestre];

    pub fn label(self) -> &'static str {
        match self {
            Periode::Jour => "Jour",
            Periode::Semaine => "Semaine",
            Periode::Mois => "Mois",
            Periode::Semestre => "Semestre",
        }
    }

    /// Nom de la période dans l'API (`day`, `week`, `month`, `semester`).
    pub fn cle(self) -> &'static str {
        match self {
            Periode::Jour => "day",
            Periode::Semaine => "week",
            Periode::Mois => "month",
            Periode::Semestre => "semester",
        }
    }

    /// Bornes (incluses) de la période qui contient `d`. Semestre : septembre→janvier ou février→août.
    pub fn bornes(self, d: chrono::NaiveDate) -> (chrono::NaiveDate, chrono::NaiveDate) {
        use chrono::{Datelike, Duration, NaiveDate};
        let ymd = |y, m, j| NaiveDate::from_ymd_opt(y, m, j).unwrap_or(d);
        let fin_mois = |y: i32, m: u32| if m == 12 { ymd(y + 1, 1, 1) } else { ymd(y, m + 1, 1) } - Duration::days(1);
        match self {
            Periode::Jour => (d, d),
            Periode::Semaine => {
                let l = d - Duration::days(d.weekday().num_days_from_monday() as i64);
                (l, l + Duration::days(6))
            }
            Periode::Mois => (ymd(d.year(), d.month(), 1), fin_mois(d.year(), d.month())),
            Periode::Semestre => match d.month() {
                9..=12 => (ymd(d.year(), 9, 1), ymd(d.year() + 1, 1, 31)),
                1 => (ymd(d.year() - 1, 9, 1), ymd(d.year(), 1, 31)),
                _ => (ymd(d.year(), 2, 1), ymd(d.year(), 8, 31)),
            },
        }
    }

    /// Une période plus tôt / plus tard (ancre = un jour de la nouvelle période).
    pub fn decale(self, d: chrono::NaiveDate, sens: i64) -> chrono::NaiveDate {
        use chrono::Duration;
        let (a, b) = self.bornes(d);
        if sens < 0 { a - Duration::days(1) } else { b + Duration::days(1) }
    }
}

/// Classement d'une période. Avec `token`, la réponse contient aussi le rang de l'appelant (`Top::me`).
pub async fn top(url: &str, periode: Periode, date: chrono::NaiveDate, token: Option<&str>) -> Result<Top, String> {
    let date = date.format("%Y-%m-%d");
    let mut r = client()?.get(format!("{}/top?period={}&date={date}", base(url)?, periode.cle()));
    if let Some(t) = token {
        r = r.bearer_auth(t);
    }
    parse(r.send().await.map_err(|e| format!("serveur injoignable : {e}"))?).await
}

/// Signale (ou efface, avec `None`) la matière abrégée en cours de révision.
pub async fn push_presence(url: &str, token: &str, subject: Option<&str>) -> Result<(), String> {
    let r = client()?
        .put(format!("{}/me/presence", base(url)?))
        .bearer_auth(token)
        .header("content-type", "application/json")
        .body(serde_json::json!({ "subject": subject }).to_string())
        .send()
        .await
        .map_err(|e| format!("serveur injoignable : {e}"))?;
    parse::<serde_json::Value>(r).await.map(|_| ())
}

/// Élèves qui révisent en ce moment.
pub async fn live(url: &str) -> Result<Vec<Presence>, String> {
    let r = client()?.get(format!("{}/live", base(url)?)).send().await.map_err(|e| format!("serveur injoignable : {e}"))?;
    parse::<Live>(r).await.map(|l| l.entries)
}

pub async fn profil(url: &str, id: &str) -> Result<Profil, String> {
    if id.len() != 16 || !id.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err("identifiant invalide".into());
    }
    let r = client()?.get(format!("{}/u/{id}", base(url)?)).send().await.map_err(|e| format!("serveur injoignable : {e}"))?;
    parse(r).await
}

#[cfg(test)]
mod tests {
    #[test]
    fn nom_github_valide() {
        assert_eq!(valid_github("BerretMan").as_deref(), Some("BerretMan"));
        assert_eq!(valid_github("  @a-b ").as_deref(), Some("a-b"));
        assert_eq!(valid_github("https://github.com/BerretMan/repo?x=1").as_deref(), Some("BerretMan"));
        for mauvais in ["", "-a", "a-", "a--b", "a b", "../x", "é", &"a".repeat(40)] {
            assert_eq!(valid_github(mauvais), None, "{mauvais}");
        }
    }

    use super::*;
    use crate::leaderboard::{DayAgg, Payload};

    #[test]
    fn url_exigee_https() {
        assert!(base("").is_err());
        assert!(base("http://exemple.fr").is_err());
        assert_eq!(base("https://a.workers.dev/").unwrap(), "https://a.workers.dev");
        assert!(base("http://localhost:8787").is_ok());
    }

    #[test]
    fn corps_sans_champ_masque() {
        let p = Privacy {
            participe: true,
            profil_public: true,
            total: true,
            matieres: false,
            horaires: false,
            serie: false,
            ..Default::default()
        };
        let payload = Payload {
            days: vec![DayAgg { day: chrono::NaiveDate::from_ymd_opt(2026, 11, 10).unwrap(), secs: 60, ..Default::default() }],
            streak: None,
        };
        let b = push_body("Jean D.", &p, &payload).to_string();
        assert!(b.contains("\"subjects\":false") && b.contains("\"hours\":false"));
        assert!(!b.contains("token"));
    }

    #[test]
    fn profil_prive_et_blocs_absents() {
        let p: Profil = serde_json::from_str(r#"{"private":true}"#).unwrap();
        assert!(p.private && p.days.is_none());
        let p: Profil =
            serde_json::from_str(r#"{"private":false,"name":"A B.","verified":true,"days":[{"day":"2026-11-10","secs":5}],"streak":2}"#)
                .unwrap();
        assert!(p.subjects.is_none() && p.hours.is_none() && p.streak == Some(2));
    }

    #[test]
    fn id_profil_valide() {
        let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
        assert!(rt.block_on(profil("https://a.dev", "../../etc")).is_err());
    }
}

/// Preuve d'accès à la boîte : empreinte de l'identifiant interne Zimbra. Elle permet de retrouver son compte
/// depuis un autre appareil sans mail de confirmation ; le serveur n'en garde qu'une seconde empreinte.
fn preuve(zimbra_id: &str) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(format!("cydera-v1:{zimbra_id}").as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

/// Code à 6 chiffres d'un objet « Cydera : ton code 123456 ».
fn code_dans_objet(subject: &str) -> Option<String> {
    let s = subject.trim();
    let rest = s.strip_prefix("Cydera : ton code ")?.trim();
    (rest.len() == 6 && rest.bytes().all(|b| b.is_ascii_digit())).then(|| rest.to_string())
}

/// Inscription sans geste de l'élève : nom et prénom lus dans sa messagerie, code de vérification
/// récupéré dans sa boîte (l'objet suffit : le message n'est ni ouvert ni marqué lu) puis mis à la corbeille.
pub async fn inscrire_auto(url: &str, host: &str, user: &str, pwd: &str) -> Result<Compte, String> {
    use crate::mail::{self, Folder, MsgAction};
    let id = mail::identite(host, user, pwd).await.map_err(|e| e.to_string())?;
    let Some(id) = id.filter(|i| !i.id.is_empty()) else { return Err("profil de la messagerie illisible".into()) };
    let email = if id.email.is_empty() { format!("{}@etu.cyu.fr", user.trim_end_matches("@etu.cyu.fr")) } else { id.email.to_lowercase() };
    let (prenom, nom) = (id.prenom, id.nom);
    let proof = preuve(&id.id);
    let s = start(url, &email, &prenom, &nom, &proof).await?;
    if let (Some(token), Some(id)) = (s.token, s.id) {
        return Ok(Compte { email, prenom, nom, id, token, verified: s.verified });
    }
    for _ in 0..12 {
        tokio::time::sleep(Duration::from_secs(5)).await;
        for folder in [Folder::Inbox, Folder::Junk] {
            let hs = mail::list(host, user, pwd, folder, "Cydera", 10).await.map_err(|e| e.to_string())?;
            if let Some((h, code)) = hs.iter().find_map(|h| code_dans_objet(&h.subject).map(|c| (h, c))) {
                let c = verify(url, &email, &prenom, &nom, &proof, &code).await?;
                let _ = mail::action(host, user, pwd, h.uid, MsgAction::Trash).await;
                return Ok(c);
            }
        }
    }
    Err("le code de vérification n'est pas arrivé dans ta boîte mail".into())
}

#[cfg(test)]
mod tests_auto {
    use super::{Periode, code_dans_objet};
    use chrono::NaiveDate;

    fn d(s: &str) -> NaiveDate {
        s.parse().unwrap()
    }

    #[test]
    fn bornes_des_periodes() {
        assert_eq!(Periode::Semaine.bornes(d("2026-11-12")), (d("2026-11-09"), d("2026-11-15")));
        assert_eq!(Periode::Mois.bornes(d("2026-12-05")), (d("2026-12-01"), d("2026-12-31")));
        assert_eq!(Periode::Mois.bornes(d("2026-02-10")), (d("2026-02-01"), d("2026-02-28")));
        assert_eq!(Periode::Semestre.bornes(d("2026-11-12")), (d("2026-09-01"), d("2027-01-31")));
        assert_eq!(Periode::Semestre.bornes(d("2027-01-05")), (d("2026-09-01"), d("2027-01-31")));
        assert_eq!(Periode::Semestre.bornes(d("2027-03-05")), (d("2027-02-01"), d("2027-08-31")));
        assert_eq!(Periode::Mois.decale(d("2026-12-05"), -1), d("2026-11-30"));
        assert_eq!(Periode::Semaine.decale(d("2026-11-12"), 1), d("2026-11-16"));
    }

    #[test]
    fn code_extrait() {
        assert_eq!(code_dans_objet("Cydera : ton code 042517"), Some("042517".into()));
        assert_eq!(code_dans_objet("Cydera : ton code 12345"), None);
        assert_eq!(code_dans_objet("Re: autre"), None);
    }
}
