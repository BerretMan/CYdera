use chrono::Duration;
use cydera_core::{cache, celcat, config, mail, model};
use cydera_ui::{app, ui};

fn main() -> eframe::Result {
    cydera_core::net::crypto_init();
    config::migrate_legacy();
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().expect("runtime tokio");

    // `cydera --mcp` : serveur MCP (JSON-RPC sur stdio), lecture seule sur les sessions de révision.
    if std::env::args().any(|a| a == "--mcp") {
        cydera_core::mcp::run_stdio(|| model::now().date());
        return Ok(());
    }

    // `cydera --export [json|md]` : écrit tout l'historique de révision sur la sortie standard.
    if let Some(fmt) =
        std::env::args().skip_while(|a| a != "--export").nth(1).or_else(|| std::env::args().any(|a| a == "--export").then(|| "json".into()))
    {
        let sessions = cydera_core::export::load_sessions();
        let today = model::now().date();
        println!(
            "{}",
            if fmt == "md" {
                cydera_core::export::export_markdown(&sessions, today)
            } else {
                cydera_core::export::export_json(&sessions, today)
            }
        );
        return Ok(());
    }

    // `cydera --dump` : vérifie le scraping sans interface.
    if std::env::args().any(|a| a == "--dump") {
        let cfg = config::Config::load();
        let Some(pwd) = config::load_password() else {
            eprintln!("Mot de passe introuvable (CELCAT_PASSWORD ou ~/CELCAT_PASSWORD)");
            std::process::exit(1);
        };
        let today = model::now().date();
        let days: i64 = std::env::args().skip_while(|a| a != "--dump").nth(1).and_then(|s| s.parse().ok()).unwrap_or(14);
        let from = cache::monday(today);
        match rt.block_on(celcat::fetch(&cfg, &pwd, from, from + Duration::days(days))) {
            Ok(cours) => {
                for c in &cours {
                    println!(
                        "{} {}-{}  {:<4} {:<40} {:<28} {}",
                        c.date(),
                        c.start.format("%H:%M"),
                        c.end.format("%H:%M"),
                        c.category,
                        c.matiere,
                        c.prof,
                        c.salle_courte
                    );
                }
                println!("{} cours", cours.len());
            }
            Err(e) => {
                eprintln!("Erreur : {e}");
                std::process::exit(1);
            }
        }
        return Ok(());
    }

    // `cydera --mail-body <id>` : affiche le texte d'un message (sans le marquer comme lu).
    if let Some(id) = std::env::args().skip_while(|a| a != "--mail-body").nth(1).and_then(|s| s.parse::<u32>().ok()) {
        let cfg = config::Config::load();
        let Some(pwd) = config::load_mail_password() else {
            eprintln!("Mot de passe introuvable (CELCAT_PASSWORD ou ~/CELCAT_PASSWORD)");
            std::process::exit(1);
        };
        match rt.block_on(mail::body(&cfg.mail_host, &cfg.mail_user, &pwd, id)) {
            Ok(t) => println!("{}", t.plain()),
            Err(e) => {
                eprintln!("Erreur : {e}");
                std::process::exit(1);
            }
        }
        return Ok(());
    }

    // `cydera --mail [--folder sent|drafts|junk|trash] [--search texte]` : liste un dossier sans interface.
    if std::env::args().any(|a| a == "--mail") {
        let cfg = config::Config::load();
        let Some(pwd) = config::load_mail_password() else {
            eprintln!("Mot de passe mail introuvable (CYU_MAIL_PASSWORD ou ~/CYU_MAIL_PASSWORD)");
            std::process::exit(1);
        };
        let arg = |k: &str| std::env::args().skip_while(|a| a != k).nth(1);
        let folder = match arg("--folder").as_deref() {
            Some("sent") => mail::Folder::Sent,
            Some("drafts") => mail::Folder::Drafts,
            Some("junk") => mail::Folder::Junk,
            Some("trash") => mail::Folder::Trash,
            _ => mail::Folder::Inbox,
        };
        let search = arg("--search").unwrap_or_default();
        match rt.block_on(mail::list(&cfg.mail_host, &cfg.mail_user, &pwd, folder, &search, 20)) {
            Ok(l) => l
                .iter()
                .for_each(|m| println!("{} {:>7} {:<12} {:<24} {}", if m.unread { "●" } else { " " }, m.uid, m.date, m.from, m.subject)),
            Err(e) => {
                eprintln!("Erreur : {e}");
                std::process::exit(1);
            }
        }
        return Ok(());
    }

    // `cydera --moodle [id]` : liste les cours Moodle, ou les documents du cours `id`, sans interface.
    if std::env::args().any(|a| a == "--moodle") {
        let cfg = config::Config::load();
        let Some(pwd) = config::load_mail_password() else {
            eprintln!("Mot de passe ENT introuvable (CYU_MAIL_PASSWORD ou ~/CYU_MAIL_PASSWORD)");
            std::process::exit(1);
        };
        let id = std::env::args().skip_while(|a| a != "--moodle").nth(1).and_then(|s| s.parse::<u64>().ok());
        let res: Result<(), cydera_core::moodle::Error> = rt.block_on(async {
            match id {
                None => {
                    for c in cydera_core::moodle::courses("", &cfg.mail_user, &pwd).await? {
                        println!("{:>6}  {}", c.id, c.name);
                    }
                }
                Some(id) => {
                    for i in cydera_core::moodle::contents("", &cfg.mail_user, &pwd, id).await? {
                        println!("{:<28} {:?}/{} {} — {}", i.section, i.kind, i.ext, i.title, i.url);
                    }
                }
            }
            Ok(())
        });
        if let Err(e) = res {
            eprintln!("Erreur : {e}");
            std::process::exit(1);
        }
        return Ok(());
    }

    // Import des fiches ECTS (PDF) : dialogue du système + lecteur, propres au PC.
    cydera_ui::files::set_pdf_picker(|| {
        rfd::FileDialog::new().set_title("Fiche ECTS (PDF)").add_filter("PDF", &["pdf", "PDF"]).pick_file()
    });
    // Notifications de bureau via `notify-send` (libnotify) : rien à lier, absent = pas de notification.
    cydera_ui::notify::set_notifier(|titre, texte| {
        let esc = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
        let (titre, texte) = (esc(titre), esc(texte));
        // Hors du fil de l'interface : si le démon de notifications tarde, l'appli ne gèle pas.
        std::thread::spawn(move || {
            let _ =
                std::process::Command::new("notify-send").args(["--app-name=Cydera", "--icon=cydera", "--"]).arg(titre).arg(texte).status();
        });
    });
    cydera_ui::files::set_saver(|name, ext| {
        rfd::FileDialog::new().set_title("Exporter mes révisions").set_file_name(name).add_filter(ext, &[ext]).save_file()
    });
    cydera_ui::files::set_ects_parser(cydera_core::grades::ects::parse_ects);

    let handle = rt.handle().clone();
    eframe::run_native(
        "Cydera",
        eframe::NativeOptions {
            viewport: eframe::egui::ViewportBuilder::default()
                .with_title("Cydera")
                .with_app_id("cydera")
                .with_inner_size([1360.0, 820.0])
                .with_min_inner_size([340.0, 460.0])
                .with_icon(eframe::egui::IconData {
                    rgba: include_bytes!("../../../crates/cydera-ui/assets/icon128.rgba").to_vec(),
                    width: 128,
                    height: 128,
                }),
            ..Default::default()
        },
        Box::new(move |cc| {
            cydera_ui::sysprefs::start_desktop_watch();
            ui::theme::apply(&cc.egui_ctx);
            Ok(Box::new(app::App::new(handle, cc.egui_ctx.clone())))
        }),
    )
}
