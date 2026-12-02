//! Connexion SSO « comme un navigateur » partagée (webmail, Moodle) : chaîne de redirections et de formulaires
//! jusqu'au CAS `authentification.cyu.fr`, où l'on poste identifiant ENT + mot de passe.

use reqwest::Url;
use reqwest::cookie::{CookieStore, Jar};
use std::sync::Arc;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("réseau : {0}")]
    Network(#[from] reqwest::Error),
    #[error("identifiant ou mot de passe ENT refusé")]
    Login,
    #[error("étape de connexion inattendue : {0}")]
    Sso(String),
}

pub(crate) fn cookie_value(jar: &Jar, url: &Url, name: &str) -> Option<String> {
    let all = jar.cookies(url)?;
    let all = all.to_str().ok()?;
    all.split(';').map(str::trim).find_map(|kv| kv.strip_prefix(name)?.strip_prefix('=').map(str::to_string)).filter(|v| !v.is_empty())
}

/// URL sans la requête ni le fragment (pour les messages d'erreur : rien de secret).
pub(crate) fn bare(u: &Url) -> String {
    format!("{}://{}{}", u.scheme(), u.host_str().unwrap_or(""), u.path())
}

/// Connexion « comme un navigateur » : part de `start`, soumet chaque formulaire rencontré (identifiant et mot de passe
/// sur celui du CAS) et s'arrête dès que `done` reconnaît l'URL courante. Renvoie le client (cookies compris), le jar
/// et l'URL finale.
pub(crate) async fn login(
    start: Url,
    user: &str,
    pass: &str,
    done: impl Fn(&Jar, &Url) -> bool,
    debug: &str,
) -> Result<(reqwest::Client, Arc<Jar>, Url), Error> {
    let jar = Arc::new(Jar::default());
    let client = crate::net::client_builder()
        .cookie_provider(jar.clone())
        .redirect(reqwest::redirect::Policy::limited(20))
        .timeout(std::time::Duration::from_secs(25))
        .user_agent("Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/130.0 Safari/537.36")
        .build()?;
    let mut resp = client.get(start).send().await?;
    let mut posted_password = false;
    for _ in 0..10 {
        let url = resp.url().clone();
        if done(&jar, &url) {
            return Ok((client, jar, url));
        }
        let status = resp.status();
        let html = resp.text().await?;
        let Some(form) = pick_form(&html) else {
            return Err(Error::Sso(format!("{} (HTTP {}, pas de formulaire)", bare(&url), status.as_u16())));
        };
        if std::env::var_os(debug).is_some() {
            let names: Vec<&str> = form.fields.iter().map(|(k, _)| k.as_str()).collect();
            eprintln!(
                "[sso] {} HTTP {} → form {} {:?} mdp={}",
                bare(&url),
                status.as_u16(),
                form.action.split('?').next().unwrap_or(""),
                names,
                form.has_password
            );
        }
        let mut fields = form.fields.clone();
        if form.has_password {
            if posted_password {
                return Err(Error::Login);
            }
            posted_password = true;
            for (k, v) in fields.iter_mut() {
                match k.as_str() {
                    "username" | "j_username" => *v = user.to_string(),
                    "password" | "j_password" => *v = pass.to_string(),
                    _ => {}
                }
            }
        }
        let action = if form.action.is_empty() { url.clone() } else { url.join(&form.action).map_err(|e| Error::Sso(e.to_string()))? };
        resp = if form.method_get {
            let mut u = action;
            u.query_pairs_mut().extend_pairs(fields.iter().map(|(k, v)| (k.as_str(), v.as_str())));
            client.get(u).send().await?
        } else {
            client.post(action).form(&fields).send().await?
        };
    }
    Err(Error::Sso("trop d'étapes de connexion".into()))
}

/// Formulaire HTML réduit à ce qu'il faut pour le soumettre.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Form {
    action: String,
    method_get: bool,
    fields: Vec<(String, String)>,
    has_password: bool,
}

/// Valeur d'un attribut dans une balise (guillemets doubles ou simples), entités décodées.
pub(crate) fn attr(tag: &str, name: &str) -> Option<String> {
    let lower = tag.to_ascii_lowercase();
    let mut from = 0;
    while let Some(i) = lower[from..].find(name) {
        let i = from + i;
        from = i + name.len();
        let before = lower[..i].chars().last().unwrap_or(' ');
        if !before.is_whitespace() {
            continue;
        }
        let rest = tag[from..].trim_start();
        let Some(rest) = rest.strip_prefix('=') else { continue };
        let rest = rest.trim_start();
        let q = rest.chars().next()?;
        if q == '"' || q == '\'' {
            let end = rest[1..].find(q)?;
            return Some(decode_entities(&rest[1..1 + end]));
        }
        let end = rest.find(|c: char| c.is_whitespace() || c == '>' || c == '/').unwrap_or(rest.len());
        return Some(decode_entities(&rest[..end]));
    }
    None
}

pub(crate) fn decode_entities(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let Some(end) = rest.find(';').filter(|&e| e <= 10) else {
            out.push('&');
            rest = &rest[1..];
            continue;
        };
        let ent = &rest[1..end];
        let ch = match ent {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            _ if ent.starts_with("#x") || ent.starts_with("#X") => u32::from_str_radix(&ent[2..], 16).ok().and_then(char::from_u32),
            _ if ent.starts_with('#') => ent[1..].parse().ok().and_then(char::from_u32),
            _ => None,
        };
        match ch {
            Some(c) => {
                out.push(c);
                rest = &rest[end + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

fn parse_forms(html: &str) -> Vec<Form> {
    let lower = html.to_ascii_lowercase();
    let mut out = Vec::new();
    let mut pos = 0;
    while let Some(i) = lower[pos..].find("<form") {
        let start = pos + i;
        let tag_end = start + lower[start..].find('>').unwrap_or(lower.len() - start);
        let end = lower[tag_end..].find("</form").map(|e| tag_end + e).unwrap_or(lower.len());
        let tag = &html[start..tag_end];
        let mut f = Form {
            action: attr(tag, "action").unwrap_or_default(),
            method_get: attr(tag, "method").is_some_and(|m| m.eq_ignore_ascii_case("get")),
            ..Default::default()
        };
        let body = &html[tag_end..end];
        let lb = &lower[tag_end..end];
        // boutons d'envoi nommés : on garde « _eventId_proceed » (Continuer / Accepter) s'il existe
        let mut submits: Vec<(String, String)> = Vec::new();
        let mut q = 0;
        while let Some(j) = lb[q..].find("<button") {
            let s = q + j;
            let e = s + lb[s..].find('>').unwrap_or(lb.len() - s);
            let t = &body[s..e];
            q = e;
            if let Some(name) = attr(t, "name")
                && attr(t, "type").is_none_or(|ty| ty.eq_ignore_ascii_case("submit"))
            {
                submits.push((name, attr(t, "value").unwrap_or_default()));
            }
        }
        let mut p = 0;
        while let Some(j) = lb[p..].find("<input") {
            let s = p + j;
            let e = s + lb[s..].find('>').unwrap_or(lb.len() - s);
            let t = &body[s..e];
            p = e;
            let ty = attr(t, "type").unwrap_or_else(|| "text".into()).to_ascii_lowercase();
            if ty == "password" {
                f.has_password = true;
            }
            let Some(name) = attr(t, "name") else { continue };
            if ty == "submit" {
                submits.push((name, attr(t, "value").unwrap_or_default()));
                continue;
            }
            if matches!(ty.as_str(), "button" | "image" | "reset")
                || (matches!(ty.as_str(), "checkbox" | "radio") && !t.to_ascii_lowercase().contains("checked"))
            {
                continue;
            }
            f.fields.push((name, attr(t, "value").unwrap_or_default()));
        }
        let has_proceed = f.fields.iter().any(|(k, _)| k == "_eventId_proceed");
        if !has_proceed
            && let Some(b) =
                submits.iter().find(|(k, _)| k == "_eventId_proceed").or_else(|| submits.iter().find(|(k, _)| !k.contains("Reject")))
        {
            f.fields.push(b.clone());
        }
        out.push(f);
        pos = end.max(start + 5);
    }
    out
}

/// Formulaire à soumettre : celui du mot de passe s'il y en a un, sinon le premier qui a des champs.
pub(crate) fn pick_form(html: &str) -> Option<Form> {
    let mut forms = parse_forms(html);
    if let Some(i) = forms.iter().position(|f| f.has_password) {
        return Some(forms.swap_remove(i));
    }
    forms.into_iter().find(|f| !f.fields.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn idp_session_form() {
        let html = r#"<form name="form1" action="/idp/profile/SAML2/Redirect/SSO?execution=e1s1" method="post">
            <input type="hidden" name="csrf_token" value="_abc&amp;def" />
            <input name="shib_idp_ls_supported" type="hidden" />
            <input name="_eventId_proceed" type="hidden" />
            <input type="submit" value="Continue" /></form>"#;
        let f = pick_form(html).unwrap();
        assert_eq!(f.action, "/idp/profile/SAML2/Redirect/SSO?execution=e1s1");
        assert!(!f.method_get && !f.has_password);
        assert_eq!(f.fields[0], ("csrf_token".into(), "_abc&def".into()));
        assert_eq!(f.fields.len(), 3);
        let base = Url::parse("https://idp.cyu.fr/idp/profile/SAML2/Redirect/SSO?execution=e1s1").unwrap();
        assert_eq!(base.join(&f.action).unwrap().as_str(), "https://idp.cyu.fr/idp/profile/SAML2/Redirect/SSO?execution=e1s1");
    }

    #[test]
    fn cas_login_form_preferred() {
        let html = r#"<form id="lang" action="x"><input type="hidden" name="locale" value="fr"></form>
            <form method="post" id="fm1" action="login" onsubmit="loginFormSubmission();">
            <input class="mdc-text-field__input form-control" id="username" size="25" type="text" required name="username" value="" />
            <input class="pwd" type="password" id="password" required name="password" value=""/>
            <input type="hidden" name="execution" value="e1&#x2f;s2"/>
            <input type="hidden" name="_eventId" value="submit"/>
            <input type="hidden" name="geolocation"/></form>"#;
        let f = pick_form(html).unwrap();
        assert!(f.has_password);
        assert_eq!(f.action, "login");
        let names: Vec<&str> = f.fields.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(names, ["username", "password", "execution", "_eventId", "geolocation"]);
        assert_eq!(f.fields[2].1, "e1/s2");
        let base = Url::parse("https://authentification.cyu.fr/cas/login?service=x").unwrap();
        assert_eq!(base.join(&f.action).unwrap().path(), "/cas/login");
    }

    #[test]
    fn consent_accepts() {
        let html = r#"<form action="/idp/profile/SAML2/Redirect/SSO?execution=e1s3" method="post">
            <input type="hidden" name="csrf_token" value="t"/>
            <input type="checkbox" name="_shib_idp_consentIds" value="mail" checked>
            <input type="radio" name="_shib_idp_consentOptions" value="_shib_idp_doNotRememberConsent">
            <input type="radio" name="_shib_idp_consentOptions" value="_shib_idp_rememberConsent" checked>
            <input type="submit" name="_eventId_AttributeReleaseRejected" value="Refuser">
            <input type="submit" name="_eventId_proceed" value="Accepter"></form>"#;
        let f = pick_form(html).unwrap();
        assert_eq!(
            f.fields,
            vec![
                ("csrf_token".into(), "t".into()),
                ("_shib_idp_consentIds".into(), "mail".into()),
                ("_shib_idp_consentOptions".into(), "_shib_idp_rememberConsent".into()),
                ("_eventId_proceed".into(), "Accepter".into()),
            ]
        );
    }

    #[test]
    fn saml_autosubmit() {
        let html = r#"<body onload="document.forms[0].submit()"><form action="https&#x3a;&#x2f;&#x2f;sp.partage.renater.fr&#x2f;Shibboleth.sso&#x2f;SAML2&#x2f;POST" method="post">
            <input type="hidden" name="RelayState" value="ss&#x3a;mem&#x3a;12"/><input type="hidden" name="SAMLResponse" value="PHNhbWw+"/></form>"#;
        let f = pick_form(html).unwrap();
        assert_eq!(f.action, "https://sp.partage.renater.fr/Shibboleth.sso/SAML2/POST");
        assert_eq!(f.fields, vec![("RelayState".into(), "ss:mem:12".into()), ("SAMLResponse".into(), "PHNhbWw+".into())]);
    }
}
