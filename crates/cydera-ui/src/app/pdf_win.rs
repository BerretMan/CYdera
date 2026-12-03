//! Aperçu PDF intégré (PC) : les pages sont rendues en images par `hayro` (Rust pur, sur le CPU) dans des tâches de
//! fond, puis affichées comme textures egui. Seules les pages visibles (et leurs voisines) sont rendues ; les textures
//! récentes sont gardées dans un petit cache. Le PDF est relu à chaque rendu depuis la mémoire (ouverture ≈ 1 ms).
use super::pdf_text::{self, Hit, PageText};
use super::*;
use hayro::hayro_interpret::InterpreterSettings;
use hayro::hayro_syntax::Pdf;
use hayro::{PixmapSettings, RenderCache, RenderSettings, render};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Textures gardées en mémoire (une page de diapo en ≈ 1700 px pèse ≈ 7 Mo).
const MAX_TEX: usize = 12;
/// Largeurs de rendu arrondies à ce pas : redimensionner la fenêtre ne relance pas un rendu à chaque pixel.
const BUCKET: f32 = 128.0;
const MAX_W: f32 = 4096.0;
const MAX_H: f32 = 9000.0;
const GAP: f32 = 12.0;

enum Msg {
    Page(Done),
    /// Texte de toutes les pages (recherche), ou erreur.
    Text(u64, Result<Vec<PageText>, String>),
}

struct Done {
    epoch: u64,
    page: usize,
    width: u32,
    img: Result<egui::ColorImage, String>,
}

pub(super) struct PdfView {
    pub show: bool,
    rt: tokio::runtime::Handle,
    path: PathBuf,
    data: Option<Arc<Vec<u8>>>,
    /// Taille de chaque page en points PDF (1/72 pouce).
    sizes: Vec<(f32, f32)>,
    error: Option<String>,
    /// 1.0 = page ajustée à la largeur de la fenêtre.
    zoom: f32,
    /// Change à chaque ouverture : les rendus d'un ancien document sont ignorés.
    epoch: u64,
    tex: HashMap<(usize, u32), (egui::TextureHandle, u64)>,
    inflight: HashSet<(usize, u32)>,
    tick: u64,
    current: usize,
    /// Recherche (Ctrl+F) : texte indexé en tâche de fond, barre, résultats et résultat courant.
    text: Option<Arc<Vec<PageText>>>,
    no_text: bool,
    search_open: bool,
    want_focus: bool,
    query: String,
    hits: Vec<Hit>,
    cur: usize,
    scroll_to_hit: bool,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
}

impl PdfView {
    pub fn new(rt: tokio::runtime::Handle) -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            show: false,
            rt,
            path: PathBuf::new(),
            data: None,
            sizes: Vec::new(),
            error: None,
            zoom: 1.0,
            epoch: 0,
            tex: HashMap::new(),
            inflight: HashSet::new(),
            tick: 0,
            current: 0,
            text: None,
            no_text: false,
            search_open: false,
            want_focus: false,
            query: String::new(),
            hits: Vec::new(),
            cur: 0,
            scroll_to_hit: false,
            tx,
            rx,
        }
    }

    /// Ouvre un PDF ; `Err` si le fichier est illisible (l'appelant l'ouvre alors avec le système).
    pub fn open(&mut self, ctx: &egui::Context, path: &Path) -> Result<(), String> {
        let bytes = Arc::new(std::fs::read(path).map_err(|e| format!("lecture impossible : {e}"))?);
        let pdf = Pdf::new(bytes.clone()).map_err(|e| format!("PDF illisible ({e:?})"))?;
        // Une page par page du PDF (les indices servent au rendu et à la recherche) ; taille plancher contre la division par 0.
        let sizes: Vec<(f32, f32)> = pdf
            .pages()
            .iter()
            .map(|p| {
                let (w, h) = p.render_dimensions();
                (w.max(1.0), h.max(1.0))
            })
            .collect();
        if sizes.is_empty() {
            return Err("PDF sans page".into());
        }
        self.epoch += 1;
        self.tex.clear();
        self.inflight.clear();
        self.path = path.to_path_buf();
        self.data = Some(bytes);
        self.sizes = sizes;
        self.error = None;
        self.zoom = 1.0;
        self.current = 0;
        self.show = true;
        self.reset_search();
        // Texte de toutes les pages, pour Ctrl+F (rapide : pas de rendu).
        let (tx, ctx, epoch, data) = (self.tx.clone(), ctx.clone(), self.epoch, self.data.clone());
        self.rt.spawn_blocking(move || {
            let r = data.ok_or_else(|| "document fermé".to_string()).and_then(pdf_text::extract);
            let _ = tx.send(Msg::Text(epoch, r));
            ctx.request_repaint();
        });
        Ok(())
    }

    fn reset_search(&mut self) {
        self.text = None;
        self.no_text = false;
        self.search_open = false;
        self.query.clear();
        self.hits.clear();
        self.cur = 0;
        self.scroll_to_hit = false;
    }

    /// Échap : ferme d'abord la barre de recherche, puis l'aperçu.
    pub fn escape(&mut self) {
        if self.search_open {
            self.search_open = false;
        } else {
            self.close();
        }
    }

    pub fn close(&mut self) {
        self.show = false;
        self.reset_search();
        self.data = None;
        self.tex.clear();
        self.inflight.clear();
        self.epoch += 1;
    }

    pub fn poll(&mut self, ctx: &egui::Context) {
        while let Ok(msg) = self.rx.try_recv() {
            let d = match msg {
                Msg::Text(epoch, r) => {
                    if epoch == self.epoch {
                        match r {
                            Ok(pages) => {
                                self.no_text = pages.iter().all(PageText::is_empty);
                                self.text = Some(Arc::new(pages));
                                self.update_hits();
                            }
                            Err(_) => self.no_text = true,
                        }
                        ctx.request_repaint();
                    }
                    continue;
                }
                Msg::Page(d) => d,
            };
            if d.epoch != self.epoch {
                continue;
            }
            self.inflight.remove(&(d.page, d.width));
            match d.img {
                Ok(img) => {
                    self.tick += 1;
                    let t = ctx.load_texture(format!("pdf-{}-{}", d.page, d.width), img, egui::TextureOptions::LINEAR);
                    self.tex.insert((d.page, d.width), (t, self.tick));
                    while self.tex.len() > MAX_TEX {
                        if let Some(old) = self.tex.iter().min_by_key(|(_, (_, used))| *used).map(|(k, _)| *k) {
                            self.tex.remove(&old);
                        }
                    }
                }
                Err(e) => self.error = Some(e),
            }
            ctx.request_repaint();
        }
    }

    fn request(&mut self, ctx: &egui::Context, page: usize, width: u32) {
        let Some(data) = self.data.clone() else { return };
        if self.tex.contains_key(&(page, width)) || !self.inflight.insert((page, width)) {
            return;
        }
        let (tx, ctx, epoch) = (self.tx.clone(), ctx.clone(), self.epoch);
        self.rt.spawn_blocking(move || {
            let img = render_page(data, page, width);
            let _ = tx.send(Msg::Page(Done { epoch, page, width, img }));
            ctx.request_repaint();
        });
    }

    pub fn window(&mut self, ctx: &egui::Context) {
        if !self.show {
            return;
        }
        let mut open = true;
        let title = self.path.file_name().and_then(|n| n.to_str()).unwrap_or("Aperçu").to_string();
        let win = egui::Window::new(RichText::new(&title).font(bold(16.0)))
            .collapsible(false)
            .default_size([880.0_f32.min(ctx.content_rect().width() - 24.0), 680.0_f32.min(ctx.content_rect().height() - 48.0)]);
        let page_mode = ui::page::is_page(ctx);
        let mut system = false;
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::F)) {
            self.search_open = true;
            self.want_focus = true;
        }
        ui::page::show(ctx, egui::Id::new("pdf"), &title, win, Some(&mut open), false, |ui| {
            self.toolbar(ui, page_mode, &mut system);
            if self.search_open {
                self.search_bar(ui, page_mode);
            }
            ui.add_space(4.0);
            self.pages_ui(ui, ctx);
        });
        if system {
            ctx.open_url(egui::OpenUrl::new_tab(format!("file://{}", self.path.display())));
        }
        if !open {
            self.close();
        }
    }

    fn toolbar(&mut self, ui: &mut egui::Ui, page_mode: bool, system: &mut bool) {
        let h = if page_mode { 44.0 } else { 0.0 };
        let sz = egui::vec2(if page_mode { 44.0 } else { 28.0 }, h);
        ui.horizontal(|ui| {
            if ui.add(egui::Button::new("−").min_size(sz)).on_hover_text("Dézoomer (Ctrl + molette)").clicked() {
                self.zoom = (self.zoom / 1.25).max(0.4);
            }
            ui.label(RichText::new(format!("{} %", (self.zoom * 100.0).round())).font(theme::mono(12.0)).color(theme::MUTED()));
            if ui.add(egui::Button::new("+").min_size(sz)).on_hover_text("Zoomer (Ctrl + molette)").clicked() {
                self.zoom = (self.zoom * 1.25).min(4.0);
            }
            if ui.add(egui::Button::new("Ajuster").min_size(egui::vec2(0.0, h))).on_hover_text("Page ajustée à la largeur").clicked() {
                self.zoom = 1.0;
            }
            if ui
                .add(egui::Button::new("Chercher").selected(self.search_open).min_size(egui::vec2(0.0, h)))
                .on_hover_text("Rechercher dans le PDF (Ctrl+F)")
                .clicked()
            {
                self.search_open = !self.search_open;
                self.want_focus = self.search_open;
            }
            ui.label(
                RichText::new(format!("page {} / {}", self.current + 1, self.sizes.len())).font(theme::mono(12.0)).color(theme::DIM()),
            );
            if !page_mode {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("Ouvrir avec le système ↗").on_hover_text("Lecteur PDF par défaut").clicked() {
                        *system = true;
                    }
                });
            }
        });
        if let Some(e) = &self.error {
            ui.add(egui::Label::new(RichText::new(format!("Rendu impossible : {e}")).color(theme::NOW())).wrap());
        }
    }

    /// Recalcule les résultats ; le premier est le premier à partir de la page affichée.
    fn update_hits(&mut self) {
        let q = pdf_text::normalize_query(&self.query);
        self.hits = self.text.as_ref().map(|t| pdf_text::search(t, &q)).unwrap_or_default();
        self.cur = self.hits.iter().position(|h| h.page >= self.current).unwrap_or(0);
        self.scroll_to_hit = !self.hits.is_empty();
    }

    fn step(&mut self, dir: isize) {
        if self.hits.is_empty() {
            return;
        }
        self.cur = (self.cur as isize + dir).rem_euclid(self.hits.len() as isize) as usize;
        self.scroll_to_hit = true;
    }

    fn search_bar(&mut self, ui: &mut egui::Ui, page_mode: bool) {
        let h = if page_mode { 44.0 } else { 0.0 };
        let id = egui::Id::new("pdf_query");
        // Échap dans le champ : ferme la barre (sans fermer l'aperçu).
        if ui.memory(|m| m.has_focus(id)) && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
            self.search_open = false;
            return;
        }
        ui.horizontal(|ui| {
            let w = if page_mode { (ui.available_width() - 190.0).max(100.0) } else { 280.0 };
            let r = ui.add(
                egui::TextEdit::singleline(&mut self.query)
                    .id(id)
                    .hint_text("Rechercher dans le PDF…")
                    .desired_width(w)
                    .min_size(egui::vec2(0.0, h)),
            );
            if self.want_focus {
                r.request_focus();
                self.want_focus = false;
            }
            if r.changed() {
                self.update_hits();
            }
            if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                let back = ui.input(|i| i.modifiers.shift);
                self.step(if back { -1 } else { 1 });
                r.request_focus();
            }
            let sz = egui::vec2(if page_mode { 44.0 } else { 28.0 }, h);
            if ui.add(egui::Button::new("↑").min_size(sz)).on_hover_text("Résultat précédent (Maj+Entrée)").clicked() {
                self.step(-1);
            }
            if ui.add(egui::Button::new("↓").min_size(sz)).on_hover_text("Résultat suivant (Entrée)").clicked() {
                self.step(1);
            }
            let (txt, col) = if self.text.is_none() && !self.no_text {
                ("indexation…".to_string(), theme::DIM())
            } else if self.no_text {
                ("pas de texte dans ce PDF (scan ?)".to_string(), theme::WARN())
            } else if self.query.trim().is_empty() {
                (String::new(), theme::DIM())
            } else if self.hits.is_empty() {
                ("aucun résultat".to_string(), theme::WARN())
            } else {
                (format!("{} / {}", self.cur + 1, self.hits.len()), theme::MUTED())
            };
            ui.label(RichText::new(txt).font(theme::mono(12.0)).color(col));
            if ui.add(egui::Button::new("×").min_size(sz)).on_hover_text("Fermer la recherche (Échap)").clicked() {
                self.search_open = false;
            }
        });
    }

    fn pages_ui(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        // Ctrl + molette (ou pincement) : zoom.
        if ui.rect_contains_pointer(ui.available_rect_before_wrap()) {
            let z = ctx.input(|i| i.zoom_delta());
            if (z - 1.0).abs() > f32::EPSILON {
                self.zoom = (self.zoom * z).clamp(0.4, 4.0);
            }
        }
        let ppp = ctx.pixels_per_point();
        let fit_w = (ui.available_width() - 20.0).max(120.0);
        let disp_w = fit_w * self.zoom;
        let sizes = self.sizes.clone();
        let text = self.text.clone();
        let hits = self.hits.clone();
        let (cur, mut scroll_pending) = (self.cur, self.scroll_to_hit);
        egui::ScrollArea::both().id_salt("pdf_scroll").auto_shrink([false, false]).show(ui, |ui| {
            let view = ui.clip_rect();
            let near = view.expand2(egui::vec2(0.0, view.height() * 0.6));
            let mid = view.center().y;
            let pad = ((ui.available_width() - disp_w) / 2.0).max(0.0);
            let mut wanted: Vec<(usize, u32)> = Vec::new();
            for (i, (pw, ph)) in sizes.iter().enumerate() {
                let disp_h = disp_w * ph / pw;
                let (rect, _) = ui.allocate_exact_size(egui::vec2(disp_w.max(ui.available_width()), disp_h + GAP), egui::Sense::hover());
                let page = egui::Rect::from_min_size(egui::pos2(rect.left() + pad, rect.top()), egui::vec2(disp_w, disp_h));
                if page.top() <= mid && mid < page.bottom() + GAP {
                    self.current = i;
                }
                let scale = disp_w / pw;
                let to_screen = |r: [f32; 4]| {
                    egui::Rect::from_min_max(
                        egui::pos2(page.left() + r[0] * scale, page.top() + r[1] * scale),
                        egui::pos2(page.left() + r[2] * scale, page.top() + r[3] * scale),
                    )
                };
                // Va au résultat courant, même si sa page n'est pas encore à l'écran.
                if scroll_pending
                    && let (Some(h), Some(t)) = (hits.get(cur), text.as_ref())
                    && h.page == i
                    && let Some(r) = h.rect(t)
                {
                    ui.scroll_to_rect(to_screen(r).expand2(egui::vec2(40.0, 80.0)), Some(egui::Align::Center));
                    scroll_pending = false;
                }
                if !near.intersects(page) {
                    continue;
                }
                let width = ((disp_w * ppp / BUCKET).ceil() * BUCKET).clamp(256.0, MAX_W) as u32;
                // Un rendu à une autre largeur (zoom récent) sert de repli en attendant le bon.
                let have =
                    self.tex.get(&(i, width)).map(|t| t.0.id()).or_else(|| {
                        self.tex.iter().filter(|((p, _), _)| *p == i).max_by_key(|(_, (_, used))| *used).map(|(_, (t, _))| t.id())
                    });
                ui.painter().rect_filled(page, 0.0, egui::Color32::WHITE);
                if let Some(id) = have {
                    let full = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
                    ui.painter().image(id, page, full, egui::Color32::WHITE);
                } else {
                    ui.painter().text(page.center(), egui::Align2::CENTER_CENTER, "…", bold(20.0), egui::Color32::GRAY);
                }
                ui.painter().rect_stroke(page, 0.0, egui::Stroke::new(1.0, theme::LINE()), egui::StrokeKind::Outside);
                // Résultats de la recherche : jaune, le courant en orange.
                if let Some(t) = text.as_ref() {
                    for (n, h) in hits.iter().enumerate().filter(|(_, h)| h.page == i) {
                        let Some(r) = h.rect(t) else { continue };
                        let r = to_screen(r).expand2(egui::vec2(1.0, 0.0));
                        if n == cur {
                            ui.painter().rect_filled(r, 2.0, egui::Color32::from_rgba_unmultiplied(255, 140, 0, 120));
                            ui.painter().rect_stroke(r, 2.0, egui::Stroke::new(1.5, theme::CM()), egui::StrokeKind::Outside);
                        } else {
                            ui.painter().rect_filled(r, 2.0, egui::Color32::from_rgba_unmultiplied(255, 220, 0, 100));
                        }
                    }
                }
                if view.intersects(page)
                    && let Some(t) = self.tex.get_mut(&(i, width))
                {
                    self.tick += 1;
                    t.1 = self.tick;
                }
                wanted.push((i, width));
            }
            for (i, w) in wanted {
                self.request(ctx, i, w);
            }
        });
        self.scroll_to_hit = scroll_pending;
    }
}

/// Rend une page à la largeur voulue (pixels). Appelé hors du fil de l'interface.
fn render_page(data: Arc<Vec<u8>>, page: usize, width: u32) -> Result<egui::ColorImage, String> {
    let pdf = Pdf::new(data).map_err(|e| format!("PDF illisible ({e:?})"))?;
    let pages = pdf.pages();
    let p = pages.get(page).ok_or("page absente")?;
    let (w, h) = p.render_dimensions();
    let scale = (width as f32 / w).min(MAX_H / h);
    let pm = render(
        p,
        &RenderCache::new(),
        &InterpreterSettings::default(),
        &RenderSettings::default(),
        &PixmapSettings { x_scale: scale, y_scale: scale, ..Default::default() },
    );
    Ok(egui::ColorImage::from_rgba_unmultiplied([pm.width() as usize, pm.height() as usize], pm.data_as_u8_slice()))
}
