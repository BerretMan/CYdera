//! Écran « Classement » : classement hebdomadaire des élèves, profils et réglages de confidentialité.
//!
//! Tout est opt-in. Ce que l'élève masque n'est jamais calculé ni envoyé (`leaderboard::build`).
//! Les envois partent de `tick` (toutes les 10 min) et à chaque changement de réglage.
use super::*;
use crate::config::Config;
use crate::study::fmt_short;
use cydera_core::classement::{self as api, Compte, Periode, Profil, Top};
use cydera_core::leaderboard::{self, NomAffiche, Privacy};
use std::collections::BTreeMap;

const PUSH_EVERY: u64 = 600;

enum Msg {
    /// Inscription automatique avec la messagerie.
    Auto(Result<Compte, String>),
    Top(Result<Top, String>),
    Profil(String, Result<Profil, String>),
    Pushed(Result<(), String>),
    Deleted(Result<(), String>),
}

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
        let (url, periode, ancre) = (cfg.classement_url.clone(), self.periode, self.ancre);
        self.spawn(ctx, async move { Msg::Top(api::top(&url, periode, ancre).await) });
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
                Msg::Pushed(r) => self.push_state = Some(r),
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
        }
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
            }
        });
        self.show = open;
    }

    /// Pas de saisie : l'inscription se fait toute seule avec la messagerie (voir `poll`). Cet écran n'affiche que l'état.
    fn connexion(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, cfg: &mut Config) {
        ui.label(RichText::new("Classement").font(bold(20.0)));
        ui.add_space(6.0);
        let h = if crate::ui::page::is_page(ctx) { 46.0 } else { 30.0 };
        let muted = |t: &str| egui::Label::new(RichText::new(t).color(theme::MUTED)).wrap();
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
                ui.add(egui::Label::new(RichText::new("Tu ne participes pas encore : tu vois le classement mais tu n'y figures pas. Active ta participation dans les réglages.").color(theme::MUTED)).wrap());
            });
            ui.add_space(8.0);
        }
        let Some(top) = self.top.clone() else {
            ui.spinner();
            return;
        };
        if top.entries.is_empty() {
            ui.label(RichText::new("Personne dans le classement sur cette période.").color(theme::MUTED));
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

    /// Réglages du classement (participation, visibilité, envoi, compte), affichés dans « Paramètres ».
    pub fn reglages_ui(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, cfg: &mut Config, chrono: &Chrono) {
        let page = crate::ui::page::is_page(ctx);
        if cfg.classement_url.trim().is_empty() {
            ui.label(RichText::new("Serveur du classement non configuré (champ `classement_url` de config.json).").color(theme::MUTED));
            return;
        }
        if self.compte.is_none() {
            ui.add(
                egui::Label::new(
                    RichText::new("Pas encore inscrit : l'inscription se fait toute seule avec ta messagerie dès qu'elle est connectée.")
                        .color(theme::MUTED),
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
        theme::section(ui, "PARTICIPATION", theme::VELVET_PINK);
        theme::reglage(ui, &mut p.participe, "Participer au classement", None, theme::VELVET_PINK);
        ui.add_enabled_ui(p.participe, |ui| {
            theme::reglage(
                ui,
                &mut p.profil_public,
                "Profil public (sinon tu n'apparais pas et ton profil est fermé)",
                None,
                theme::VELVET_PINK,
            );
            ui.add_space(8.0);
            theme::section(ui, "NOM AFFICHÉ", theme::VELVET_PINK);
            let mut i = match p.nom {
                NomAffiche::Complet => 0,
                NomAffiche::Initiale => 1,
                NomAffiche::Pseudo => 2,
            };
            theme::segments(ui, &mut i, &["Prénom Nom", "Prénom + initiale", "Pseudo"], theme::VELVET_PINK);
            p.nom = [NomAffiche::Complet, NomAffiche::Initiale, NomAffiche::Pseudo][i];
            ui.add_space(4.0);
            if p.nom == NomAffiche::Pseudo {
                ui.add(egui::TextEdit::singleline(&mut p.pseudo).hint_text("Pseudo").char_limit(24).desired_width(220.0));
            }
            ui.add_space(8.0);
            theme::section(ui, "CE QUI EST VISIBLE", theme::VELVET_PINK);
            theme::reglage(ui, &mut p.total, "Temps total (nécessaire pour figurer au classement)", None, theme::VELVET_PINK);
            theme::reglage(ui, &mut p.matieres, "Matières révisées", None, theme::VELVET_PINK);
            theme::reglage(ui, &mut p.horaires, "Horaires (quand je révise)", None, theme::VELVET_PINK);
            theme::reglage(ui, &mut p.serie, "Série de jours consécutifs", None, theme::VELVET_PINK);
            ui.add_space(8.0);
            theme::section(ui, "COMPTAGE", theme::VELVET_PINK);
            theme::reglage(ui, &mut p.compter_manuel, "Compter les minutes ajoutées à la main", None, theme::VELVET_PINK);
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
        if theme::bouton(ui, "Envoyer maintenant", theme::Role::Primary, theme::VELVET_PINK, page) {
            self.push(ctx, cfg, chrono);
        }
        ui.add_space(14.0);
        ui.separator();
        theme::section(ui, "COMPTE", theme::VELVET_PINK);
        if let Some(c) = &self.compte {
            let v = if c.verified { "adresse vérifiée" } else { "adresse non vérifiée" };
            ui.label(RichText::new(format!("{} · {v}", c.email)).color(theme::MUTED));
        }
        if self.confirm_delete {
            ui.add(egui::Label::new(RichText::new("Supprimer ton compte et toutes tes données du serveur ?").color(theme::WARN)).wrap());
            ui.horizontal(|ui| {
                if theme::bouton(ui, "Supprimer", theme::Role::Destructive, theme::NOW, page)
                    && let Some(c) = self.compte.clone()
                {
                    let url = cfg.classement_url.clone();
                    self.spawn(ctx, async move { Msg::Deleted(api::delete_account(&url, &c.token).await) });
                }
                if theme::bouton(ui, "Annuler", theme::Role::Normal, theme::VELVET_PINK, page) {
                    self.confirm_delete = false;
                }
            });
        } else if theme::bouton(ui, "Supprimer mon compte et mes données", theme::Role::Destructive, theme::NOW, page) {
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
        theme::section(ui, "PAR SEMAINE", theme::VELVET_PINK);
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
        theme::section(ui, "QUAND IL RÉVISE", theme::VELVET_PINK);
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
