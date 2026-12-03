//! Notifications système fournies par l'hôte (PC : `notify-send` ; Android : `NotificationManager` via JNI).
//! Sans fournisseur, `notifier` ne fait rien : l'appli affiche de toute façon le message dans ses écrans.
use std::sync::OnceLock;

type Notifier = Box<dyn Fn(&str, &str) + Send + Sync>;
static NOTIFIER: OnceLock<Notifier> = OnceLock::new();

/// Installe le fournisseur : reçoit le titre et le texte de la notification.
pub fn set_notifier(f: impl Fn(&str, &str) + Send + Sync + 'static) {
    let _ = NOTIFIER.set(Box::new(f));
}

/// Vrai si l'hôte sait afficher une notification système.
pub fn disponible() -> bool {
    NOTIFIER.get().is_some()
}

pub fn notifier(titre: &str, texte: &str) {
    if let Some(f) = NOTIFIER.get() {
        f(titre, texte);
    }
}

// ---- Android : contrôle en arrière-plan et permission --------------------------------------------------------

type Planif = Box<dyn Fn(bool) + Send + Sync>;
type Permission = Box<dyn Fn() + Send + Sync>;
static PLANIF: OnceLock<Planif> = OnceLock::new();
static PERMISSION: OnceLock<Permission> = OnceLock::new();

/// Fournisseur de l'hôte qui (dé)programme le contrôle périodique des dépassements, appli fermée.
pub fn set_arriere_plan(f: impl Fn(bool) + Send + Sync + 'static) {
    let _ = PLANIF.set(Box::new(f));
}

/// Vrai si l'hôte sait contrôler les dépassements appli fermée (Android).
pub fn arriere_plan() -> bool {
    PLANIF.get().is_some()
}

pub fn planifier(actif: bool) {
    if let Some(f) = PLANIF.get() {
        f(actif);
    }
}

/// Fournisseur de la demande de permission « notifications » (Android 13+).
pub fn set_permission(f: impl Fn() + Send + Sync + 'static) {
    let _ = PERMISSION.set(Box::new(f));
}

pub fn demander_permission() {
    if let Some(f) = PERMISSION.get() {
        f();
    }
}
