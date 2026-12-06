//! Écran « Classement » : classement hebdomadaire des élèves, profils et réglages de confidentialité.
//!
//! Tout est opt-in. Ce que l'élève masque n'est jamais calculé ni envoyé (`leaderboard::build`).
//! Les envois partent de `tick` (toutes les 10 min) et à chaque changement de réglage.
use super::*;
use crate::config::Config;
use crate::study::{abbrev_subject, fmt_short};
use cydera_core::classement::{self as api, Compte, Periode, Presence, Profil, Top, Voisin};
use cydera_core::depasse::{self, Rangs};
use cydera_core::leaderboard::{self, NomAffiche, Privacy};

const PUSH_EVERY: u64 = 600;
/// Rythme du signal « je révise » (tant que le chrono tourne) et de la liste de ceux qui révisent : 10 min, pour
/// ménager les requêtes du serveur gratuit. Un changement d'état (départ, pause, autre matière) part après 15 s au plus.
const PRESENCE_EVERY: u64 = 600;
const PRESENCE_MIN_GAP: u64 = 15;

enum Msg {
    /// Inscription automatique avec la messagerie.
    Auto(Result<Compte, String>),
    Top(Result<Top, String>),
    Profil(String, Result<Profil, String>),
    Pushed(Result<(), String>),
    Presence(Result<(), String>),
    Live(Result<Vec<Presence>, String>),
    /// Relevé de rang d'une période (début de la période, réponse), pour détecter les dépassements.
    Rang(Periode, String, Result<Top, String>),
    Deleted(Result<(), String>),
    /// Photo GitHub décodée (`None` = introuvable ou illisible).
    Avatar(String, Option<egui::ColorImage>),
}

/// Photo d'un compte GitHub : en cours de chargement, prête, ou impossible (on ne réessaie pas).
enum Av {
    Charge,
    Prete(egui::TextureHandle),
    Echec,
}

/// Téléchargements de photos simultanés au plus.
const AVATARS_MAX: usize = 6;

#[derive(Clone, PartialEq)]
enum Vue {
    Top,
    Profil(String),
}

pub struct Classement {
    pub show: bool,
    /// Demande d'ouvrir les réglages (écran « Paramètres »), lue par l'appli après `window`.
    pub ouvrir_reglages: bool,
    rt: tokio::runtime::Handle,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    compte: Option<Compte>,
    vue: Vue,
    // connexion
    busy: bool,
    error: Option<String>,
    /// Dernière tentative d'inscription automatique (une toutes les 5 min au plus).
    auto_essai: Option<Instant>,
    // classement
    periode: Periode,
    /// Un jour de la période affichée.
    ancre: NaiveDate,
    top: Option<Top>,
    top_pending: bool,
    profil: Option<(String, Result<Profil, String>)>,
    /// Lundi de la semaine affichée sur le profil (`None` = semaine en cours).
    profil_sem: Option<NaiveDate>,
    // envoi
    dirty: bool,
    last_push: Option<Instant>,
    push_state: Option<Result<(), String>>,
    confirm_delete: bool,
    // présence
    /// Dernier état de présence envoyé (matière abrégée ou `None` = je ne révise pas) et quand.
    presence_sent: Option<(Option<String>, Instant)>,
    presence_busy: bool,
    /// Élèves qui révisent en ce moment (dernière lecture de `/live`).
    live: Vec<Presence>,
    live_at: Option<Instant>,
    live_pending: bool,
    // dépassements
    rangs: Rangs,
    rangs_at: Option<Instant>,
    /// Relevés de rang encore attendus pour ce tour (4 périodes).
    rangs_attendus: usize,
    /// Dépassements trouvés pendant ce tour : (période, celui qui t'a dépassé).
    depasses: Vec<(Periode, Voisin)>,
    /// Dernier message de dépassement, affiché en haut de l'écran Classement jusqu'à ce qu'on le ferme.
    depasse_msg: Option<String>,
    derniere_phrase: Option<usize>,
    /// Dernier contenu écrit pour le contrôle en arrière-plan d'Android (évite de réécrire à chaque image).
    bg_ecrit: Option<String>,
    /// Photos GitHub, par nom (en minuscules).
    avatars: std::collections::HashMap<String, Av>,
}

impl Classement {
    pub fn new(rt: tokio::runtime::Handle) -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            show: false,
            ouvrir_reglages: false,
            rt,
            tx,
            rx,
            compte: Compte::load(),
            vue: Vue::Top,
            busy: false,
            error: None,
            auto_essai: None,
            periode: Periode::Semaine,
            ancre: now().date(),
            top: None,
            top_pending: false,
            profil: None,
            profil_sem: None,
            dirty: false,
            last_push: None,
            push_state: None,
            confirm_delete: false,
            presence_sent: None,
            presence_busy: false,
            live: Vec::new(),
            live_at: None,
            live_pending: false,
            rangs: Rangs::load(),
            rangs_at: None,
            rangs_attendus: 0,
            depasses: Vec::new(),
            depasse_msg: None,
            derniere_phrase: None,
            bg_ecrit: None,
            avatars: std::collections::HashMap::new(),
        }
    }

    /// Photo d'un compte GitHub si elle est prête ; lance son téléchargement la première fois.
    fn avatar(&mut self, ctx: &egui::Context, login: &str) -> Option<egui::TextureHandle> {
        let cle = api::valid_github(login)?.to_ascii_lowercase();
        match self.avatars.get(&cle) {
            Some(Av::Prete(t)) => return Some(t.clone()),
            Some(_) => return None,
            None => {}
        }
        if self.avatars.values().filter(|a| matches!(a, Av::Charge)).count() >= AVATARS_MAX {
            return None; // réessayé à l'image suivante
        }
        self.avatars.insert(cle.clone(), Av::Charge);
        let rt = self.rt.clone();
        self.spawn(ctx, async move {
            let img = match api::avatar(&cle).await {
                Ok(octets) => rt
                    .spawn_blocking(move || {
                        let im = image::load_from_memory(&octets).ok()?.thumbnail(192, 192).to_rgba8();
                        let taille = [im.width() as usize, im.height() as usize];
                        Some(egui::ColorImage::from_rgba_unmultiplied(taille, im.as_raw()))
                    })
                    .await
                    .ok()
                    .flatten(),
                Err(_) => None,
            };
            Msg::Avatar(cle, img)
        });
        None
    }

    /// Pastille ronde : la photo si on l'a, sinon l'initiale du nom.
    fn pastille(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, github: Option<&str>, nom: &str, d: f32) {
        let (rect, _) = ui.allocate_exact_size(egui::vec2(d, d), egui::Sense::hover());
        match github.and_then(|g| self.avatar(ctx, g)) {
            Some(tex) => {
                egui::Image::new(&tex)
                    .fit_to_exact_size(egui::vec2(d, d))
                    .corner_radius(egui::CornerRadius::same((d / 2.0) as u8))
                    .paint_at(ui, rect);
            }
            None => {
                ui.painter().circle_filled(rect.center(), d / 2.0, theme::LINE());
                let ini = nom.chars().find(|c| c.is_alphanumeric()).map(|c| c.to_uppercase().to_string()).unwrap_or_default();
                ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, ini, bold(d * 0.5), theme::MUTED());
            }
        }
    }

    pub fn toggle(&mut self) {
        self.show = !self.show;
        if self.show {
            self.top = None;
            self.live_at = None;
        }
    }

    /// Retour (Android) : sous-écran → classement. Faux = rien à faire, on ferme la page.
    pub fn back(&mut self) -> bool {
        if self.show && self.vue != Vue::Top {
            self.vue = Vue::Top;
            return true;
        }
        false
    }

    fn spawn<F>(&self, ctx: &egui::Context, f: F)
    where
        F: std::future::Future<Output = Msg> + Send + 'static,
    {
        let (tx, ctx) = (self.tx.clone(), ctx.clone());
        self.rt.spawn(async move {
            let _ = tx.send(f.await);
            ctx.request_repaint();
        });
    }

    fn load_top(&mut self, ctx: &egui::Context, cfg: &Config) {
        self.top_pending = true;
        let (url, periode, ancre) = (cfg.classement_url.clone(), self.periode, self.ancre);
        self.spawn(ctx, async move { Msg::Top(api::top(&url, periode, ancre, None).await) });
    }

    /// Envoie les agrégats filtrés (ou le retrait si l'élève ne participe plus).
    fn push(&mut self, ctx: &egui::Context, cfg: &Config, chrono: &Chrono) {
        let Some(c) = self.compte.clone() else { return };
        self.dirty = false;
        self.last_push = Some(Instant::now());
        let p = cfg.classement.clone();
        let (prenom, nom) = if c.prenom.is_empty() || c.nom.is_empty() {
            leaderboard::nom_depuis_adresse(&c.email).unwrap_or_default()
        } else {
            (c.prenom.clone(), c.nom.clone())
        };
        let display = leaderboard::nom_affiche(&prenom, &nom, &p);
        let payload = leaderboard::build(&chrono.sessions_with_live(), now().date(), &p);
        let (url, body) = (cfg.classement_url.clone(), api::push_body(&display, &p, &payload));
        self.spawn(ctx, async move { Msg::Pushed(api::push(&url, &c.token, body).await) });
    }

    /// Appelé à chaque image : envois périodiques et réponses du réseau.
    pub fn poll(&mut self, ctx: &egui::Context, cfg: &mut Config, chrono: &Chrono) {
        while let Ok(m) = self.rx.try_recv() {
            self.busy = false;
            match m {
                Msg::Auto(Ok(c)) => {
                    cfg.classement = Privacy::default();
                    self.connecte(c, cfg);
                }
                Msg::Auto(Err(e)) => self.error = Some(format!("Inscription automatique impossible : {e}")),
                Msg::Top(r) => {
                    self.top_pending = false;
                    match r {
                        Ok(t) => {
                            self.top = Some(t);
                            self.error = None;
                        }
                        Err(e) => self.error = Some(e),
                    }
                }
                Msg::Profil(id, r) => self.profil = Some((id, r)),
                Msg::Avatar(cle, img) => {
                    let av = match img {
                        Some(i) => Av::Prete(ctx.load_texture(format!("gh-{cle}"), i, egui::TextureOptions::LINEAR)),
                        None => Av::Echec,
                    };
                    self.avatars.insert(cle, av);
                }
                Msg::Pushed(r) => self.push_state = Some(r),
                Msg::Presence(r) => {
                    self.presence_busy = false;
                    if r.is_err() {
                        // Simple signal : pas d'erreur à l'écran, on réessaiera au prochain tour.
                        self.presence_sent = self.presence_sent.take().map(|(v, _)| (v, Instant::now()));
                    }
                }
                Msg::Rang(p, fenetre, r) => {
                    self.rangs_attendus = self.rangs_attendus.saturating_sub(1);
                    if let Ok(t) = r
                        && let Some(v) = self.rangs.releve(p, &fenetre, t.me.as_ref())
                    {
                        self.depasses.push((p, v));
                    }
                    if self.rangs_attendus == 0 {
                        self.rangs.save();
                        self.annonce_depasses();
                    }
                }
                Msg::Live(r) => {
                    self.live_pending = false;
                    self.live_at = Some(Instant::now());
                    if let Ok(v) = r {
                        self.live = v;
                    }
                }
                Msg::Deleted(Ok(())) => {
                    Compte::forget();
                    self.compte = None;
                    // Désinscription voulue : l'inscription automatique ne la défait pas.
                    cfg.classement = Privacy { participe: false, desinscrit: true, ..Privacy::default() };
                    cfg.save();
                    self.top = None;
                    self.confirm_delete = false;
                }
                Msg::Deleted(Err(e)) => self.error = Some(e),
            }
        }
        // Tout élève connecté à sa messagerie est inscrit d'office, sans écran ni code à saisir.
        if self.compte.is_none()
            && !self.busy
            && !cfg.classement_url.is_empty()
            && !cfg.mail_user.is_empty()
            && !cfg.classement.desinscrit
            && self.auto_essai.is_none_or(|t| t.elapsed().as_secs() >= 300)
            && let Some(pwd) = crate::config::load_mail_password()
        {
            self.auto_essai = Some(Instant::now());
            self.busy = true;
            let (url, host, user) = (cfg.classement_url.clone(), cfg.mail_host.clone(), cfg.mail_user.clone());
            self.spawn(ctx, async move { Msg::Auto(api::inscrire_auto(&url, &host, &user, &pwd).await) });
        }
        if self.compte.is_some() && !cfg.classement_url.is_empty() {
            let due = cfg.classement.participe && self.last_push.is_none_or(|t| t.elapsed().as_secs() >= PUSH_EVERY);
            if self.dirty || due {
                self.push(ctx, cfg, chrono);
            }
            self.presence(ctx, cfg, chrono);
            self.releve_rangs(ctx, cfg);
        }
        self.sync_arriere_plan(cfg);
    }

    /// Android : tient à jour `bg-classement.json` (accès du contrôle appli fermée) et (dé)programme ses réveils.
    /// Actif seulement avec un compte, un serveur et un profil public ; la permission de notifier est alors demandée.
    fn sync_arriere_plan(&mut self, cfg: &Config) {
        if !crate::notify::arriere_plan() {
            return;
        }
        let actif = self.compte.is_some() && cfg.classement.public() && !cfg.classement_url.trim().is_empty();
        let token = self.compte.as_ref().map(|c| c.token.as_str()).unwrap_or("");
        let contenu = depasse::config_arriere_plan(cfg.classement_url.trim(), token, actif);
        if self.bg_ecrit.as_deref() != Some(contenu.as_str()) {
            cydera_core::files::write_atomic(depasse::FICHIER_ARRIERE_PLAN, &contenu);
            crate::notify::planifier(actif);
            if actif {
                crate::notify::demander_permission();
            }
            self.bg_ecrit = Some(contenu);
        }
    }

    /// Toutes les 10 min, relit le rang sur les 4 périodes (jour, semaine, mois, semestre) pour repérer un dépassement.
    /// Seulement si le profil est public : sinon on n'apparaît pas au classement et il n'y a rien à surveiller.
    fn releve_rangs(&mut self, ctx: &egui::Context, cfg: &Config) {
        let Some(c) = self.compte.clone() else { return };
        if !cfg.classement.public() || self.rangs_attendus > 0 || self.rangs_at.is_some_and(|t| t.elapsed().as_secs() < PRESENCE_EVERY) {
            return;
        }
        self.rangs_at = Some(Instant::now());
        // Le contrôle en arrière-plan d'Android écrit le même fichier : on repart de son dernier relevé.
        self.rangs = Rangs::load();
        self.rangs_attendus = Periode::ALL.len();
        let aujourdhui = now().date();
        for p in Periode::ALL {
            let (url, token) = (cfg.classement_url.clone(), c.token.clone());
            let fenetre = p.bornes(aujourdhui).0.to_string();
            self.spawn(ctx, async move { Msg::Rang(p, fenetre, api::top(&url, p, aujourdhui, Some(&token)).await) });
        }
    }

    /// Un message (phrase pré-enregistrée) et une notification système par personne qui vient de te dépasser.
    fn annonce_depasses(&mut self) {
        let mut vus: Vec<String> = Vec::new();
        for (_, v) in self.depasses.clone() {
            if vus.contains(&v.id) || vus.len() >= 2 {
                continue;
            }
            vus.push(v.id.clone());
            let periodes: Vec<Periode> = self.depasses.iter().filter(|(_, w)| w.id == v.id).map(|(p, _)| *p).collect();
            let seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(0);
            let (texte, i) = cydera_core::taunts::pick(seed, self.derniere_phrase, &v.name, &depasse::libelle(&periodes));
            self.derniere_phrase = Some(i);
            crate::notify::notifier("Cydera · classement", &texte);
            self.depasse_msg = Some(texte);
        }
        self.depasses.clear();
    }

    /// Signal « je révise » : matière abrégée tant que le chrono tourne et que le profil est public, sinon effacement.
    /// Envoyé au changement d'état (15 s d'écart minimum) puis toutes les 10 min.
    fn presence(&mut self, ctx: &egui::Context, cfg: &Config, chrono: &Chrono) {
        let Some(c) = self.compte.clone() else { return };
        if self.presence_busy {
            return;
        }
        let want = (cfg.classement.public() && chrono.running())
            .then(|| chrono.subject.as_deref().map(abbrev_subject))
            .flatten()
            .filter(|s| !s.is_empty());
        let due = match &self.presence_sent {
            None => want.is_some(),
            Some((sent, at)) => {
                let age = at.elapsed().as_secs();
                (*sent != want && age >= PRESENCE_MIN_GAP) || (want.is_some() && age >= PRESENCE_EVERY)
            }
        };
        if due {
            self.presence_busy = true;
            self.presence_sent = Some((want.clone(), Instant::now()));
            let url = cfg.classement_url.clone();
            self.spawn(ctx, async move { Msg::Presence(api::push_presence(&url, &c.token, want.as_deref()).await) });
        }
    }

    /// Liste de ceux qui révisent, relue à l'ouverture de l'écran puis toutes les 10 min.
    fn load_live(&mut self, ctx: &egui::Context, cfg: &Config) {
        if self.live_pending || self.live_at.is_some_and(|t| t.elapsed().as_secs() < PRESENCE_EVERY) {
            return;
        }
        self.live_pending = true;
        let url = cfg.classement_url.clone();
        self.spawn(ctx, async move { Msg::Live(api::live(&url).await) });
    }

    /// Encadré « En ce moment » : pastille verte, nom et matière abrégée.
    fn encadre_live(&self, ui: &mut egui::Ui) {
        theme::card(ui, Margin::symmetric(12, 9), |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(format!("EN TRAIN DE RÉVISER ({})", self.live.len())).font(bold(11.5)).color(theme::DIM()));
            if self.live.is_empty() {
                let txt = if self.live_at.is_none() { "Chargement…" } else { "Personne ne révise pour l'instant." };
                ui.label(RichText::new(txt).color(theme::MUTED()));
            }
            let moi = self.compte.as_ref().map(|c| c.id.as_str());
            for p in &self.live {
                ui.horizontal(|ui| {
                    let (r, _) = ui.allocate_exact_size(egui::vec2(10.0, 16.0), egui::Sense::hover());
                    ui.painter().circle_filled(r.center(), 4.0, theme::OK());
                    ui.label(RichText::new(&p.name).font(if moi == Some(p.id.as_str()) { bold(14.0) } else { regular(14.0) }));
                    ui.label(RichText::new(format!("· {} · en cours", p.subject)).font(theme::mono(12.0)).color(theme::MUTED()));
                });
            }
        });
        ui.add_space(8.0);
    }

    fn connecte(&mut self, c: Compte, cfg: &mut Config) {
        c.save();
        self.compte = Some(c);
        self.error = None;
        cfg.save();
    }

    pub fn window(&mut self, ctx: &egui::Context, cfg: &mut Config, _chrono: &Chrono) {
        if !self.show {
            return;
        }
        let mut open = true;
        let win = egui::Window::new(RichText::new("Classement").font(bold(18.0)))
            .collapsible(false)
            .default_size([520.0_f32.min(ctx.content_rect().width() - 24.0), 620.0_f32.min(ctx.content_rect().height() - 48.0)]);
        let mut contenu = |ui: &mut egui::Ui| {
            if cfg.classement_url.trim().is_empty() {
                ui.add(
                    egui::Label::new(
                        RichText::new("Le serveur du classement n'est pas configuré (champ `classement_url` de config.json).")
                            .color(theme::MUTED()),
                    )
                    .wrap(),
                );
                return;
            }
            if let Some(e) = self.error.clone() {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(e).color(theme::WARN()));
                    if ui.button("OK").clicked() {
                        self.error = None;
                    }
                });
            }
            if let Some(m) = self.depasse_msg.clone() {
                theme::card_tint(ui, theme::NOW(), Margin::symmetric(12, 9), |ui| {
                    ui.set_width(ui.available_width());
                    ui.add(egui::Label::new(RichText::new(m).font(bold(14.0))).wrap());
                    if ui.button("OK").clicked() {
                        self.depasse_msg = None;
                    }
                });
                ui.add_space(8.0);
            }
            if self.compte.is_none() {
                self.connexion(ui, ctx, cfg);
                return;
            }
            match self.vue.clone() {
                Vue::Top => self.vue_top(ui, ctx, cfg),
                Vue::Profil(id) => self.vue_profil(ui, ctx, cfg, &id),
            }
        };
        // Page mobile : `page::show` fournit déjà le défilement. Fenêtre PC : il faut le mettre ici.
        let pc = !crate::ui::page::is_page(ctx);
        crate::ui::page::show(ctx, egui::Id::new("classement"), "Classement", win, Some(&mut open), true, |ui| {
            if pc {
                egui::ScrollArea::vertical().id_salt("classement_scroll").auto_shrink([false, true]).show(ui, |ui| contenu(ui));
            } else {
                contenu(ui);
            }
        });
        self.show = open;
    }

    /// Pas de saisie : l'inscription se fait toute seule avec la messagerie (voir `poll`). Cet écran n'affiche que l'état.
    fn connexion(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, cfg: &mut Config) {
        ui.label(RichText::new("Classement").font(bold(20.0)));
        ui.add_space(6.0);
        let h = if crate::ui::page::is_page(ctx) { 46.0 } else { 30.0 };
        let muted = |t: &str| egui::Label::new(RichText::new(t).color(theme::MUTED())).wrap();
        if cfg.classement.desinscrit {
            ui.add(muted("Tu as supprimé ton inscription : tu n'apparais plus dans le classement."));
            ui.add_space(8.0);
            if ui.add(egui::Button::new("Me réinscrire").min_size(egui::vec2(160.0, h))).clicked() {
                cfg.classement = Privacy::default();
                cfg.save();
                self.auto_essai = None;
            }
        } else if cfg.mail_user.is_empty() || crate::config::load_mail_password().is_none() {
            ui.add(muted("Connecte-toi d'abord à ta messagerie (écran Mails) : ton inscription au classement se fera alors toute seule."));
        } else {
            ui.add(muted(
                "Inscription en cours avec ta messagerie CYU… Seul ton total de la semaine est visible par défaut ; \
                 tu choisis le reste dans les réglages et tu peux tout supprimer à tout moment.",
            ));
            ui.add_space(8.0);
            if self.busy {
                ui.spinner();
            } else if ui.add(egui::Button::new("Réessayer").min_size(egui::vec2(160.0, h))).clicked() {
                self.error = None;
                self.auto_essai = None;
            }
        }
    }

    fn vue_top(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, cfg: &mut Config) {
        if self.top.is_none() && !self.top_pending && self.error.is_none() {
            self.load_top(ctx, cfg);
        }
        let page = crate::ui::page::is_page(ctx);
        let h = if page { 44.0 } else { 28.0 };
        ui.horizontal(|ui| {
            for p in Periode::ALL {
                if ui.add(egui::Button::new(p.label()).selected(self.periode == p).min_size(egui::vec2(0.0, h))).clicked()
                    && self.periode != p
                {
                    self.periode = p;
                    self.ancre = now().date();
                    self.top = None;
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add(egui::Button::new("Réglages").min_size(egui::vec2(0.0, h))).clicked() {
                    self.ouvrir_reglages = true;
                }
            });
        });
        ui.horizontal(|ui| {
            let mut changed = false;
            let (a, b) = self.periode.bornes(self.ancre);
            let (courant_a, _) = self.periode.bornes(now().date());
            if ui.add(egui::Button::new("‹").min_size(egui::vec2(h, h))).clicked() {
                self.ancre = self.periode.decale(self.ancre, -1);
                changed = true;
            }
            let titre = match self.periode {
                Periode::Jour => date_longue(a),
                Periode::Semaine => format!("Semaine du {}", date_longue(a)),
                Periode::Mois => format!("{} {}", crate::ui::capitalize(crate::ui::mois(a)), a.year()),
                Periode::Semestre => format!("{} → {}", date_longue(a), date_longue(b)),
            };
            ui.add(egui::Label::new(RichText::new(titre).font(bold(15.0))).truncate());
            if ui.add_enabled(a < courant_a, egui::Button::new("›").min_size(egui::vec2(h, h))).clicked() {
                self.ancre = self.periode.decale(self.ancre, 1);
                changed = true;
            }
            if changed {
                self.top = None;
            }
        });
        ui.add_space(6.0);
        if !cfg.classement.participe {
            theme::card(ui, Margin::symmetric(12, 10), |ui| {
                ui.set_width(ui.available_width());
                ui.add(egui::Label::new(RichText::new("Ton profil est privé : tu vois le classement mais tu n'y figures pas. Affiche ton profil public dans les réglages pour y apparaître.").color(theme::MUTED())).wrap());
            });
            ui.add_space(8.0);
        }
        self.load_live(ctx, cfg);
        self.encadre_live(ui);
        let Some(top) = self.top.clone() else {
            ui.spinner();
            return;
        };
        if top.entries.is_empty() {
            ui.label(RichText::new("Personne dans le classement sur cette période.").color(theme::MUTED()));
        }
        let moi = self.compte.as_ref().map(|c| c.id.clone());
        for (i, e) in top.entries.iter().enumerate() {
            let mine = moi.as_deref() == Some(e.id.as_str());
            let stroke = if mine { egui::Stroke::new(1.5, theme::ACCENT()) } else { egui::Stroke::new(1.0, theme::LINE()) };
            let r = theme::card_ex(ui, theme::CARD(), stroke, 10, Margin::symmetric(12, 9), |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    let col = match i {
                        0 => theme::EXAM(),
                        _ => theme::MUTED(),
                    };
                    ui.add_sized(
                        [34.0, 24.0],
                        egui::Label::new(RichText::new(format!("{}", i + 1)).font(theme::mono_bold(16.0)).color(col)),
                    );
                    self.pastille(ui, ctx, e.github.as_deref(), &e.name, 44.0);
                    ui.add(egui::Label::new(RichText::new(&e.name).font(bold(15.0))).truncate());
                    if e.verified {
                        ui.label(RichText::new("vérifié").font(regular(11.0)).color(theme::OK()));
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(RichText::new(fmt_short(e.secs)).font(theme::mono_bold(15.0)));
                    });
                });
            });
            let resp = ui
                .interact(r.response.rect, ui.id().with(("cl_row", &e.id)), egui::Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            ui.add_space(3.0);
            if resp.clicked() {
                self.profil = None;
                self.profil_sem = None;
                self.vue = Vue::Profil(e.id.clone());
            }
        }
        ui.add_space(8.0);
        if ui.add(egui::Button::new("Actualiser").min_size(egui::vec2(0.0, h))).clicked() {
            self.top = None;
        }
    }

    fn vue_profil(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, cfg: &Config, id: &str) {
        let page = crate::ui::page::is_page(ctx);
        if ui.add(egui::Button::new("‹ Classement").min_size(egui::vec2(0.0, if page { 44.0 } else { 26.0 }))).clicked() {
            self.vue = Vue::Top;
            return;
        }
        let charge = matches!(&self.profil, Some((i, _)) if i == id);
        if !charge {
            if !self.busy {
                self.busy = true;
                let (url, id) = (cfg.classement_url.clone(), id.to_string());
                self.spawn(ctx, async move { Msg::Profil(id.clone(), api::profil(&url, &id).await) });
            }
            ui.spinner();
            return;
        }
        match self.profil.clone().map(|(_, r)| r) {
            Some(Err(e)) => {
                ui.label(RichText::new(e).color(theme::WARN()));
            }
            Some(Ok(p)) if p.private => {
                ui.add_space(10.0);
                ui.label(RichText::new("Ce profil est privé.").font(regular(16.0)).color(theme::MUTED()));
            }
            Some(Ok(p)) => {
                ui.horizontal(|ui| self.pastille(ui, ctx, p.github.as_deref(), &p.name, 96.0));
                profil_contenu(ui, &p, &mut self.profil_sem)
            }
            None => {}
        }
    }

    /// Réglages du classement (participation, visibilité, envoi, compte), affichés dans « Paramètres ».
    pub fn reglages_ui(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, cfg: &mut Config, chrono: &Chrono) {
        let page = crate::ui::page::is_page(ctx);
        if cfg.classement_url.trim().is_empty() {
            ui.label(RichText::new("Serveur du classement non configuré (champ `classement_url` de config.json).").color(theme::MUTED()));
            return;
        }
        if self.compte.is_none() {
            ui.add(
                egui::Label::new(
                    RichText::new("Pas encore inscrit : l'inscription se fait toute seule avec ta messagerie dès qu'elle est connectée.")
                        .color(theme::MUTED()),
                )
                .wrap(),
            );
            return;
        }
        ui.add_space(4.0);
        if page {
            ui.spacing_mut().interact_size.y = 40.0;
        }
        let before = cfg.classement.clone();
        let p = &mut cfg.classement;
        theme::section(ui, "CONFIDENTIALITÉ", theme::VELVET_PINK());
        let mut public = p.public();
        theme::reglage(ui, &mut public, "Afficher mon profil dans le classement public", None, theme::VELVET_PINK());
        // Réglage unique : on normalise aussi les anciens réglages détaillés (migration).
        if public != p.public() || !p.coherent() {
            p.set_public(public);
        }
        ui.add_enabled_ui(p.public(), |ui| {
            ui.add_space(8.0);
            theme::section(ui, "NOM AFFICHÉ", theme::VELVET_PINK());
            let mut i = match p.nom {
                NomAffiche::Complet => 0,
                NomAffiche::Initiale => 1,
                NomAffiche::Pseudo => 2,
            };
            theme::segments(ui, &mut i, &["Prénom Nom", "Prénom + initiale", "Pseudo"], theme::VELVET_PINK());
            p.nom = [NomAffiche::Complet, NomAffiche::Initiale, NomAffiche::Pseudo][i];
            ui.add_space(4.0);
            if p.nom == NomAffiche::Pseudo {
                ui.add(egui::TextEdit::singleline(&mut p.pseudo).hint_text("Pseudo").char_limit(24).desired_width(220.0));
            }
            ui.add_space(8.0);
            theme::section(ui, "PHOTO DE PROFIL", theme::VELVET_PINK());
            ui.horizontal(|ui| {
                // Pas de téléchargement à chaque lettre : l'aperçu attend que la saisie soit quittée.
                let champ = ui.id().with("github_champ");
                let ok = api::valid_github(&p.github).filter(|_| !ui.memory(|m| m.has_focus(champ)));
                let nom = if p.pseudo.is_empty() { "?" } else { p.pseudo.as_str() };
                self.pastille(ui, ctx, ok.as_deref(), nom, 56.0);
                ui.add(egui::TextEdit::singleline(&mut p.github).id(champ).hint_text("Ton nom GitHub").char_limit(60).desired_width(200.0));
            });
            ui.add(
                egui::Label::new(
                    RichText::new(if p.github.trim().is_empty() {
                        "Entre ton nom d'utilisateur GitHub : ta photo GitHub s'affiche à côté de ton nom. Instagram n'est pas pris en charge : il ne publie pas les photos de profil."
                    } else if api::valid_github(&p.github).is_none() {
                        "Nom GitHub invalide (lettres, chiffres et tirets)."
                    } else {
                        "Le nom GitHub est public : n'importe qui peut voir ta photo associée à ce nom."
                    })
                    .font(regular(12.5))
                    .color(theme::MUTED()),
                )
                .wrap(),
            );
        });
        ui.add_space(6.0);
        ui.add(egui::Label::new(RichText::new("Public : ton nom et ton temps de révision figurent au classement. Privé : tu disparais du classement et le serveur efface tes données à l'envoi suivant. Les matières, les horaires et les notes ne sont jamais envoyés.").font(regular(12.5)).color(theme::MUTED())).wrap());
        if *p != before {
            cfg.save();
            self.dirty = true;
            self.top = None;
        }
        ui.add_space(8.0);
        match &self.push_state {
            Some(Ok(())) => ui.label(RichText::new("Dernier envoi : OK").font(theme::mono(11.5)).color(theme::OK())),
            Some(Err(e)) => ui.label(RichText::new(format!("Dernier envoi : {e}")).font(theme::mono(11.5)).color(theme::WARN())),
            None => ui.label(RichText::new("Aucun envoi").font(theme::mono(11.5)).color(theme::DIM())),
        };
        if theme::bouton(ui, "Envoyer maintenant", theme::Role::Primary, theme::VELVET_PINK(), page) {
            self.push(ctx, cfg, chrono);
        }
        ui.add_space(14.0);
        ui.separator();
        theme::section(ui, "COMPTE", theme::VELVET_PINK());
        if let Some(c) = &self.compte {
            let v = if c.verified { "adresse vérifiée" } else { "adresse non vérifiée" };
            ui.label(RichText::new(format!("{} · {v}", c.email)).color(theme::MUTED()));
        }
        if self.confirm_delete {
            ui.add(egui::Label::new(RichText::new("Supprimer ton compte et toutes tes données du serveur ?").color(theme::WARN())).wrap());
            ui.horizontal(|ui| {
                if theme::bouton(ui, "Supprimer", theme::Role::Destructive, theme::NOW(), page)
                    && let Some(c) = self.compte.clone()
                {
                    let url = cfg.classement_url.clone();
                    self.spawn(ctx, async move { Msg::Deleted(api::delete_account(&url, &c.token).await) });
                }
                if theme::bouton(ui, "Annuler", theme::Role::Normal, theme::VELVET_PINK(), page) {
                    self.confirm_delete = false;
                }
            });
        } else if theme::bouton(ui, "Supprimer mon compte et mes données", theme::Role::Destructive, theme::NOW(), page) {
            self.confirm_delete = true;
        }
    }
}

/// Barre horizontale « libellé · valeur ».
fn profil_contenu(ui: &mut egui::Ui, p: &Profil, week: &mut Option<NaiveDate>) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(&p.name).font(bold(24.0)));
        if p.verified {
            ui.label(RichText::new("vérifié").font(regular(12.0)).color(theme::OK()));
        }
    });
    if let Some(g) = p.github.as_deref().and_then(api::valid_github) {
        let url = format!("https://github.com/{g}");
        ui.add(egui::Hyperlink::from_label_and_url(
            RichText::new(format!("GitHub · {g} ↗")).font(regular(14.0)).color(theme::ACCENT()).underline(),
            url.clone(),
        ))
        .on_hover_text(url);
    }
    crate::ui::stats::profile(ui, p, week);
    if p.days.is_none() && p.subjects.is_none() && p.hours.is_none() && p.streak.is_none() {
        ui.add_space(10.0);
        ui.label(RichText::new("Cet élève ne partage aucun détail.").color(theme::MUTED()));
    }
}
