//! Moodle CY (`cours.cyu.fr`) : liste des cours inscrits et de leurs documents, en lecture seule.
//!
//! Connexion comme un navigateur par le CAS (mêmes identifiants ENT que le webmail), puis :
//! - cours inscrits : AJAX `core_course_get_enrolled_courses_by_timeline_classification` (jeton `sesskey` lu dans `/my/`) ;
//! - contenu d'un cours : HTML de `course/view.php?id=N` (ressources et dossiers) ;
//! - téléchargement : `mod/resource/view.php?id=…` redirige vers `pluginfile.php`.
//!
//! La session reste en mémoire (jamais sur disque) et est refaite si Moodle renvoie vers la page de connexion.

use crate::sso::{self, bare, decode_entities};
use reqwest::Url;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::sync::{Mutex, OnceLock};

pub const DEFAULT_URL: &str = "https://cours.cyu.fr";

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("réseau : {0}")]
    Network(#[from] reqwest::Error),
    #[error("identifiant ou mot de passe ENT refusé")]
    Login,
    #[error("étape de connexion inattendue : {0}")]
    Sso(String),
    #[error("Moodle : {0}")]
    Server(String),
    #[error("session Moodle expirée")]
    Expired,
}

impl From<sso::Error> for Error {
    fn from(e: sso::Error) -> Self {
        match e {
            sso::Error::Network(e) => Error::Network(e),
            sso::Error::Login => Error::Login,
            sso::Error::Sso(s) => Error::Sso(s),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Course {
    pub id: u64,
    pub name: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ItemKind {
    /// Fichier unique (`mod/resource`).
    File,
    /// Dossier de fichiers (`mod/folder`).
    Folder,
    /// Lien vers un site externe (`mod/url`).
    Link,
}

/// Document d'un cours (ou dossier à ouvrir), avec la section Moodle où il se trouve.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Item {
    pub section: String,
    pub title: String,
    pub kind: ItemKind,
    pub url: String,
    /// Type de fichier d'après l'icône de Moodle (`pdf`, `powerpoint`, `document`, `spreadsheet`…) ; vide si inconnu.
    #[serde(default)]
    pub ext: String,
}

#[derive(Clone)]
struct Session {
    key: (String, String),
    client: reqwest::Client,
    base: Url,
    sesskey: String,
}

static SESSION: OnceLock<Mutex<Option<Session>>> = OnceLock::new();

fn slot() -> &'static Mutex<Option<Session>> {
    SESSION.get_or_init(|| Mutex::new(None))
}

fn debug() -> bool {
    std::env::var_os("CYDERA_MOODLE_DEBUG").is_some()
}

/// URL de connexion directe par le CAS, qui renvoie vers Moodle avec un ticket.
fn cas_url(base: &Url) -> Result<Url, Error> {
    let service = base.join("login/index.php?authCASattras=CASattras").map_err(|e| Error::Sso(e.to_string()))?;
    let mut u = Url::parse("https://authentification.cyu.fr/cas/login").map_err(|e| Error::Sso(e.to_string()))?;
    u.query_pairs_mut().append_pair("service", service.as_str());
    Ok(u)
}

fn base_url(url: &str) -> Result<Url, Error> {
    let u = if url.trim().is_empty() { DEFAULT_URL } else { url.trim() };
    let mut b = Url::parse(&format!("{}/", u.trim_end_matches('/'))).map_err(|e| Error::Sso(e.to_string()))?;
    if b.scheme() != "https" {
        return Err(Error::Sso("l'adresse de Moodle doit être en https".into()));
    }
    b.set_query(None);
    b.set_fragment(None);
    Ok(b)
}

/// Le `sesskey` de la page Moodle (`"sesskey":"abc123"` dans `M.cfg`).
fn parse_sesskey(html: &str) -> Option<String> {
    let i = html.find("\"sesskey\":\"")? + 11;
    let len = html[i..].find('"')?;
    let k = &html[i..i + len];
    (!k.is_empty() && k.chars().all(|c| c.is_ascii_alphanumeric())).then(|| k.to_string())
}

async fn session(url: &str, user: &str, pass: &str, fresh: bool) -> Result<Session, Error> {
    let base = base_url(url)?;
    let key = (base.to_string(), user.to_string());
    if !fresh && let Some(s) = slot().lock().unwrap().clone().filter(|s| s.key == key) {
        return Ok(s);
    }
    let host = base.host_str().unwrap_or("").to_string();
    let done = move |_: &reqwest::cookie::Jar, u: &Url| u.host_str() == Some(host.as_str()) && !u.path().starts_with("/login");
    let (client, _jar, landed) = sso::login(cas_url(&base)?, user, pass, done, "CYDERA_MOODLE_DEBUG").await?;
    // La page d'arrivée n'est pas forcément `/my/` : on la redemande pour lire le sesskey.
    let page = client.get(base.join("my/").map_err(|e| Error::Sso(e.to_string()))?).send().await?;
    if page.url().path().starts_with("/login") {
        return Err(Error::Sso(format!("{} (connexion non établie)", bare(&landed))));
    }
    let html = page.text().await?;
    let sesskey = parse_sesskey(&html).ok_or_else(|| Error::Sso("jeton de session Moodle introuvable".into()))?;
    let s = Session { key, client, base, sesskey };
    *slot().lock().unwrap() = Some(s.clone());
    Ok(s)
}

/// Refait une connexion si la session gardée a expiré.
async fn with_session<T, F, Fut>(url: &str, user: &str, pass: &str, f: F) -> Result<T, Error>
where
    F: Fn(Session) -> Fut,
    Fut: std::future::Future<Output = Result<T, Error>>,
{
    let s = session(url, user, pass, false).await?;
    match f(s).await {
        Err(Error::Expired) => f(session(url, user, pass, true).await?).await,
        r => r,
    }
}

async fn get_html(s: &Session, url: &Url) -> Result<String, Error> {
    let res = s.client.get(url.clone()).send().await?;
    if res.url().path().starts_with("/login") {
        return Err(Error::Expired);
    }
    Ok(res.text().await?)
}

async fn fetch_courses(s: &Session) -> Result<Vec<Course>, Error> {
    let method = "core_course_get_enrolled_courses_by_timeline_classification";
    let mut u = s.base.join("lib/ajax/service.php").map_err(|e| Error::Server(e.to_string()))?;
    u.query_pairs_mut().append_pair("sesskey", &s.sesskey).append_pair("info", method);
    let body = json!([{ "index": 0, "methodname": method,
        "args": { "offset": 0, "limit": 0, "classification": "all", "sort": "fullname", "customfieldname": "", "customfieldvalue": "" } }]);
    let res = s.client.post(u).header("Content-Type", "application/json").body(body.to_string()).send().await?;
    let status = res.status();
    let text = res.text().await?;
    let v: Value = serde_json::from_str(&text).map_err(|_| Error::Server(format!("réponse illisible (HTTP {})", status.as_u16())))?;
    parse_courses(&v)
}

fn parse_courses(v: &Value) -> Result<Vec<Course>, Error> {
    let first = v.get(0).ok_or_else(|| Error::Server("réponse vide".into()))?;
    if first.get("error").and_then(Value::as_bool).unwrap_or(false) {
        let code = first.pointer("/exception/errorcode").and_then(Value::as_str).unwrap_or("");
        return Err(if code == "servicerequireslogin" || code == "invalidsesskey" {
            Error::Expired
        } else {
            Error::Server(first.pointer("/exception/message").and_then(Value::as_str).unwrap_or(code).to_string())
        });
    }
    let list = first.pointer("/data/courses").and_then(Value::as_array).ok_or_else(|| Error::Server("liste de cours absente".into()))?;
    Ok(list
        .iter()
        .filter_map(|c| {
            let id = c.get("id")?.as_u64()?;
            let name = c.get("fullname").and_then(Value::as_str).or_else(|| c.get("shortname").and_then(Value::as_str))?;
            Some(Course { id, name: decode_entities(name).trim().to_string() })
        })
        .collect())
}

/// Texte d'un fragment HTML : balises retirées, `accesshide` (« Fichier », « Dossier ») ignoré.
fn text_of(html: &str) -> String {
    let mut s = html.to_string();
    while let Some(i) = s.find("<span class=\"accesshide") {
        let Some(j) = s[i..].find("</span>") else { break };
        s.replace_range(i..i + j + 7, "");
    }
    let mut out = String::new();
    let mut in_tag = false;
    for c in s.chars() {
        match c {
            '<' => in_tag = true,
            '>' => in_tag = false,
            c if !in_tag => out.push(c),
            _ => {}
        }
    }
    decode_entities(&out).split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Type de fichier de l'activité qui précède `before` : nom de l'icône Moodle (`…/f/pdf?filtericon=1` → `pdf`).
fn icon_ext(before: &str) -> String {
    let Some(i) = before.rfind("class=\"activityicon") else { return String::new() };
    let Some(tag) = before[..i].rfind("<img") else { return String::new() };
    let img = &before[tag..];
    let Some(src) = img.find("src=\"").map(|k| &img[k + 5..]) else { return String::new() };
    let src = &src[..src.find('"').unwrap_or(src.len())];
    let Some(k) = src.find("/f/") else { return String::new() };
    let name = &src[k + 3..];
    name[..name.find(['?', '/']).unwrap_or(name.len())].to_string()
}

/// Ressources, dossiers et liens d'une page de cours, dans l'ordre, avec leur section.
pub(crate) fn parse_contents(html: &str) -> Vec<Item> {
    let mut items = Vec::<Item>::new();
    let mut section = String::new();
    let mut seen = std::collections::HashSet::new();
    let mut pos = 0;
    while pos < html.len() {
        let rest = &html[pos..];
        // Prochain repère : titre de section ou lien de module.
        let next_section = rest.find("data-sectionname=\"");
        let next_link = ["/mod/resource/view.php?id=", "/mod/folder/view.php?id=", "/mod/url/view.php?id=", "/pluginfile.php/"]
            .iter()
            .filter_map(|k| rest.find(k))
            .min();
        match (next_section, next_link) {
            (Some(s), l) if l.is_none_or(|l| s < l) => {
                let from = s + 18;
                if let Some(len) = rest[from..].find('"') {
                    section = decode_entities(&rest[from..from + len]).trim().to_string();
                }
                pos += from;
            }
            (_, Some(l)) if rest[l..].starts_with("/pluginfile.php/") => {
                // Dossier affiché directement sur la page du cours : ses fichiers sont listés en ligne.
                let href_start = rest[..l].rfind('"').map_or(l, |q| q + 1);
                let href_end = l + rest[l..].find('"').unwrap_or(rest.len() - l);
                let href = decode_entities(&rest[href_start..href_end]);
                let href = href.split('?').next().unwrap_or("").to_string();
                if href.starts_with("http") && href.contains("/mod_folder/content/") && seen.insert(href.clone()) {
                    let name = href.rsplit('/').next().map(percent_decode).unwrap_or_default();
                    let ext = name.rsplit_once('.').map(|(_, e)| e.to_lowercase()).unwrap_or_default();
                    if !name.is_empty() {
                        items.push(Item { section: section.clone(), title: name, kind: ItemKind::File, url: href, ext });
                    }
                }
                pos += href_end;
            }
            (_, Some(l)) => {
                let kind = if rest[l..].starts_with("/mod/folder") {
                    ItemKind::Folder
                } else if rest[l..].starts_with("/mod/url") {
                    ItemKind::Link
                } else {
                    ItemKind::File
                };
                let ext = if kind == ItemKind::File { icon_ext(&rest[..l]) } else { String::new() };
                let href_start = rest[..l].rfind('"').map_or(l, |q| q + 1);
                let href_end = l + rest[l..].find('"').unwrap_or(rest.len() - l);
                let href = decode_entities(&rest[href_start..href_end]);
                let after = &rest[href_end..];
                // Le texte du lien commence après le `>` qui ferme la balise `<a …>`.
                let title = after
                    .find('>')
                    .and_then(|g| after[g + 1..].find("</a>").map(|e| text_of(&after[g + 1..g + 1 + e])))
                    .unwrap_or_default();
                if !title.is_empty() && seen.insert(href.clone()) {
                    items.push(Item { section: section.clone(), title, kind, url: href, ext });
                }
                pos += href_end;
            }
            _ => break,
        }
    }
    items
}

/// Cours Moodle auxquels l'étudiant est inscrit.
pub async fn courses(url: &str, user: &str, pass: &str) -> Result<Vec<Course>, Error> {
    with_session(url, user, pass, |s| async move { fetch_courses(&s).await }).await
}

/// Documents d'un cours.
pub async fn contents(url: &str, user: &str, pass: &str, course: u64) -> Result<Vec<Item>, Error> {
    with_session(url, user, pass, move |s| async move {
        let u = s.base.join(&format!("course/view.php?id={course}")).map_err(|e| Error::Server(e.to_string()))?;
        let html = get_html(&s, &u).await?;
        if debug() {
            let _ = std::fs::write(std::env::temp_dir().join(format!("moodle-course-{course}.html")), &html);
        }
        // Les dossiers sont aplatis : leurs fichiers apparaissent directement dans la section.
        let mut out = Vec::new();
        for it in parse_contents(&html) {
            if it.kind != ItemKind::Folder {
                out.push(it);
                continue;
            }
            let files = match Url::parse(&it.url) {
                Ok(u) => get_html(&s, &u).await.map(|h| parse_pluginfiles(&h)).unwrap_or_default(),
                Err(_) => Vec::new(),
            };
            let section = it.section.clone();
            if files.is_empty() {
                out.push(it);
            }
            for (name, url) in files {
                let ext = name.rsplit_once('.').map(|(_, e)| e.to_lowercase()).unwrap_or_default();
                if !out.iter().any(|o: &Item| o.url == url) {
                    out.push(Item { section: section.clone(), title: name, kind: ItemKind::File, url, ext });
                }
            }
        }
        Ok(out)
    })
    .await
}

/// Adresse réelle d'un lien Moodle (`mod/url/view.php`) : Moodle redirige vers le site externe.
pub async fn resolve_link(url: &str, user: &str, pass: &str, link: &str) -> Result<String, Error> {
    let link = link.to_string();
    with_session(url, user, pass, move |s| {
        let link = link.clone();
        async move {
            let u = Url::parse(&link).map_err(|e| Error::Server(e.to_string()))?;
            if u.host_str() != s.base.host_str() {
                return Err(Error::Server("lien hors de Moodle refusé".into()));
            }
            let res = s.client.get(u).send().await?;
            if res.url().path().starts_with("/login") {
                return Err(Error::Expired);
            }
            // Redirection automatique : l'adresse finale est celle du site externe. Sinon (page intermédiaire
            // de Moodle), on garde le lien du cours : il s'ouvre dans le navigateur.
            let end = res.url().clone();
            Ok(if matches!(end.scheme(), "http" | "https") { end.to_string() } else { link })
        }
    })
    .await
}

/// Fichiers d'un dossier Moodle : `(nom, url pluginfile)`.
pub async fn folder_files(url: &str, user: &str, pass: &str, item: &Item) -> Result<Vec<(String, String)>, Error> {
    let item = item.clone();
    with_session(url, user, pass, move |s| {
        let item = item.clone();
        async move {
            let u = Url::parse(&item.url).map_err(|e| Error::Server(e.to_string()))?;
            let html = get_html(&s, &u).await?;
            Ok(parse_pluginfiles(&html))
        }
    })
    .await
}

/// Liens `pluginfile.php` d'une page (dossier), avec le nom de fichier décodé.
pub(crate) fn parse_pluginfiles(html: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    let mut pos = 0;
    while let Some(i) = html[pos..].find("/pluginfile.php/") {
        let abs = pos + i;
        let start = html[..abs].rfind('"').map_or(abs, |q| q + 1);
        let end = abs + html[abs..].find('"').unwrap_or(html.len() - abs);
        let href = decode_entities(&html[start..end]);
        let href = href.split('?').next().unwrap_or("").to_string();
        let name = href.rsplit('/').next().map(percent_decode).unwrap_or_default();
        if !name.is_empty() && href.starts_with("http") && !out.iter().any(|(_, u)| *u == href) {
            out.push((name, href));
        }
        pos = end;
    }
    out
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && let Some(hex) = s.get(i + 1..i + 3)
            && let Ok(v) = u8::from_str_radix(hex, 16)
        {
            out.push(v);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Télécharge un fichier (`mod/resource/view.php` ou lien `pluginfile.php`) : `(nom, octets)`.
pub async fn download(url: &str, user: &str, pass: &str, file_url: &str) -> Result<(String, Vec<u8>), Error> {
    let file_url = file_url.to_string();
    with_session(url, user, pass, move |s| {
        let file_url = file_url.clone();
        async move {
            let u = Url::parse(&file_url).map_err(|e| Error::Server(e.to_string()))?;
            if u.host_str() != s.base.host_str() {
                return Err(Error::Server("lien hors de Moodle refusé".into()));
            }
            let res = s.client.get(u).send().await?;
            if res.url().path().starts_with("/login") {
                return Err(Error::Expired);
            }
            if !res.status().is_success() {
                return Err(Error::Server(format!("HTTP {}", res.status().as_u16())));
            }
            let name = res.url().path_segments().and_then(|mut p| p.next_back()).map(percent_decode).unwrap_or_default();
            let name = if name.is_empty() { "document".to_string() } else { name };
            Ok((name, res.bytes().await?.to_vec()))
        }
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sesskey() {
        assert_eq!(parse_sesskey(r#"M.cfg = {"wwwroot":"x","sesskey":"AbC123xYz9","themerev":"1"}"#).as_deref(), Some("AbC123xYz9"));
        assert_eq!(parse_sesskey("rien"), None);
    }

    #[test]
    fn cours_ajax() {
        let v = json!([{"error": false, "data": {"courses": [
            {"id": 12, "fullname": "Analyse &amp; Alg&egrave;bre", "shortname": "ANA"},
            {"id": 13, "fullname": "Physique", "shortname": "PHY"}]}}]);
        let c = parse_courses(&v).unwrap();
        assert_eq!(c.len(), 2);
        assert_eq!(c[0].id, 12);
        let exp = json!([{"error": true, "exception": {"errorcode": "servicerequireslogin", "message": "x"}}]);
        assert!(matches!(parse_courses(&exp), Err(Error::Expired)));
    }

    #[test]
    fn contenu_du_cours() {
        let html = r#"<li class="section" data-sectionname="Chapitre 1 : Limites">
            <img src="https://cours.cyu.fr/theme/image.php/boost_union/core/1/f/pdf?filtericon=1" class="activityicon " alt="">
            <a class="aalink" href="https://cours.cyu.fr/mod/resource/view.php?id=101"><span class="instancename">Cours 1 <span class="accesshide"> Fichier</span></span></a>
            <a class="aalink" href="https://cours.cyu.fr/mod/folder/view.php?id=102"><span class="instancename">TD &amp; corrections <span class="accesshide"> Dossier</span></span></a>
            <a href="https://cours.cyu.fr/mod/forum/view.php?id=9">Forum</a>
            <img src="https://cours.cyu.fr/theme/image.php/boost_union/url/1/monologo" class="activityicon " alt="">
            <a href="https://cours.cyu.fr/mod/url/view.php?id=104"><span class="instancename">Doc officielle <span class="accesshide "> URL</span></span></a></li>
            <li class="section" data-sectionname="Annales">
            <a href="https://cours.cyu.fr/mod/resource/view.php?id=103"><span class="instancename">Annale 2024</span></a>
            <a href="https://cours.cyu.fr/mod/resource/view.php?id=103"><span class="instancename">Annale 2024</span></a></li>"#;
        let it = parse_contents(html);
        assert_eq!(it.len(), 4);
        assert_eq!(it[0].ext, "pdf");
        assert_eq!((it[2].title.as_str(), it[2].kind, it[2].ext.as_str()), ("Doc officielle", ItemKind::Link, ""));
        assert_eq!((it[0].section.as_str(), it[0].title.as_str(), it[0].kind), ("Chapitre 1 : Limites", "Cours 1", ItemKind::File));
        assert_eq!((it[1].title.as_str(), it[1].kind), ("TD & corrections", ItemKind::Folder));
        assert_eq!((it[3].section.as_str(), it[3].title.as_str()), ("Annales", "Annale 2024"));
    }

    #[test]
    fn dossier_affiche_sur_la_page() {
        let html = r#"<div data-sectionname="Semaine 1"></div><div class="foldertree">
            <a href="https://cours.cyu.fr/pluginfile.php/55/mod_folder/content/0/Sous%20dossier/TD%201.pdf?forcedownload=1">TD 1.pdf</a>
            <a href="https://cours.cyu.fr/pluginfile.php/55/mod_folder/content/0/TD%201.pdf?forcedownload=1">x</a></div>
            <img src="https://cours.cyu.fr/pluginfile.php/9/course/overviewfiles/a.png">"#;
        let it = parse_contents(html);
        assert_eq!(it.len(), 2);
        assert_eq!(it[0].title, "TD 1.pdf");
        assert_eq!(it[0].section, "Semaine 1");
        assert_eq!(it[0].ext, "pdf");
    }

    #[test]
    fn fichiers_d_un_dossier() {
        let html = r#"<a href="https://cours.cyu.fr/pluginfile.php/55/mod_folder/content/0/TD%201.pdf?forcedownload=1">TD 1.pdf</a>
            <a href="https://cours.cyu.fr/pluginfile.php/55/mod_folder/content/0/Corrig%C3%A9.pdf?forcedownload=1">x</a>"#;
        let f = parse_pluginfiles(html);
        assert_eq!(f.len(), 2);
        assert_eq!(f[0].0, "TD 1.pdf");
        assert_eq!(f[1].0, "Corrigé.pdf");
    }

    #[test]
    fn url_cas() {
        let u = cas_url(&base_url("").unwrap()).unwrap();
        assert_eq!(
            u.as_str(),
            "https://authentification.cyu.fr/cas/login?service=https%3A%2F%2Fcours.cyu.fr%2Flogin%2Findex.php%3FauthCASattras%3DCASattras"
        );
        assert!(base_url("http://x").is_err());
    }
}
