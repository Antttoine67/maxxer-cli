//! Tests d'intégration de l'affichage : hors terminal, aucune séquence
//! d'échappement ni changement sur la sortie standard.

#[allow(dead_code)]
mod commun;
#[allow(dead_code)]
mod serveur;

use std::fs;
use std::time::Duration;

use commun::{Temp, maxxer, nominal, texte};
use serde_json::json;
use serveur::Serveur;

fn sans_escape(octets: &[u8]) {
    assert!(
        !octets.contains(&0x1b),
        "séquence ANSI inattendue : {:?}",
        String::from_utf8_lossy(octets)
    );
}

#[test]
fn hors_terminal_sortie_inchangee_sans_ansi() {
    let d = Temp::nouveau("anime-hors-tty");
    let accueil = maxxer(&nominal(), &d.0, None, &[]);
    assert!(accueil.status.success());
    assert!(texte(&accueil.stdout).starts_with("Welcome to maxxer!"));
    sans_escape(&accueil.stdout);
    assert!(accueil.stderr.is_empty());

    for args in [&["--help"][..], &["--version"][..], &["inspect"][..]] {
        let out = maxxer(&nominal(), &d.0, None, args);
        assert!(out.status.success(), "{args:?}");
        sans_escape(&out.stdout);
        sans_escape(&out.stderr);
    }
}

#[test]
fn attentes_reelles_hors_terminal_sans_sequence_ansi() {
    let d = Temp::nouveau("anime-lent");
    fs::write(d.0.join("token"), "jeton-test").unwrap();
    // Délai > 150 ms : le chargement s'activerait sur un vrai terminal.
    let srv = Serveur::nouveau(|r| {
        std::thread::sleep(Duration::from_millis(200));
        match r.route.as_str() {
            "/api/v1/reports" => {
                let v: serde_json::Value = serde_json::from_slice(&r.corps).unwrap();
                Some((200, json!({ "accepted_seq": v["seq"] }).to_string()))
            }
            "/api/v1/device/code" => Some((
                200,
                json!({
                    "device_code": "d",
                    "user_code": "ABCD-EFGH",
                    "verification_uri": "https://maxxer.example/device",
                    "interval": 1,
                    "expires_in": 60,
                })
                .to_string(),
            )),
            "/api/v1/device/token" => Some((200, json!({ "access_token": "tok" }).to_string())),
            _ => Some((404, String::new())),
        }
    });

    fs::write(
        d.0.join("state.json"),
        json!({"state_version":1,"serveur":srv.url}).to_string(),
    )
    .unwrap();
    let sync = maxxer(&nominal(), &d.0, Some(&srv.url), &["sync"]);
    assert!(sync.status.success(), "{}", texte(&sync.stderr));
    sans_escape(&sync.stdout);
    sans_escape(&sync.stderr);

    let d_login = Temp::nouveau("anime-login");
    let login = maxxer(&nominal(), &d_login.0, Some(&srv.url), &["login"]);
    assert!(login.status.success(), "{}", texte(&login.stderr));
    sans_escape(&login.stdout);
    sans_escape(&login.stderr);
}
