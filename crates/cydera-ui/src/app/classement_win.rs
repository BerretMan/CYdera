//! Écran « Classement » : classement hebdomadaire des élèves, profils et réglages de confidentialité.
//!
//! Tout est opt-in. Ce que l'élève masque n'est jamais calculé ni envoyé (`leaderboard::build`).
//! Les envois partent de `tick` (toutes les 10 min) et à chaque changement de réglage.
use super::*;
use crate::config::Config;
use crate::study::fmt_short;
use cydera_core::classement::{self as api, Compte, Profil, Top};
use cydera_core::leaderboard::{self, NomAffiche, Privacy};
use std::collections::BTreeMap;

const PUSH_EVERY: u64 = 600;

enum Msg {
    /// Inscription automatique avec la messagerie.
    Auto(Result<Compte, String>),
    /// Nom et prénom lus dans la messagerie (`None` : on s'en remet à l'adresse), puis démarrage de l'inscription.
    Ident(Option<(String, String)>),
    Start(Result<api::Start, String>),
    Verify(Result<Compte, String>),
    Top(Result<Top, String>),
    Profil(String, Result<Profil, String>),
    Pushed(Result<(), String>),
    Deleted(Result<(), String>),
}

#[derive(Clone, PartialEq)]
enum Vue {
    Top,
    Profil(String),
    Reglages,
}

pub struct Classement {
    pub show: bool,
    rt: tokio::runtime::Handle,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    compte: Option<Compte>,
    vue: Vue,
    // connexion
    email: String,
    /// Prénom et nom complets trouvés dans la messagerie pendant l'inscription en cours.
    ident: (String, String),
    code: String,
    code_envoye: bool,
    busy: bool,
    error: Option<String>,
    /// Dernière tentative d'inscription automatique (une toutes les 5 min au plus).
    auto_essai: Option<Instant>,
    // classement
    semaine: NaiveDate,
    top: Option<Top>,
    top_pending: bool,
    profil: Option<(String, Result<Profil, String>)>,
    // envoi
    dirty: bool,
    last_push: Option<Instant>,
    push_state: Option<Result<(), String>>,
    confirm_delete: bool,
}

impl Classement {
    pub fn new(rt: tokio::runtime::Handle) -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            show: false,
            rt,
            tx,
            rx,
            compte: Compte::load(),
            vue: Vue::Top,
            email: String::new(),
            ident: Default::default(),
            code: String::new(),
            code_envoye: false,
            busy: false,
            error: None,
            auto_essai: None,
            semaine: crate::stats::week_start(now().date()),
            top: None,
            top_pending: false,
            profil: None,
            dirty: false,
            last_push: None,
            push_state: None,
            confirm_delete: false,
        }
    }

    pub fn toggle(&mut self) {
        self.show = !self.show;
        if self.show {
            self.top = None;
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
        let (url, week) = (cfg.classement_url.clone(), self.semaine.format("%Y-%m-%d").to_string());
        self.spawn(ctx, async move { Msg::Top(api::top(&url, &week).await) });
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
                Msg::Ident(n) => {
                    self.ident = n.unwrap_or_default();
                    self.busy = true;
                    let (url, email, (p, n)) = (cfg.classement_url.clone(), self.email.trim().to_lowercase(), self.ident.clone());
                    self.spawn(ctx, async move { Msg::Start(api::start(&url, &email, &p, &n).await) });
                    continue;
                }
                Msg::Start(Ok(s)) => match (s.token, s.id) {
                    (Some(token), Some(id)) => self.connecte(
                        Compte {
                            email: self.email.trim().to_lowercase(),
                            prenom: self.ident.0.clone(),
                            nom: self.ident.1.clone(),
                            id,
                            token,
                            verified: s.verified,
                        },
                        cfg,
                    ),
                    _ => self.code_envoye = s.verification,
                },
                Msg::Start(Err(e)) | Msg::Verify(Err(e)) => self.error = Some(e),
                Msg::Verify(Ok(c)) => self.connecte(c, cfg),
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
                Msg::Pushed(r) => self.push_state = Some(r),
                Msg::Deleted(Ok(())) => {
                    Compte::forget();
                    self.compte = None;
                    cfg.classement = Privacy::default();
                    cfg.save();
                    self.top = None;
                    self.code_envoye = false;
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
        }
    }

    fn connecte(&mut self, c: Compte, cfg: &mut Config) {
        c.save();
        self.compte = Some(c);
        self.error = None;
        self.code.clear();
        self.code_envoye = false;
        cfg.save();
    }

    pub fn window(&mut self, ctx: &egui::Context, cfg: &mut Config, chrono: &Chrono) {
        if !self.show {
            return;
        }
        if self.email.is_empty() {
            self.email = if cfg.mail_user.contains('@') { cfg.mail_user.clone() } else { format!("{}@etu.cyu.fr", cfg.mail_user) };
        }
        let mut open = true;
        let win = egui::Window::new(RichText::new("Classement").font(bold(18.0)))
            .collapsible(false)
            .default_size([520.0_f32.min(ctx.content_rect().width() - 24.0), 620.0_f32.min(ctx.content_rect().height() - 48.0)]);
        crate::ui::page::show(ctx, egui::Id::new("classement"), "Classement", win, Some(&mut open), true, |ui| {
            if cfg.classement_url.trim().is_empty() {
                ui.add(
                    egui::Label::new(
                        RichText::new("Le serveur du classement n'est pas configuré (champ `classement_url` de config.json).")
                            .color(theme::MUTED),
                    )
                    .wrap(),
                );
                return;
            }
            if let Some(e) = self.error.clone() {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(e).color(theme::WARN));
                    if ui.button("OK").clicked() {
                        self.error = None;
                    }
                });
            }
            if self.compte.is_none() {
                self.connexion(ui, ctx, cfg);
                return;
            }
            match self.vue.clone() {
                Vue::Top => self.vue_top(ui, ctx, cfg),
                Vue::Profil(id) => self.vue_profil(ui, ctx, cfg, &id),
                Vue::Reglages => self.vue_reglages(ui, ctx, cfg, chrono),
            }
        });
        self.show = open;
    }

    fn connexion(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, cfg: &Config) {
        ui.label(RichText::new("Rejoindre le classement").font(bold(20.0)));
        ui.add_space(6.0);
        ui.add(
            egui::Label::new(
                RichText::new(
                    "Compare ton temps de révision avec les autres élèves. L'inscription est automatique avec ta messagerie ; si elle échoue, \
                     saisis ton adresse. Seul ton total de la semaine est visible par défaut : tu choisis le reste (matières, horaires, série) dans les réglages \
                     et tu peux tout supprimer à tout moment. \
                     Ton nom et prénom viennent de ta messagerie CYU ; le serveur n'en garde qu'une empreinte.",
                )
                .color(theme::MUTED),
            )
            .wrap(),
        );
        ui.add_space(10.0);
        ui.label(RichText::new("ADRESSE CYU").font(bold(11.5)).color(theme::DIM));
        ui.add_enabled(
            !self.code_envoye,
            egui::TextEdit::singleline(&mut self.email).hint_text("ton adresse @etu.cyu.fr").desired_width(f32::INFINITY),
        );
        ui.add_space(6.0);
        let page = crate::ui::page::is_page(ctx);
        let h = if page { 46.0 } else { 30.0 };
        if self.code_envoye {
            ui.add(
                egui::Label::new(
                    RichText::new(
                        "Un code à 6 chiffres vient d'être envoyé à cette adresse : lis-le dans l'écran Mails (pense au dossier Spam).",
                    )
                    .color(theme::MUTED),
                )
                .wrap(),
            );
            ui.add(egui::TextEdit::singleline(&mut self.code).hint_text("Code").desired_width(160.0));
            ui.horizontal(|ui| {
                let b = egui::Button::new("Valider").min_size(egui::vec2(120.0, h));
                if ui.add_enabled(!self.busy && self.code.trim().len() == 6, b).clicked() {
                    self.busy = true;
                    let (url, email, code) = (cfg.classement_url.clone(), self.email.trim().to_lowercase(), self.code.trim().to_string());
                    let (p, n) = self.ident.clone();
                    self.spawn(ctx, async move { Msg::Verify(api::verify(&url, &email, &p, &n, &code).await) });
                }
                if ui.add(egui::Button::new("Changer d'adresse").min_size(egui::vec2(0.0, h))).clicked() {
                    self.code_envoye = false;
                }
            });
        } else {
            let b = egui::Button::new("Continuer").min_size(egui::vec2(160.0, h));
            if ui.add_enabled(!self.busy && self.email.contains('@'), b).clicked() {
                self.busy = true;
                self.error = None;
                // Le nom complet vient du profil de la messagerie : l'adresse (`e-lserrano@…`) ne le donne pas toujours.
                let (host, user) = (cfg.mail_host.clone(), cfg.mail_user.clone());
                let pwd = crate::config::load_mail_password();
                self.spawn(ctx, async move {
                    let n = match pwd {
                        Some(p) if !user.is_empty() => {
                            cydera_core::mail::identite(&host, &user, &p).await.ok().flatten().map(|i| (i.prenom, i.nom))
                        }
                        _ => None,
                    };
                    Msg::Ident(n)
                });
            }
        }
        if self.busy {
            ui.spinner();
        }
    }

    fn vue_top(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, cfg: &mut Config) {
        if self.top.is_none() && !self.top_pending && self.error.is_none() {
            self.load_top(ctx, cfg);
        }
        let page = crate::ui::page::is_page(ctx);
        let h = if page { 44.0 } else { 28.0 };
        ui.horizontal(|ui| {
            let mut changed = false;
            if ui.add(egui::Button::new("‹").min_size(egui::vec2(h, h))).clicked() {
                self.semaine -= Duration::days(7);
                changed = true;
            }
            let courante = crate::stats::week_start(now().date());
            ui.label(RichText::new(format!("Semaine du {}", date_longue(self.semaine))).font(bold(15.0)));
            if ui.add_enabled(self.semaine < courante, egui::Button::new("›").min_size(egui::vec2(h, h))).clicked() {
                self.semaine += Duration::days(7);
                changed = true;
            }
            if changed {
                self.top = None;
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add(egui::Button::new("Réglages").min_size(egui::vec2(0.0, h))).clicked() {
                    self.vue = Vue::Reglages;
                }
            });
        });
        ui.add_space(6.0);
        if !cfg.classement.participe {
            theme::card(ui, Margin::symmetric(12, 10), |ui| {
                ui.set_width(ui.available_width());
                ui.add(egui::Label::new(RichText::new("Tu ne participes pas encore : tu vois le classement mais tu n'y figures pas. Active ta participation dans les réglages.").color(theme::MUTED)).wrap());
            });
            ui.add_space(8.0);
        }
        let Some(top) = self.top.clone() else {
            ui.spinner();
            return;
        };
        if top.entries.is_empty() {
            ui.label(RichText::new("Personne dans le classement cette semaine.").color(theme::MUTED));
        }
        let moi = self.compte.as_ref().map(|c| c.id.clone());
        for (i, e) in top.entries.iter().enumerate() {
            let mine = moi.as_deref() == Some(e.id.as_str());
            let stroke = if mine { egui::Stroke::new(1.5, theme::ACCENT) } else { egui::Stroke::new(1.0, theme::LINE) };
            let r = theme::card_ex(ui, theme::CARD, stroke, 10, Margin::symmetric(12, 9), |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    let col = match i {
                        0 => theme::EXAM,
                        _ => theme::MUTED,
                    };
                    ui.add_sized(
                        [34.0, 24.0],
                        egui::Label::new(RichText::new(format!("{}", i + 1)).font(theme::mono_bold(16.0)).color(col)),
                    );
                    ui.add(egui::Label::new(RichText::new(&e.name).font(bold(15.0))).truncate());
                    if e.verified {
                        ui.label(RichText::new("vérifié").font(regular(11.0)).color(theme::OK));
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
                ui.label(RichText::new(e).color(theme::WARN));
            }
            Some(Ok(p)) if p.private => {
                ui.add_space(10.0);
                ui.label(RichText::new("Ce profil est privé.").font(regular(16.0)).color(theme::MUTED));
            }
            Some(Ok(p)) => profil_contenu(ui, &p),
            None => {}
        }
    }

    fn vue_reglages(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, cfg: &mut Config, chrono: &Chrono) {
        let page = crate::ui::page::is_page(ctx);
        let h = if page { 44.0 } else { 26.0 };
        if ui.add(egui::Button::new("‹ Classement").min_size(egui::vec2(0.0, h))).clicked() {
            self.vue = Vue::Top;
            return;
        }
        ui.add_space(4.0);
        if page {
            ui.spacing_mut().interact_size.y = 40.0;
        }
        let before = cfg.classement.clone();
        let p = &mut cfg.classement;
        ui.label(RichText::new("PARTICIPATION").font(bold(11.5)).color(theme::DIM));
        ui.checkbox(&mut p.participe, "Participer au classement");
        ui.add_enabled_ui(p.participe, |ui| {
            ui.checkbox(&mut p.profil_public, "Profil public (sinon tu n'apparais pas et ton profil est fermé)");
            ui.add_space(8.0);
            ui.label(RichText::new("NOM AFFICHÉ").font(bold(11.5)).color(theme::DIM));
            ui.radio_value(&mut p.nom, NomAffiche::Complet, "Prénom Nom");
            ui.radio_value(&mut p.nom, NomAffiche::Initiale, "Prénom + initiale");
            ui.radio_value(&mut p.nom, NomAffiche::Pseudo, "Pseudo");
            if p.nom == NomAffiche::Pseudo {
                ui.add(egui::TextEdit::singleline(&mut p.pseudo).hint_text("Pseudo").char_limit(24).desired_width(220.0));
            }
            ui.add_space(8.0);
            ui.label(RichText::new("CE QUI EST VISIBLE").font(bold(11.5)).color(theme::DIM));
            ui.checkbox(&mut p.total, "Temps total (nécessaire pour figurer au classement)");
            ui.checkbox(&mut p.matieres, "Matières révisées");
            ui.checkbox(&mut p.horaires, "Horaires (quand je révise)");
            ui.checkbox(&mut p.serie, "Série de jours consécutifs");
            ui.add_space(8.0);
            ui.label(RichText::new("COMPTAGE").font(bold(11.5)).color(theme::DIM));
            ui.checkbox(&mut p.compter_manuel, "Compter les minutes ajoutées à la main");
        });
        ui.add_space(6.0);
        ui.add(egui::Label::new(RichText::new("Ce que tu masques n'est jamais envoyé. Les notes de révision ne le sont jamais. Rendre un aspect privé l'efface du serveur à l'envoi suivant.").font(regular(12.5)).color(theme::MUTED)).wrap());
        if *p != before {
            cfg.save();
            self.dirty = true;
            self.top = None;
        }
        ui.add_space(8.0);
        match &self.push_state {
            Some(Ok(())) => ui.label(RichText::new("Dernier envoi : OK").font(theme::mono(11.5)).color(theme::OK)),
            Some(Err(e)) => ui.label(RichText::new(format!("Dernier envoi : {e}")).font(theme::mono(11.5)).color(theme::WARN)),
            None => ui.label(RichText::new("Aucun envoi").font(theme::mono(11.5)).color(theme::DIM)),
        };
        if ui.add(egui::Button::new("Envoyer maintenant").min_size(egui::vec2(0.0, h))).clicked() {
            self.push(ctx, cfg, chrono);
        }
        ui.add_space(14.0);
        ui.separator();
        ui.label(RichText::new("COMPTE").font(bold(11.5)).color(theme::DIM));
        if let Some(c) = &self.compte {
            let v = if c.verified { "adresse vérifiée" } else { "adresse non vérifiée" };
            ui.label(RichText::new(format!("{} · {v}", c.email)).color(theme::MUTED));
        }
        if self.confirm_delete {
            ui.add(egui::Label::new(RichText::new("Supprimer ton compte et toutes tes données du serveur ?").color(theme::WARN)).wrap());
            ui.horizontal(|ui| {
                if ui.add(egui::Button::new("Supprimer").min_size(egui::vec2(0.0, h))).clicked()
                    && let Some(c) = self.compte.clone()
                {
                    let url = cfg.classement_url.clone();
                    self.spawn(ctx, async move { Msg::Deleted(api::delete_account(&url, &c.token).await) });
                }
                if ui.add(egui::Button::new("Annuler").min_size(egui::vec2(0.0, h))).clicked() {
                    self.confirm_delete = false;
                }
            });
        } else if ui.add(egui::Button::new("Supprimer mon compte et mes données").min_size(egui::vec2(0.0, h))).clicked() {
            self.confirm_delete = true;
        }
    }
}

/// Barre horizontale « libellé · valeur ».
fn barre(ui: &mut egui::Ui, label: &str, secs: i64, max: i64) {
    ui.horizontal(|ui| {
        ui.add_sized([110.0, 18.0], egui::Label::new(RichText::new(label).font(regular(13.0)).color(theme::MUTED)).truncate());
        let w = (ui.available_width() - 70.0).max(40.0);
        let (r, _) = ui.allocate_exact_size(egui::vec2(w, 12.0), egui::Sense::hover());
        ui.painter().rect_filled(r, egui::CornerRadius::same(3), theme::CARD);
        let f = if max > 0 { (secs as f32 / max as f32).clamp(0.0, 1.0) } else { 0.0 };
        let mut fill = r;
        fill.set_width(w * f);
        ui.painter().rect_filled(fill, egui::CornerRadius::same(3), theme::ACCENT);
        ui.label(RichText::new(fmt_short(secs)).font(theme::mono(12.0)));
    });
}

fn profil_contenu(ui: &mut egui::Ui, p: &Profil) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(&p.name).font(bold(24.0)));
        if p.verified {
            ui.label(RichText::new("vérifié").font(regular(12.0)).color(theme::OK));
        }
    });
    if let Some(s) = p.streak {
        ui.label(RichText::new(format!("Série : {s} jour{}", if s > 1 { "s" } else { "" })).color(theme::EXAM));
    }
    let parse = |d: &str| NaiveDate::parse_from_str(d, "%Y-%m-%d").ok();
    if let Some(days) = &p.days {
        ui.add_space(10.0);
        ui.label(RichText::new("PAR SEMAINE").font(bold(11.5)).color(theme::DIM));
        let mut weeks: BTreeMap<NaiveDate, i64> = BTreeMap::new();
        for d in days {
            if let Some(date) = parse(&d.day) {
                *weeks.entry(crate::stats::week_start(date)).or_default() += d.secs;
            }
        }
        let max = weeks.values().copied().max().unwrap_or(0);
        for (w, s) in weeks.iter().rev() {
            barre(ui, &format!("{:02}/{:02}", w.day(), w.month()), *s, max);
        }
    }
    if let Some(subs) = &p.subjects {
        ui.add_space(10.0);
        ui.label(RichText::new("MATIÈRES (8 SEMAINES)").font(bold(11.5)).color(theme::DIM));
        let mut tot: BTreeMap<&str, i64> = BTreeMap::new();
        for d in subs {
            for (k, v) in &d.subjects {
                *tot.entry(k).or_default() += v;
            }
        }
        let mut v: Vec<_> = tot.into_iter().collect();
        v.sort_by(|a, b| b.1.cmp(&a.1));
        let max = v.first().map_or(0, |x| x.1);
        for (k, s) in v.into_iter().take(12) {
            barre(ui, k, s, max);
        }
    }
    if let Some(hours) = &p.hours {
        ui.add_space(10.0);
        ui.label(RichText::new("QUAND IL RÉVISE").font(bold(11.5)).color(theme::DIM));
        let mut by_hour = [0i64; 24];
        for d in hours {
            for (i, s) in d.hours.iter().enumerate().take(24) {
                by_hour[i] += s;
            }
        }
        let max = by_hour.iter().copied().max().unwrap_or(0);
        let w = ui.available_width();
        let (r, _) = ui.allocate_exact_size(egui::vec2(w, 70.0), egui::Sense::hover());
        let bw = w / 24.0;
        for (i, s) in by_hour.iter().enumerate() {
            let hgt = if max > 0 { 56.0 * *s as f32 / max as f32 } else { 0.0 };
            let x = r.left() + i as f32 * bw;
            let bar = egui::Rect::from_min_max(egui::pos2(x + 1.0, r.top() + 56.0 - hgt), egui::pos2(x + bw - 1.0, r.top() + 56.0));
            ui.painter().rect_filled(bar, egui::CornerRadius::same(2), theme::ACCENT);
            if i % 3 == 0 {
                ui.painter().text(
                    egui::pos2(x + bw / 2.0, r.top() + 58.0),
                    egui::Align2::CENTER_TOP,
                    format!("{i}h"),
                    theme::mono(10.0),
                    theme::DIM,
                );
            }
        }
    }
    if p.days.is_none() && p.subjects.is_none() && p.hours.is_none() && p.streak.is_none() {
        ui.add_space(10.0);
        ui.label(RichText::new("Cet élève ne partage aucun détail.").color(theme::MUTED));
    }
}
