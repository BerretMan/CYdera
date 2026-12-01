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
}

#[derive(Deserialize, Debug, Clone, Default)]
pub struct Top {
    pub week: String,
    pub entries: Vec<Entry>,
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
pub async fn start(url: &str, email: &str, prenom: &str, nom: &str) -> Result<Start, String> {
    post(url, "/auth/start", serde_json::json!({ "email": email, "prenom": prenom, "nom": nom })).await
}

pub async fn verify(url: &str, email: &str, prenom: &str, nom: &str, code: &str) -> Result<Compte, String> {
    #[derive(Deserialize)]
    struct R {
        token: String,
        id: String,
        verified: bool,
    }
    let r: R = post(url, "/auth/verify", serde_json::json!({ "email": email, "code": code, "prenom": prenom, "nom": nom })).await?;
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
        "payload": payload,
    })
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

pub async fn top(url: &str, week: &str) -> Result<Top, String> {
    // `week` = date AAAA-MM-JJ : on la valide plutôt que de l'encoder.
    if !week.chars().all(|c| c.is_ascii_digit() || c == '-') || week.len() != 10 {
        return Err("semaine invalide".into());
    }
    let r = client()?.get(format!("{}/top?week={week}", base(url)?)).send().await.map_err(|e| format!("serveur injoignable : {e}"))?;
    parse(r).await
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
        let p = Privacy { participe: true, profil_public: true, total: true, ..Default::default() };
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
    let (email, prenom, nom) = match id {
        Some(i) if !i.email.is_empty() => (i.email.to_lowercase(), i.prenom, i.nom),
        Some(i) => (format!("{}@etu.cyu.fr", user.trim_end_matches("@etu.cyu.fr")), i.prenom, i.nom),
        None => (if user.contains('@') { user.to_string() } else { format!("{user}@etu.cyu.fr") }, String::new(), String::new()),
    };
    let s = start(url, &email, &prenom, &nom).await?;
    if let (Some(token), Some(id)) = (s.token, s.id) {
        return Ok(Compte { email, prenom, nom, id, token, verified: s.verified });
    }
    for _ in 0..12 {
        tokio::time::sleep(Duration::from_secs(5)).await;
        for folder in [Folder::Inbox, Folder::Junk] {
            let hs = mail::list(host, user, pwd, folder, "Cydera", 10).await.map_err(|e| e.to_string())?;
            if let Some((h, code)) = hs.iter().find_map(|h| code_dans_objet(&h.subject).map(|c| (h, c))) {
                let c = verify(url, &email, &prenom, &nom, &code).await?;
                let _ = mail::action(host, user, pwd, h.uid, MsgAction::Trash).await;
                return Ok(c);
            }
        }
    }
    Err("le code de vérification n'est pas arrivé dans ta boîte mail".into())
}

#[cfg(test)]
mod tests_auto {
    use super::code_dans_objet;

    #[test]
    fn code_extrait() {
        assert_eq!(code_dans_objet("Cydera : ton code 042517"), Some("042517".into()));
        assert_eq!(code_dans_objet("Cydera : ton code 12345"), None);
        assert_eq!(code_dans_objet("Re: autre"), None);
    }
}
