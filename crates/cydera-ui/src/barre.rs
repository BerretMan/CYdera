//! Widget du chrono dans la barre du haut d'Ubuntu (extension GNOME Shell).
//!
//! L'extension (`assets/gnome/`) est intégrée à l'exécutable : activer l'option la copie dans
//! `~/.local/share/gnome-shell/extensions/` puis l'active, la désactiver la coupe. L'échange avec
//! l'appli passe par les mêmes fichiers que les widgets Android (`core::widget`).
//! Sous Wayland, GNOME ne découvre une extension nouvellement copiée qu'à la prochaine session.
use eframe::egui;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

pub const UUID: &str = "cydera-chrono@cytech.local";
const FICHIERS: [(&str, &str); 2] =
    [("extension.js", include_str!("../assets/gnome/extension.js")), ("metadata.json", include_str!("../assets/gnome/metadata.json"))];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Etat {
    /// Extension active dans la barre.
    Active,
    /// Copiée mais pas encore chargée par GNOME Shell : déconnexion/reconnexion nécessaire.
    Reconnexion,
    /// Pas de GNOME Shell (ou `gnome-extensions` absent).
    Indisponible,
}

fn dossier() -> Option<PathBuf> {
    cydera_core::platform::data_dir().map(|d| d.join("gnome-shell/extensions").join(UUID))
}

/// Lance `gnome-extensions` avec un délai maximal (5 s) : s'il se bloque, on le tue au lieu de
/// laisser le fil et le processus pendre indéfiniment.
fn gnome_ext(args: &[&str]) -> Option<String> {
    use std::io::Read;
    let mut enfant =
        Command::new("gnome-extensions").args(args).stdin(Stdio::null()).stderr(Stdio::null()).stdout(Stdio::piped()).spawn().ok()?;
    let mut sortie = enfant.stdout.take()?;
    let lecteur = std::thread::spawn(move || {
        let mut v = Vec::new();
        let _ = sortie.by_ref().take(1 << 20).read_to_end(&mut v);
        v
    });
    let debut = std::time::Instant::now();
    let statut = loop {
        match enfant.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) if debut.elapsed().as_secs() < 5 => std::thread::sleep(std::time::Duration::from_millis(25)),
            _ => {
                let _ = enfant.kill();
                let _ = enfant.wait();
                return None;
            }
        }
    };
    let v = lecteur.join().ok()?;
    statut.success().then(|| String::from_utf8_lossy(&v).into_owned())
}

/// Copie l'extension (si elle a changé) et demande son activation.
fn installer() {
    let Some(d) = dossier() else { return };
    let _ = std::fs::create_dir_all(&d);
    for (nom, contenu) in FICHIERS {
        let p = d.join(nom);
        if std::fs::read_to_string(&p).ok().as_deref() != Some(contenu) {
            let _ = std::fs::write(p, contenu);
        }
    }
    gnome_ext(&["enable", UUID]);
}

fn mesurer() -> Etat {
    match gnome_ext(&["info", UUID]) {
        Some(s) if s.lines().any(|l| l.trim().eq_ignore_ascii_case("state: active") || l.trim().eq_ignore_ascii_case("state: enabled")) => {
            Etat::Active
        }
        Some(_) => Etat::Reconnexion,
        // GNOME ne connaît pas encore l'extension : `info` échoue alors que gnome-extensions existe.
        None if gnome_ext(&["version"]).is_some() => Etat::Reconnexion,
        None => Etat::Indisponible,
    }
}

/// État de l'extension, mesuré hors du fil d'interface (`gnome-extensions` met un moment à répondre).
#[derive(Clone, Default)]
pub struct Barre(Arc<Mutex<Option<Etat>>>, Arc<AtomicBool>);

impl Barre {
    /// Verrou tolérant : un fil paniqué ne doit jamais faire tomber l'interface.
    fn verrou(&self) -> MutexGuard<'_, Option<Etat>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn etat(&self) -> Option<Etat> {
        *self.verrou()
    }

    /// Oublie l'état (réaffiché après une nouvelle mesure).
    pub fn oublier(&self) {
        *self.verrou() = None;
    }

    /// Un seul travail à la fois : sans ce garde-fou, `mesurer` (appelé à chaque image tant que
    /// l'état est inconnu) lançait une rafale de processus `gnome-extensions`.
    fn lancer(&self, ctx: &egui::Context, f: fn()) {
        if self.1.swap(true, Ordering::AcqRel) {
            return;
        }
        let (cette, ctx) = (self.clone(), ctx.clone());
        let lance = std::thread::Builder::new().name("barre-ubuntu".into()).spawn(move || {
            // Le garde-fou doit toujours être relâché, même si le travail échoue.
            let etat = std::panic::catch_unwind(|| {
                f();
                mesurer()
            })
            .unwrap_or(Etat::Indisponible);
            *cette.verrou() = Some(etat);
            cette.1.store(false, Ordering::Release);
            ctx.request_repaint();
        });
        if lance.is_err() {
            self.1.store(false, Ordering::Release);
        }
    }

    /// Mesure l'état si on ne le connaît pas.
    pub fn mesurer(&self, ctx: &egui::Context) {
        if self.etat().is_none() {
            self.lancer(ctx, || {});
        }
    }

    pub fn activer(&self, ctx: &egui::Context) {
        self.lancer(ctx, installer);
    }

    pub fn desactiver(&self, ctx: &egui::Context) {
        self.lancer(ctx, || {
            gnome_ext(&["disable", UUID]);
        });
    }
}
