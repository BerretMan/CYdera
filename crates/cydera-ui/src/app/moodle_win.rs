//! Documents Moodle (`cours.cyu.fr`) : cours, TD et annales de chaque matière. Depuis le détail d'un cours de l'emploi
//! du temps on arrive directement sur le cours Moodle rapproché par le nom (`moodle_match`), corrigeable à la main.
//! Listes et liens sont gardés sur disque (lecture hors ligne) ; les PDF sont téléchargés à la demande puis ouverts.
use super::*;
use crate::moodle::{self, Course, Item, ItemKind};
use crate::moodle_match::{self, Store};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

/// Au-delà, rouvrir l'écran relance la liste des cours / le contenu du cours.
const COURSES_TTL: i64 = 24 * 3600;
const CONTENTS_TTL: i64 = 6 * 3600;

type Files = Vec<(String, String)>;

enum MoodleMsg {
    Courses(Result<Vec<Course>, String>),
    Contents(u64, Result<Vec<Item>, String>),
    Folder(String, Result<Files, String>),
    Saved(String, Result<PathBuf, String>),
    /// Adresse réelle d'un lien du cours (clé : adresse Moodle du lien).
    Link(String, Result<String, String>),
}

pub(super) struct Moodle {
    pub show: bool,
    rt: tokio::runtime::Handle,
    user: String,
    pwd: Option<String>,
    store: Store,
    /// Cours ouvert (sinon : liste des cours ou choix du cours d'une matière).
    view: Option<u64>,
    /// Matière de l'emploi du temps à l'origine de l'ouverture.
    matiere: Option<String>,
    /// Choix manuel du cours de `matiere`.
    picking: bool,
    /// Ouverture depuis une matière en attendant la liste des cours.
    waiting: bool,
    #[cfg(not(target_os = "android"))]
    pdf: super::pdf_win::PdfView,
    pending: u8,
    error: Option<String>,
    info: Option<Result<String, String>>,
    folders: HashMap<String, Files>,
    open_folders: HashSet<String>,
    busy: HashSet<String>,
    filter: String,
    tx: Sender<MoodleMsg>,
    rx: Receiver<MoodleMsg>,
}

enum Ui {
    OpenCourse(u64),
    Back,
    Refresh,
    Wrong,
    Pick(u64),
    Item(Item),
    File(String),
}

fn now_secs() -> i64 {
    chrono::Local::now().timestamp()
}

impl Moodle {
    pub fn new(rt: tokio::runtime::Handle, user: &str, pwd: Option<String>) -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            show: false,
            rt: rt.clone(),
            user: user.to_string(),
            pwd,
            store: Store::load(),
            view: None,
            matiere: None,
            picking: false,
            waiting: false,
            #[cfg(not(target_os = "android"))]
            pdf: super::pdf_win::PdfView::new(rt.clone()),
            pending: 0,
            error: None,
            info: None,
            folders: HashMap::new(),
            open_folders: HashSet::new(),
            busy: HashSet::new(),
            filter: String::new(),
            tx,
            rx,
        }
    }

    pub fn set_account(&mut self, user: &str, pwd: Option<String>) {
        self.user = user.to_string();
        self.pwd = pwd;
    }

    fn ready(&self) -> bool {
        self.pwd.is_some() && !self.user.is_empty()
    }

    /// Ouvre la liste de tous les cours (menu).
    pub fn toggle(&mut self, ctx: &egui::Context) {
        self.show = !self.show;
        if self.show {
            self.matiere = None;
            self.picking = false;
            self.view = None;
            self.refresh_courses(ctx, false);
        }
    }

    /// Ouvre le cours Moodle de cette matière (ou le choix du cours si le nom ne suffit pas).
    pub fn open_for(&mut self, ctx: &egui::Context, matiere: &str) {
        self.show = true;
        self.matiere = Some(matiere.to_string());
        self.picking = false;
        self.view = None;
        self.info = None;
        self.refresh_courses(ctx, false);
        if self.store.courses.is_empty() {
            self.waiting = true;
        } else {
            self.resolve(ctx);
        }
    }

    /// Ouvre le cours rapproché de la matière, sinon propose le choix.
    fn resolve(&mut self, ctx: &egui::Context) {
        self.waiting = false;
        let Some(m) = self.matiere.clone() else { return };
        match self.store.course_for(&m).map(|c| c.id) {
            Some(id) => self.open_course(ctx, id),
            None => self.picking = true,
        }
    }

    /// Retour d'un niveau ; `false` s'il n'y a plus rien à refermer en dehors de la fenêtre.
    pub fn back(&mut self) -> bool {
        if self.view.is_some() {
            self.view = None;
            self.picking = false;
            true
        } else if self.picking {
            self.picking = false;
            self.matiere.is_some() && {
                self.matiere = None;
                true
            }
        } else {
            false
        }
    }

    fn refresh_courses(&mut self, ctx: &egui::Context, force: bool) {
        if !self.ready()
            || self.pending > 0
            || (!force && !self.store.courses.is_empty() && now_secs() - self.store.courses_at < COURSES_TTL)
        {
            return;
        }
        self.pending += 1;
        let (user, pwd, tx, ctx) = (self.user.clone(), self.pwd.clone().unwrap_or_default(), self.tx.clone(), ctx.clone());
        self.rt.spawn(async move {
            let r = moodle::courses("", &user, &pwd).await.map_err(|e| e.to_string());
            let _ = tx.send(MoodleMsg::Courses(r));
            ctx.request_repaint();
        });
    }

    fn open_course(&mut self, ctx: &egui::Context, id: u64) {
        self.view = Some(id);
        self.picking = false;
        self.info = None;
        self.refresh_contents(ctx, id, false);
    }

    fn refresh_contents(&mut self, ctx: &egui::Context, id: u64, force: bool) {
        let fresh = self.store.contents.get(&id).is_some_and(|(at, _)| now_secs() - at < CONTENTS_TTL);
        if !self.ready() || (fresh && !force) {
            return;
        }
        self.pending += 1;
        let (user, pwd, tx, ctx) = (self.user.clone(), self.pwd.clone().unwrap_or_default(), self.tx.clone(), ctx.clone());
        self.rt.spawn(async move {
            let r = moodle::contents("", &user, &pwd, id).await.map_err(|e| e.to_string());
            let _ = tx.send(MoodleMsg::Contents(id, r));
            ctx.request_repaint();
        });
    }

    fn open_folder(&mut self, ctx: &egui::Context, item: Item) {
        if !self.open_folders.insert(item.url.clone()) {
            self.open_folders.remove(&item.url);
            return;
        }
        if self.folders.contains_key(&item.url) || !self.ready() {
            return;
        }
        self.busy.insert(item.url.clone());
        let (user, pwd, tx, ctx) = (self.user.clone(), self.pwd.clone().unwrap_or_default(), self.tx.clone(), ctx.clone());
        self.rt.spawn(async move {
            let r = moodle::folder_files("", &user, &pwd, &item).await.map_err(|e| e.to_string());
            let _ = tx.send(MoodleMsg::Folder(item.url, r));
            ctx.request_repaint();
        });
    }

    /// Ouvre un lien du cours dans le navigateur (Moodle le redirige vers le site externe).
    fn open_link(&mut self, ctx: &egui::Context, url: String) {
        if !self.ready() || !self.busy.insert(url.clone()) {
            return;
        }
        self.info = None;
        let (user, pwd, tx, ctx) = (self.user.clone(), self.pwd.clone().unwrap_or_default(), self.tx.clone(), ctx.clone());
        self.rt.spawn(async move {
            let r = moodle::resolve_link("", &user, &pwd, &url).await.map_err(|e| e.to_string());
            let _ = tx.send(MoodleMsg::Link(url, r));
            ctx.request_repaint();
        });
    }

    /// Ouvre le fichier déjà téléchargé, sinon le télécharge d'abord.
    fn fetch_file(&mut self, ctx: &egui::Context, url: String) {
        if let Some(p) = self.store.files.get(&url).map(PathBuf::from).filter(|p| p.exists()) {
            self.open_path(ctx, &p);
            return;
        }
        let Some(course) = self.view else { return };
        if !self.ready() || !self.busy.insert(url.clone()) {
            return;
        }
        self.info = None;
        let (user, pwd, tx, ctx) = (self.user.clone(), self.pwd.clone().unwrap_or_default(), self.tx.clone(), ctx.clone());
        self.rt.spawn(async move {
            let r = match moodle::download("", &user, &pwd, &url).await {
                Ok((name, bytes)) => {
                    moodle_match::save_download(course, &name, &bytes).map_err(|e| format!("enregistrement impossible : {e}"))
                }
                Err(e) => Err(e.to_string()),
            };
            let _ = tx.send(MoodleMsg::Saved(url, r));
            ctx.request_repaint();
        });
    }

    pub fn open_path(&mut self, ctx: &egui::Context, p: &std::path::Path) {
        // Android : l'hôte ouvre le fichier dans une autre appli ; PC : le système l'ouvre (`xdg-open`).
        self.info = Some(match crate::opener::open(p) {
            Some(Ok(())) => Ok(format!("Ouvert : {}", p.file_name().and_then(|n| n.to_str()).unwrap_or("document"))),
            Some(Err(e)) => Err(e),
            None => {
                // PC : les PDF s'ouvrent dans l'aperçu intégré, le reste (ou un PDF illisible) dans le système.
                #[cfg(not(target_os = "android"))]
                if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("pdf")) && self.pdf.open(ctx, p).is_ok() {
                    self.info = None;
                    return;
                }
                ctx.open_url(egui::OpenUrl::new_tab(format!("file://{}", p.display())));
                Ok(format!("Enregistré : {}", p.display()))
            }
        });
    }

    /// Aperçu PDF intégré ouvert (PC).
    pub fn pdf_open(&self) -> bool {
        #[cfg(not(target_os = "android"))]
        return self.pdf.show;
        #[cfg(target_os = "android")]
        false
    }

    /// Échap sur l'aperçu : ferme la recherche d'abord, puis l'aperçu.
    pub fn pdf_escape(&mut self) {
        #[cfg(not(target_os = "android"))]
        self.pdf.escape();
    }

    pub fn close_pdf(&mut self) {
        #[cfg(not(target_os = "android"))]
        self.pdf.close();
    }

    pub fn poll(&mut self, ctx: &egui::Context) {
        #[cfg(not(target_os = "android"))]
        self.pdf.poll(ctx);
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                MoodleMsg::Courses(r) => {
                    self.pending = self.pending.saturating_sub(1);
                    match r {
                        Ok(c) => {
                            self.store.courses = c;
                            self.store.courses_at = now_secs();
                            self.store.save();
                            self.error = None;
                        }
                        Err(e) => self.error = Some(e),
                    }
                    if self.waiting {
                        self.resolve(ctx);
                    }
                }
                MoodleMsg::Contents(id, r) => {
                    self.pending = self.pending.saturating_sub(1);
                    match r {
                        Ok(items) => {
                            self.store.contents.insert(id, (now_secs(), items));
                            self.store.save();
                            self.error = None;
                        }
                        Err(e) => self.error = Some(e),
                    }
                }
                MoodleMsg::Folder(url, r) => {
                    self.busy.remove(&url);
                    match r {
                        Ok(f) => {
                            self.folders.insert(url, f);
                        }
                        Err(e) => {
                            self.open_folders.remove(&url);
                            self.error = Some(e);
                        }
                    }
                }
                MoodleMsg::Link(key, r) => {
                    self.busy.remove(&key);
                    match r {
                        Ok(u) => {
                            ctx.open_url(egui::OpenUrl::new_tab(u));
                            self.info = Some(Ok("Lien ouvert dans le navigateur.".into()));
                        }
                        Err(e) => self.info = Some(Err(e)),
                    }
                }
                MoodleMsg::Saved(url, r) => {
                    self.busy.remove(&url);
                    match r {
                        Ok(p) => {
                            self.store.files.insert(url, p.to_string_lossy().into_owned());
                            self.store.save();
                            self.open_path(ctx, &p);
                        }
                        Err(e) => self.info = Some(Err(e)),
                    }
                }
            }
        }
    }

    pub fn window(&mut self, ctx: &egui::Context) {
        #[cfg(not(target_os = "android"))]
        self.pdf.window(ctx);
        if !self.show {
            return;
        }
        let mut open = true;
        let mut todo: Vec<Ui> = Vec::new();
        let page = ui::page::is_page(ctx);
        let deeper = self.view.is_some() || self.picking;
        let title = self
            .view
            .and_then(|id| self.store.courses.iter().find(|c| c.id == id))
            .map(|c| c.name.clone())
            .unwrap_or_else(|| "Documents".into());
        let win = egui::Window::new(RichText::new("Documents Moodle").font(bold(18.0)))
            .collapsible(false)
            .default_size([620.0_f32.min(ctx.content_rect().width() - 24.0), 560.0_f32.min(ctx.content_rect().height() - 48.0)]);
        let mut keep = true;
        let shown = ui::page::show(
            ctx,
            egui::Id::new("moodle"),
            &title,
            win,
            Some(if page && deeper { &mut keep } else { &mut open }),
            false,
            |ui| {
                if !self.ready() {
                    ui.label(
                        RichText::new("Connecte-toi d'abord avec tes identifiants ENT (les mêmes que pour l'emploi du temps).")
                            .color(theme::WARN()),
                    );
                    return;
                }
                self.body(ui, page, &mut todo);
            },
        );
        if page && deeper && shown.back {
            todo.push(Ui::Back);
        }
        for u in todo {
            match u {
                Ui::OpenCourse(id) => self.open_course(ctx, id),
                Ui::Back => {
                    if !self.back() {
                        open = false;
                    }
                }
                Ui::Refresh => match self.view {
                    Some(id) => self.refresh_contents(ctx, id, true),
                    None => self.refresh_courses(ctx, true),
                },
                Ui::Wrong => self.picking = true,
                Ui::Pick(id) => {
                    if let Some(m) = self.matiere.clone() {
                        self.store.links.insert(m, id);
                        self.store.save();
                    }
                    if id == 0 {
                        self.view = None;
                        self.picking = false;
                        self.matiere = None;
                    } else {
                        self.open_course(ctx, id);
                    }
                }
                Ui::Item(it) => match it.kind {
                    ItemKind::File => self.fetch_file(ctx, it.url),
                    ItemKind::Folder => self.open_folder(ctx, it),
                    ItemKind::Link => self.open_link(ctx, it.url),
                },
                Ui::File(url) => self.fetch_file(ctx, url),
            }
        }
        if !open {
            self.show = false;
        }
    }

    fn row(ui: &mut egui::Ui, page: bool, text: String, col: egui::Color32) -> bool {
        let h = if page { 48.0 } else { 30.0 };
        ui.add(egui::Button::new(RichText::new(text).color(col)).wrap().min_size(egui::vec2(ui.available_width(), h)).fill(theme::CARD()))
            .clicked()
    }

    fn body(&mut self, ui: &mut egui::Ui, page: bool, todo: &mut Vec<Ui>) {
        let h = if page { 44.0 } else { 0.0 };
        ui.horizontal(|ui| {
            if !page && (self.view.is_some() || self.picking) && ui.button("← Cours").clicked() {
                todo.push(Ui::Back);
            }
            if ui.add(egui::Button::new("Actualiser").min_size(egui::vec2(0.0, h))).clicked() {
                todo.push(Ui::Refresh);
            }
            if self.view.is_some()
                && self.matiere.is_some()
                && ui.add(egui::Button::new("Mauvais cours ?").min_size(egui::vec2(0.0, h))).clicked()
            {
                todo.push(Ui::Wrong);
            }
            if self.pending > 0 || self.waiting {
                ui.spinner();
            }
            if !page {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.hyperlink_to("Ouvrir Moodle ↗", moodle::DEFAULT_URL);
                });
            }
        });
        if let Some(e) = &self.error {
            let off = if self.store.courses.is_empty() { "" } else { "Hors ligne : données en cache · " };
            ui.add(egui::Label::new(RichText::new(format!("{off}{e}")).color(theme::NOW())).wrap());
        }
        match &self.info {
            Some(Ok(t)) => ui.add(egui::Label::new(RichText::new(t).color(theme::OK())).wrap()),
            Some(Err(t)) => ui.add(egui::Label::new(RichText::new(t).color(theme::NOW())).wrap()),
            None => ui.label(""),
        };
        ui.add_space(4.0);
        egui::ScrollArea::vertical().id_salt("moodle_scroll").auto_shrink([false, false]).show(ui, |ui| match self.view {
            Some(id) => self.course_ui(ui, page, id, todo),
            None => self.courses_ui(ui, page, todo),
        });
    }

    /// Liste des cours Moodle ; avec une matière en cours de choix, les plus proches d'abord.
    fn courses_ui(&mut self, ui: &mut egui::Ui, page: bool, todo: &mut Vec<Ui>) {
        let picking = self.picking && self.matiere.is_some();
        if picking {
            let m = self.matiere.clone().unwrap_or_default();
            ui.add(egui::Label::new(RichText::new(format!("Quel cours Moodle pour « {m} » ?")).font(bold(15.0))).wrap());
            ui.add_space(6.0);
            if Self::row(ui, page, "Aucun cours Moodle pour cette matière".into(), theme::MUTED()) {
                todo.push(Ui::Pick(0));
            }
        } else {
            ui.add(egui::TextEdit::singleline(&mut self.filter).hint_text("Filtrer les cours…").desired_width(f32::INFINITY));
        }
        ui.add_space(6.0);
        let mut list: Vec<&Course> = self.store.courses.iter().collect();
        if picking {
            let near = moodle_match::candidates(self.matiere.as_deref().unwrap_or(""), &self.store.courses);
            let ids: Vec<u64> = near.iter().map(|(_, c)| c.id).collect();
            list.sort_by_key(|c| ids.iter().position(|i| *i == c.id).unwrap_or(usize::MAX));
        } else {
            let f = moodle_match::tokens(&self.filter);
            list.retain(|c| {
                let t = moodle_match::tokens(&c.name);
                f.iter().all(|w| t.iter().any(|x| x.starts_with(w.as_str())))
            });
        }
        if list.is_empty() {
            let txt = if self.store.courses.is_empty() { "Aucun cours chargé pour l'instant." } else { "Aucun cours ne correspond." };
            ui.label(RichText::new(txt).color(theme::MUTED()));
        }
        for c in list {
            if Self::row(ui, page, c.name.clone(), theme::TEXT()) {
                todo.push(if picking { Ui::Pick(c.id) } else { Ui::OpenCourse(c.id) });
            }
        }
    }

    fn course_ui(&mut self, ui: &mut egui::Ui, page: bool, id: u64, todo: &mut Vec<Ui>) {
        let Some((_, items)) = self.store.contents.get(&id) else {
            ui.label(RichText::new(if self.pending > 0 { "Chargement…" } else { "Aucun document chargé." }).color(theme::MUTED()));
            return;
        };
        if items.is_empty() {
            ui.label(RichText::new("Aucun document dans ce cours.").color(theme::MUTED()));
        }
        let mut section: Option<&str> = None;
        for it in items {
            if section != Some(it.section.as_str()) {
                section = Some(it.section.as_str());
                ui.add_space(8.0);
                let name = if it.section.is_empty() { "Général" } else { it.section.as_str() };
                ui.add(egui::Label::new(RichText::new(name.to_uppercase()).font(theme::mono_bold(11.5)).color(theme::DIM())).wrap());
                ui.add_space(2.0);
            }
            let is_folder = it.kind == ItemKind::Folder;
            let got = self.store.files.get(&it.url).is_some_and(|p| std::path::Path::new(p).exists());
            let open = self.open_folders.contains(&it.url);
            let (kind, label) = match it.kind {
                ItemKind::File => (DocKind::from_icon(&it.ext), DocKind::from_icon(&it.ext).name()),
                ItemKind::Folder => (DocKind::Folder, "Dossier"),
                ItemKind::Link => (DocKind::Link, "Lien web"),
            };
            let status = if self.busy.contains(&it.url) {
                " · en cours…"
            } else if got {
                " · téléchargé"
            } else if is_folder && open {
                " · ouvert"
            } else {
                ""
            };
            if doc_row(ui, page, kind, &it.title, &format!("{label}{status}")) {
                todo.push(Ui::Item(it.clone()));
            }
            if is_folder && open {
                for (name, url) in self.folders.get(&it.url).into_iter().flatten() {
                    let got = self.store.files.get(url).is_some_and(|p| std::path::Path::new(p).exists());
                    let kind = DocKind::from_name(name);
                    let status = if self.busy.contains(url) {
                        " · en cours…"
                    } else if got {
                        " · téléchargé"
                    } else {
                        ""
                    };
                    ui.horizontal(|ui| {
                        ui.add_space(22.0);
                        if doc_row(ui, page, kind, name, &format!("{}{status}", kind.name())) {
                            todo.push(Ui::File(url.clone()));
                        }
                    });
                }
            }
        }
    }
}

/// Nature d'un document, pour son pictogramme et son libellé.
#[derive(Clone, Copy, PartialEq, Eq)]
enum DocKind {
    Pdf,
    Slides,
    Word,
    Sheet,
    Text,
    Archive,
    Image,
    Video,
    Audio,
    Code,
    Web,
    Other,
    Folder,
    Link,
}

impl DocKind {
    /// D'après le nom de l'icône Moodle (`pdf`, `powerpoint`, `spreadsheet`…).
    fn from_icon(icon: &str) -> Self {
        let has = |ks: &[&str]| ks.iter().any(|k| icon.contains(k));
        if has(&["pdf"]) {
            Self::Pdf
        } else if has(&["powerpoint", "impress"]) {
            Self::Slides
        } else if has(&["document", "writer"]) {
            Self::Word
        } else if has(&["spreadsheet", "calc"]) {
            Self::Sheet
        } else if has(&["archive"]) {
            Self::Archive
        } else if has(&["image", "jpeg", "png", "gif", "bmp"]) {
            Self::Image
        } else if has(&["video", "avi", "mpeg", "quicktime"]) {
            Self::Video
        } else if has(&["audio", "mp3", "wav"]) {
            Self::Audio
        } else if has(&["sourcecode"]) {
            Self::Code
        } else if has(&["markup", "html"]) {
            Self::Web
        } else if has(&["text"]) {
            Self::Text
        } else {
            Self::Other
        }
    }

    /// D'après l'extension du nom de fichier (contenu d'un dossier).
    fn from_name(name: &str) -> Self {
        let ext = name.rsplit_once('.').map(|(_, e)| e.to_lowercase()).unwrap_or_default();
        match ext.as_str() {
            "pdf" => Self::Pdf,
            "ppt" | "pptx" | "odp" | "key" => Self::Slides,
            "doc" | "docx" | "odt" | "rtf" => Self::Word,
            "xls" | "xlsx" | "ods" | "csv" => Self::Sheet,
            "zip" | "rar" | "7z" | "tar" | "gz" | "tgz" => Self::Archive,
            "png" | "jpg" | "jpeg" | "gif" | "svg" | "bmp" | "webp" => Self::Image,
            "mp4" | "mkv" | "avi" | "mov" | "webm" => Self::Video,
            "mp3" | "wav" | "ogg" | "m4a" | "flac" => Self::Audio,
            "c" | "h" | "cpp" | "java" | "py" | "rs" | "js" | "ts" | "sql" | "sh" | "xml" | "json" => Self::Code,
            "html" | "htm" => Self::Web,
            "txt" | "md" => Self::Text,
            _ => Self::Other,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Pdf => "PDF",
            Self::Slides => "Présentation",
            Self::Word => "Document",
            Self::Sheet => "Tableur",
            Self::Text => "Texte",
            Self::Archive => "Archive",
            Self::Image => "Image",
            Self::Video => "Vidéo",
            Self::Audio => "Audio",
            Self::Code => "Code",
            Self::Web => "Page web",
            Self::Other => "Fichier",
            Self::Folder => "Dossier",
            Self::Link => "Lien web",
        }
    }

    /// Étiquette courte inscrite dans le pictogramme, et sa couleur.
    fn badge(self) -> (&'static str, egui::Color32) {
        match self {
            Self::Pdf => ("PDF", theme::NOW()),
            Self::Slides => ("PPT", theme::CM()),
            Self::Word => ("DOC", theme::TD()),
            Self::Sheet => ("XLS", theme::OK()),
            Self::Text => ("TXT", theme::MUTED()),
            Self::Archive => ("ZIP", theme::WARN()),
            Self::Image => ("IMG", theme::TP()),
            Self::Video => ("VID", theme::VELVET_PINK()),
            Self::Audio => ("MP3", theme::VELVET_PINK()),
            Self::Code => ("</>", theme::ACCENT()),
            Self::Web => ("WEB", theme::ACCENT()),
            Self::Other => ("FILE", theme::MUTED()),
            Self::Folder => ("", theme::WARN()),
            Self::Link => ("URL", theme::ACCENT()),
        }
    }
}

/// Pictogramme : feuille à coin plié avec le type écrit dessus, ou dossier à onglet.
fn doc_icon(painter: &egui::Painter, rect: egui::Rect, kind: DocKind) {
    let (label, col) = kind.badge();
    let fill = col.gamma_multiply(0.16);
    let stroke = egui::Stroke::new(1.5, col);
    let (l, t, r, b) = (rect.left(), rect.top(), rect.right(), rect.bottom());
    if kind == DocKind::Folder {
        let tab = egui::Rect::from_min_max(egui::pos2(l, t + 4.0), egui::pos2(l + rect.width() * 0.45, t + 12.0));
        painter.rect(tab, egui::CornerRadius::same(2), fill, stroke, egui::StrokeKind::Inside);
        let body = egui::Rect::from_min_max(egui::pos2(l, t + 9.0), egui::pos2(r, b - 2.0));
        painter.rect(body, egui::CornerRadius::same(3), fill, stroke, egui::StrokeKind::Inside);
        return;
    }
    let fold = 10.0;
    let sheet = vec![egui::pos2(l, t), egui::pos2(r - fold, t), egui::pos2(r, t + fold), egui::pos2(r, b), egui::pos2(l, b)];
    painter.add(egui::Shape::convex_polygon(sheet, fill, stroke));
    let corner = vec![egui::pos2(r - fold, t), egui::pos2(r - fold, t + fold), egui::pos2(r, t + fold)];
    painter.add(egui::Shape::convex_polygon(corner, col.gamma_multiply(0.5), egui::Stroke::NONE));
    painter.text(egui::pos2(rect.center().x, b - 12.0), egui::Align2::CENTER_CENTER, label, theme::mono_bold(10.5), col);
}

/// Ligne de document : pictogramme du type, titre (sur plusieurs lignes si besoin), puis type et état en petit.
fn doc_row(ui: &mut egui::Ui, page: bool, kind: DocKind, title: &str, sub: &str) -> bool {
    let width = ui.available_width();
    let text_w = (width - 66.0).max(60.0);
    let title_g = ui.painter().layout(title.to_string(), bold(14.5), theme::TEXT(), text_w);
    let sub_g = ui.painter().layout_no_wrap(sub.to_string(), theme::mono(11.0), theme::DIM());
    let h = (title_g.size().y + sub_g.size().y + 18.0).max(if page { 58.0 } else { 52.0 });
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(width, h), egui::Sense::click());
    let bg = if resp.is_pointer_button_down_on() {
        theme::PRESS()
    } else if resp.hovered() {
        theme::CARD_HOVER()
    } else {
        theme::CARD()
    };
    ui.painter().rect(rect, egui::CornerRadius::same(8), bg, egui::Stroke::new(1.0, theme::LINE_FAINT()), egui::StrokeKind::Inside);
    let icon = egui::Rect::from_center_size(egui::pos2(rect.left() + 29.0, rect.center().y), egui::vec2(30.0, 38.0));
    doc_icon(ui.painter(), icon, kind);
    let text_h = title_g.size().y + 3.0 + sub_g.size().y;
    let top = rect.center().y - text_h / 2.0;
    let x = rect.left() + 54.0;
    let sub_pos = egui::pos2(x, top + title_g.size().y + 3.0);
    ui.painter().galley(egui::pos2(x, top), title_g, theme::TEXT());
    ui.painter().galley(sub_pos, sub_g, theme::DIM());
    ui.add_space(4.0);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}
