//! Client Rust contre le vrai serveur (version de développement Node) :
//! `node --experimental-strip-types server/test/dev-server.ts 8787` puis
//! `CYDERA_TEST_URL=http://127.0.0.1:8787 cargo test -p cydera-core --test classement_e2e -- --ignored`

use cydera_core::classement as api;
use cydera_core::leaderboard::{self, Privacy};
use cydera_core::study::{Session, SessionKind};

fn session(subject: &str, day: chrono::NaiveDate, h: u32) -> Session {
    let a = day.and_hms_opt(h, 0, 0).unwrap();
    Session {
        id: format!("{a}"),
        start: a,
        end: a + chrono::Duration::hours(1),
        secs: 3600,
        subject: subject.into(),
        part: "Cours".into(),
        kind: SessionKind::Work,
    }
}

#[test]
#[ignore = "demande le serveur de développement"]
fn de_bout_en_bout() {
    let Ok(url) = std::env::var("CYDERA_TEST_URL") else { return };
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    rt.block_on(async {
        let email = "test.eleve@etu.cyu.fr";
        let s = api::start(&url, email, "", "", "").await.unwrap();
        assert!(s.verification);
        let code = reqwest::get(format!("{url}/__last_code")).await.unwrap().text().await.unwrap();
        let c = api::verify(&url, email, "", "", "", &code).await.unwrap();
        assert!(c.verified);

        let today = chrono::Utc::now().date_naive();
        let sessions = [session("Maths", today, 9), session("Info", today, 14)];
        let p = Privacy { participe: true, profil_public: true, total: true, matieres: true, ..Default::default() };
        let payload = leaderboard::build(&sessions, today, &p);
        let body = api::push_body("Test E.", &p, &payload);
        api::push(&url, &c.token, body).await.unwrap();

        let top = api::top(&url, api::Periode::Semaine, today, None).await.unwrap();
        let e = top.entries.iter().find(|e| e.id == c.id).expect("présent au classement");
        assert_eq!(e.secs, 7200);
        assert_eq!(e.name, "Test E.");

        // rang de l'appelant avec son jeton
        let moi = api::top(&url, api::Periode::Semaine, today, Some(&c.token)).await.unwrap().me.expect("rang présent");
        assert_eq!((moi.id.as_str(), moi.rank, moi.secs), (c.id.as_str(), 1, 7200));
        assert!(moi.ahead.is_none());

        // présence : visible tant que le profil est public, effacée sinon
        api::push_presence(&url, &c.token, Some("MATH")).await.unwrap();
        let live = api::live(&url).await.unwrap();
        assert!(live.iter().any(|l| l.id == c.id && l.subject == "MATH"));
        api::push_presence(&url, &c.token, None).await.unwrap();
        assert!(api::live(&url).await.unwrap().iter().all(|l| l.id != c.id));
        api::push_presence(&url, &c.token, Some("MATH")).await.unwrap();

        let prof = api::profil(&url, &c.id).await.unwrap();
        assert!(!prof.private && prof.subjects.is_some());
        assert!(prof.hours.is_none() && prof.streak.is_none(), "aspects masqués absents");

        // passage en privé
        let p2 = Privacy { profil_public: false, ..p };
        api::push(&url, &c.token, api::push_body("Test E.", &p2, &payload)).await.unwrap();
        assert!(api::profil(&url, &c.id).await.unwrap().private);
        assert!(api::live(&url).await.unwrap().iter().all(|l| l.id != c.id), "présence effacée en passant privé");
        assert!(api::top(&url, api::Periode::Semaine, today, None).await.unwrap().entries.iter().all(|e| e.id != c.id));

        api::delete_account(&url, &c.token).await.unwrap();
        assert!(api::push(&url, &c.token, api::push_body("x", &p2, &payload)).await.is_err());
    });
}
