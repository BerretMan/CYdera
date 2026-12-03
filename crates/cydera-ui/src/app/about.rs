//! Écran « Paramètres » et actions de mise à jour.
use super::*;

impl App {
    /// Photo GitHub (0) et logo Claude (1), intégrés à l'exécutable.
    pub(super) fn credit_tex(&mut self, ctx: &egui::Context, idx: usize) -> egui::TextureHandle {
        if self.credit_tex[idx].is_none() {
            let bytes: &[u8] =
                if idx == 0 { include_bytes!("../../assets/avatar.rgba") } else { include_bytes!("../../assets/claude.rgba") };
            let img = egui::ColorImage::from_rgba_unmultiplied([128, 128], bytes);
            self.credit_tex[idx] =
                Some(ctx.load_texture(if idx == 0 { "credit-github" } else { "credit-claude" }, img, egui::TextureOptions::LINEAR));
        }
        self.credit_tex[idx].clone().unwrap()
    }

    /// Export de tout l'historique de révision pour une IA : fichier JSON ou Markdown (PC), ou presse-papiers.
    fn export_ui(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        use cydera_core::export;
        let page = ui::page::is_page(ctx);
        ui.add(
            egui::Label::new(
                RichText::new(
                    "Exporte tout ton historique de chrono (sessions et totaux, sans les notes) dans un format qu'une IA peut lire. \
                     Sur PC, `cydera --mcp` le propose aussi en direct à un assistant compatible MCP.",
                )
                .color(theme::MUTED()),
            )
            .wrap(),
        );
        ui.add_space(8.0);
        let today = crate::model::now().date();
        let mut action: Option<(bool, bool)> = None; // (json, copier)
        ui.horizontal_wrapped(|ui| {
            if crate::files::can_save() {
                if theme::bouton(ui, "Exporter en JSON", theme::Role::Primary, theme::VELVET_BLUE(), page) {
                    action = Some((true, false));
                }
                if theme::bouton(ui, "Exporter en Markdown", theme::Role::Normal, theme::VELVET_BLUE(), page) {
                    action = Some((false, false));
                }
            }
            if theme::bouton(ui, "Copier en Markdown", theme::Role::Normal, theme::VELVET_BLUE(), page) {
                action = Some((false, true));
            }
            if theme::bouton(ui, "Copier en JSON", theme::Role::Normal, theme::VELVET_BLUE(), page) {
                action = Some((true, true));
            }
        });
        if let Some((json, copy)) = action {
            let sessions = self.chrono.sessions_with_live();
            let text = if json { export::export_json(&sessions, today) } else { export::export_markdown(&sessions, today) };
            self.export_msg = if copy {
                ctx.copy_text(text.clone());
                crate::clipboard::set(&text);
                Some((format!("Copié ({} caractères).", text.chars().count()), true))
            } else {
                let (ext, name) = if json { ("json", "cydera-revisions.json") } else { ("md", "cydera-revisions.md") };
                crate::files::pick_save(name, ext).map(|p| match std::fs::write(&p, text) {
                    Ok(()) => (format!("Enregistré : {}", p.display()), true),
                    Err(e) => (format!("Écriture impossible : {e}"), false),
                })
            };
        }
        if let Some((m, ok)) = &self.export_msg {
            ui.add_space(6.0);
            ui.add(egui::Label::new(RichText::new(m).font(theme::mono(11.5)).color(if *ok { theme::OK() } else { theme::WARN() })).wrap());
        }
    }

    pub(super) fn about_window(&mut self, ctx: &egui::Context) {
        if !self.show_about {
            return;
        }
        let mut open = true;
        let (mut maj_action, mut maj_auto) = (None, self.cfg.maj_auto);
        #[cfg(target_os = "linux")]
        let mut barre = self.cfg.widget_barre;
        #[cfg(target_os = "linux")]
        self.barre.mesurer(ctx);
        #[cfg(target_os = "linux")]
        let barre_etat = self.barre.etat();
        let win = egui::Window::new(RichText::new("Paramètres").font(bold(18.0)))
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .default_width(420.0_f32.min(ctx.content_rect().width() - 24.0));
        let hauteur = (ctx.content_rect().height() - 110.0).max(200.0);
        let mut contenu = |ui: &mut egui::Ui| {
            ui.label(RichText::new("CYDERA").font(bold(30.0)).color(theme::ACCENT()));
            ui.label(RichText::new(format!("Version {}", env!("CARGO_PKG_VERSION"))).color(theme::DIM()));
            ui.add_space(6.0);
            ui.label(
                RichText::new("Emploi du temps CY Tech (Celcat), mails étudiants et chrono de révisions, dans une seule appli de bureau.")
                    .color(theme::MUTED()),
            );
            ui.add_space(12.0);
            theme::section(ui, "AUTEURS", theme::VELVET_ORCHID());
            for (idx, (nom, role, lien, url)) in [
                ("Lucas", "Idée, conception et tests", "github.com/BerretMan", "https://github.com/BerretMan"),
                ("Claude", "Assistant IA d'Anthropic : développement", "claude.ai", "https://claude.ai"),
            ]
            .into_iter()
            .enumerate()
            {
                let tex = self.credit_tex(ctx, idx);
                let resp = theme::card_tint(
                    ui,
                    if idx == 0 { theme::VELVET_BLUE() } else { theme::VELVET_ORANGE() },
                    Margin::symmetric(14, 12),
                    |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.add(
                                egui::Image::new(&tex)
                                    .fit_to_exact_size(egui::vec2(56.0, 56.0))
                                    .corner_radius(egui::CornerRadius::same(if idx == 0 { 28 } else { 14 })),
                            );
                            ui.vertical(|ui| {
                                ui.label(RichText::new(nom).font(bold(16.0)).color(if idx == 0 {
                                    theme::VELVET_BLUE()
                                } else {
                                    theme::VELVET_ORANGE()
                                }));
                                ui.label(RichText::new(role).color(theme::MUTED()));
                                ui.hyperlink_to(lien, url);
                            });
                        });
                    },
                );
                // toute la carte est cliquable
                let click = ui.interact(resp.response.rect, ui.id().with(("credit", idx)), egui::Sense::click());
                if click.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                    ctx.open_url(egui::OpenUrl::new_tab(url));
                }
            }
            ui.add_space(10.0);
            maj_action = ui::update::apropos(ui, &self.maj, &mut maj_auto);
            #[cfg(target_os = "linux")]
            {
                ui.add_space(12.0);
                ui::update::barre_ubuntu(ui, &mut barre, barre_etat);
            }
            ui.add_space(12.0);
            theme::section(ui, "AFFICHAGE", theme::ACCENT());
            theme::card_tint(ui, theme::ACCENT(), Margin::symmetric(14, 12), |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new("Taille du texte").font(bold(13.0)));
                ui.label(
                    RichText::new("S'ajoute à la taille de police du système. Ctrl + / Ctrl − fonctionnent aussi sur ordinateur.")
                        .font(regular(12.0))
                        .color(theme::MUTED()),
                );
                ui.add_space(4.0);
                const ECHELLES: [f32; 5] = [1.0, 1.15, 1.3, 1.5, 2.0];
                let mut i = ECHELLES.iter().position(|e| (e - self.cfg.echelle_texte).abs() < 0.02).unwrap_or(0);
                let avant = i;
                theme::segments(ui, &mut i, &["100 %", "115 %", "130 %", "150 %", "200 %"], theme::ACCENT());
                if i != avant {
                    self.cfg.echelle_texte = ECHELLES[i];
                    self.cfg.save();
                }
                ui.add_space(4.0);
                ui.label(
                    RichText::new("L'apparence (clair / sombre) et le contraste élevé suivent les réglages du système.")
                        .font(regular(12.0))
                        .color(theme::MUTED()),
                );
            });
            ui.add_space(12.0);
            theme::section(ui, "CLASSEMENT", theme::VELVET_PINK());
            theme::card_tint(ui, theme::VELVET_PINK(), Margin::symmetric(14, 12), |ui| {
                ui.set_width(ui.available_width());
                self.classement.reglages_ui(ui, ctx, &mut self.cfg, &self.chrono);
            });
            ui.add_space(12.0);
            theme::section(ui, "DONNÉES", theme::VELVET_BLUE());
            theme::card_tint(ui, theme::VELVET_BLUE(), Margin::symmetric(14, 12), |ui| {
                ui.set_width(ui.available_width());
                self.export_ui(ui, ctx);
            });
            ui.add_space(12.0);
            theme::section(ui, "STACK TECHNIQUE", theme::VELVET_PURPLE());
            theme::card_tint(ui, theme::VELVET_PURPLE(), Margin::symmetric(14, 12), |ui| {
                ui.set_width(ui.available_width());
                let lignes = [
                    ("Langage", "Rust (édition 2024), workspace multi-crates : core, sync, ui, desktop, android"),
                    ("Interface", "egui / eframe, rendu GPU, même code d'interface sur PC et mobile"),
                    ("Android", "NativeActivity + JNI (jni, android-activity), APK téléchargé via DownloadManager"),
                    ("Réseau", "tokio (async), reqwest + rustls (HTTPS sans OpenSSL), cookies de session"),
                    ("Emploi du temps", "Celcat (CY Cergy Paris Université), interrogé et mis en cache localement"),
                    ("Mails", "Webmail Zimbra (SSO Shibboleth/CAS, API SOAP JSON), décodage MIME avec mailparse, cache hors ligne"),
                    ("Synchro entre appareils", "iroh : pair à pair chiffré, découverte locale mDNS, appairage par QR code (qrcode)"),
                    ("Données", "serde / serde_json, stockage local dans le dossier de config de l'utilisateur (dirs)"),
                    ("Relevés ECTS", "Lecture des PDF (pdf-extract, optionnel)"),
                    ("Mises à jour", "GitHub Releases, version comparée avec semver"),
                    ("Build & CI", "cargo, GitHub Actions, APK signé"),
                ];
                for (i, (k, v)) in lignes.into_iter().enumerate() {
                    if i > 0 {
                        ui.add_space(6.0);
                    }
                    ui.label(RichText::new(k).font(bold(12.5)).color(theme::VELVET_PURPLE()));
                    ui.label(RichText::new(v).font(regular(12.5)).color(theme::MUTED()));
                }
            });
        };
        // Téléphone : la page défile d'elle-même. Bureau : la fenêtre a une hauteur bornée, le contenu défile dedans.
        ui::page::show(ctx, egui::Id::new("about"), "Paramètres", win, Some(&mut open), true, |ui| {
            if ui::page::is_page(ui.ctx()) {
                contenu(ui);
            } else {
                egui::ScrollArea::vertical()
                    .id_salt("about_scroll")
                    .max_height(hauteur)
                    .min_scrolled_height(hauteur)
                    .auto_shrink([false, true])
                    .show(ui, |ui| contenu(ui));
            }
        });
        if !open {
            self.show_about = false;
        }
        if maj_auto != self.cfg.maj_auto {
            self.cfg.maj_auto = maj_auto;
            self.cfg.save();
        }
        #[cfg(target_os = "linux")]
        if barre != self.cfg.widget_barre {
            self.cfg.widget_barre = barre;
            self.cfg.save();
            self.barre.oublier();
            if barre { self.barre.activer(ctx) } else { self.barre.desactiver(ctx) }
        }
        if let Some(a) = maj_action {
            self.maj_action(ctx, a);
        }
    }

    pub(super) fn maj_action(&mut self, ctx: &egui::Context, a: ui::update::Action) {
        use ui::update::Action;
        match a {
            Action::Ouvrir => self.maj.show = true,
            Action::Installer => self.maj.installer(&self.rt, ctx),
            Action::Relancer(exe) => crate::update::relancer(ctx, &exe),
            Action::OuvrirPage => self.maj.ouvrir_page(ctx),
            Action::Verifier => self.maj.verifier(&self.rt, ctx, true),
            Action::PlusTard => self.maj.masque = true,
            Action::Ignorer => {
                if let Some(r) = &self.maj.dispo {
                    self.cfg.maj_ignoree = r.version.to_string();
                    self.cfg.save();
                }
            }
        }
        ctx.request_repaint();
    }
}
