//! Tests de bout en bout de `maxxer rank` et `maxxer rank <handle>` (story 4.1,
//! AD-7, AD-23) : GET seul sans corps ni jeton ni en-tête identifiant, calcul
//! local identique au serveur (Cursor et sous-agents compris), tous les états.

#[allow(dead_code)]
mod commun;
#[allow(dead_code)]
mod serveur;

use std::fs;
use std::path::Path;
use std::process::Output;

use commun::{Temp, binaire, maxxer, texte};
use rusqlite::Connection;
use serde_json::{Value, json};
use serveur::{Requete, Serveur};

fn bornes_47() -> Vec<u64> {
    let mut v = vec![0];
    for e in 0..15u32 {
        let p = 10u64.pow(e);
        v.push(p);
        v.push(2 * p);
        v.push(5 * p);
    }
    v.push(10u64.pow(15));
    assert_eq!(v.len(), 47);
    v
}

fn histogramme_json(generated_at: &str, counts: &[(u64, u64)]) -> String {
    let bins: Vec<Value> = bornes_47()
        .into_iter()
        .map(|min| {
            let count = counts
                .iter()
                .find(|(m, _)| *m == min)
                .map_or(0, |(_, c)| *c);
            json!({ "min": min, "count": count })
        })
        .collect();
    let players: u64 = counts.iter().map(|(_, c)| *c).sum();
    json!({
        "schema_version": 1,
        "generated_at": generated_at,
        "period_days": 30,
        "formula": { "version": 1, "quota": 200_000, "divisor": 10 },
        "players": players,
        "bins": bins,
    })
    .to_string()
}

fn profil_json(pseudo: &str, kind: &str, total_30d: u64) -> String {
    let mut days = vec![0u64; 30];
    days[29] = total_30d;
    json!({
        "pseudo": pseudo,
        "install": false,
        "found": { "standing": { "kind": kind } },
        "days": days,
    })
    .to_string()
}

/// Vérifie la promesse de confidentialité sur chaque requête capturée.
fn verifier_requetes_anonymes(recues: &[Requete], secrets: &[&str]) {
    assert!(!recues.is_empty(), "au moins une requête attendue");
    for r in recues {
        assert_eq!(r.methode, "GET", "seul GET est permis : {r:?}");
        assert!(r.corps.is_empty(), "corps interdit sur GET : {r:?}");
        assert!(r.autorisation.is_none(), "aucun jeton permis : {r:?}");
        assert!(r.cookie.is_none(), "aucun cookie permis : {r:?}");
        for (nom, valeur) in &r.entetes {
            let bas = nom.to_ascii_lowercase();
            assert!(
                !matches!(
                    bas.as_str(),
                    "authorization" | "cookie" | "content-length" | "content-type"
                ) && !bas.starts_with("x-"),
                "en-tête interdit : {nom}: {valeur}"
            );
            let valeur_bas = valeur.to_ascii_lowercase();
            for interdit in [
                std::env::consts::OS,
                std::env::consts::ARCH,
                "installation",
                "machine",
            ] {
                assert!(
                    !valeur_bas.contains(interdit),
                    "en-tête identifiant {nom}: {valeur}"
                );
            }
            for secret in secrets {
                assert!(
                    !valeur.contains(secret) && !r.route.contains(secret),
                    "fuite de {secret:?} dans {r:?}"
                );
            }
        }
    }
}

/// Crée un dossier Claude Code synthétique avec un message humain, un sous-agent
/// (dont les tokens comptent mais pas le prompt utilisateur) et un jour hors
/// fenêtre (J-30).
///
/// Pour `generated_at = 2026-11-21T12:00:00Z` et `quota = 200_000, divisor = 10` :
/// - 2026-11-21 : 1 message humain, 1 réponse principale (100k in, 50k out, 900k cache_read)
///   et 1 réponse sous-agent (150k in, 50k out, 50k cache_write ; prompt sous-agent ignoré),
///   soit raw = 400_000, human_messages = 1, piloted = 200_000 + (400_000 - 200_000) / 10 = 220_000.
/// - 2026-10-22 (J-30) : hors fenêtre, ignoré malgré 1_000_000 tokens.
fn ecrire_claude_avec_sous_agent(racine: &Path) {
    let projet = racine.join("projects/demo-secret-proj");
    let sub = projet.join("sess-1/subagents");
    fs::create_dir_all(&sub).unwrap();

    let principal = [
        json!({
            "type": "user",
            "uuid": "u-main-1",
            "sessionId": "sess-1",
            "timestamp": "2026-11-21T09:00:00Z",
            "message": { "role": "user", "content": "SECRET_PROMPT_DO_NOT_LEAK" }
        }),
        json!({
            "type": "assistant",
            "requestId": "req-main-1",
            "timestamp": "2026-11-21T09:00:05Z",
            "message": {
                "id": "msg-main-1",
                "model": "claude-opus-4-5",
                "usage": {
                    "input_tokens": 100_000,
                    "output_tokens": 50_000,
                    "cache_read_input_tokens": 900_000,
                    "cache_creation_input_tokens": 0
                }
            }
        }),
        // Jour J-30 (hors fenêtre de 30 jours se terminant le 2026-11-21).
        json!({
            "type": "user",
            "uuid": "u-old-1",
            "sessionId": "sess-old",
            "timestamp": "2026-10-22T09:00:00Z",
            "message": { "role": "user", "content": "old" }
        }),
        json!({
            "type": "assistant",
            "requestId": "req-old-1",
            "timestamp": "2026-10-22T09:00:05Z",
            "message": {
                "id": "msg-old-1",
                "model": "claude-opus-4-5",
                "usage": { "input_tokens": 1_000_000, "output_tokens": 0 }
            }
        }),
    ]
    .iter()
    .map(|v| v.to_string() + "\n")
    .collect::<String>();
    fs::write(projet.join("sess-1.jsonl"), principal).unwrap();

    let sous_agent = [
        // Prompt dans subagents/ : ne doit PAS compter dans human_messages.
        json!({
            "type": "user",
            "uuid": "u-sub-1",
            "sessionId": "sess-1",
            "isSidechain": true,
            "timestamp": "2026-11-21T09:01:00Z",
            "message": { "role": "user", "content": "subagent task" }
        }),
        json!({
            "type": "assistant",
            "requestId": "req-sub-1",
            "isSidechain": true,
            "timestamp": "2026-11-21T09:01:05Z",
            "message": {
                "id": "msg-sub-1",
                "model": "claude-opus-4-5",
                "usage": {
                    "input_tokens": 150_000,
                    "output_tokens": 50_000,
                    "cache_read_input_tokens": 300_000,
                    "cache_creation_input_tokens": 50_000,
                    "output_tokens_details": { "thinking_tokens": 40_000 }
                }
            }
        }),
    ]
    .iter()
    .map(|v| v.to_string() + "\n")
    .collect::<String>();
    fs::write(sub.join("agent-1.jsonl"), sous_agent).unwrap();
}

/// Ajoute un cache Cursor local + base SQLite pour 2026-11-20 :
/// 1 message humain, raw = 1_000_000 (input 800k + output 100k + cache_write 100k ; cache_read 2M ignoré)
/// -> piloted = 200_000 + (1_000_000 - 200_000) / 10 = 280_000.
fn ecrire_cursor_local(dossier_donnees: &Path, dossier_cursor: &Path) {
    let id = sources::cursor::empreinte("ev-rank-1").to_string();
    let cache = json!({
        "evenements": {
            id: {
                "ms": 1795165230000i64, // 2026-11-20T09:00:30Z
                "modele": "composer-2",
                "entree": 800_000u64,
                "sortie": 100_000u64,
                "cache_lu": 2_000_000u64,
                "cache_ecrit": 100_000u64
            }
        }
    });
    fs::write(
        dossier_donnees.join("cursor.json"),
        serde_json::to_vec(&cache).unwrap(),
    )
    .unwrap();

    let globale = dossier_cursor.join("User/globalStorage");
    fs::create_dir_all(&globale).unwrap();
    let base = Connection::open(globale.join("state.vscdb")).unwrap();
    base.execute_batch(
        "CREATE TABLE cursorDiskKV (key TEXT PRIMARY KEY, value BLOB);
         INSERT INTO cursorDiskKV VALUES ('bubbleId:c:1',
           '{\"type\":1,\"createdAt\":\"2026-11-20T09:00:00.000Z\",\"text\":\"secret-cursor\"}');",
    )
    .unwrap();
}

fn lancer_avec_cursor(
    claude: &Path,
    cursor_dir: &Path,
    donnees: &Path,
    api_url: &str,
    cursor_url: &str,
    args: &[&str],
) -> Output {
    binaire()
        .args(args)
        .env("CLAUDE_CONFIG_DIR", claude)
        .env("MAXXER_CURSOR_DIR", cursor_dir)
        .env("MAXXER_CURSOR_URL", cursor_url)
        .env("CODEX_HOME", claude.join("sans-codex"))
        .env("GEMINI_CLI_HOME", claude.join("sans-gemini"))
        .env("HERMES_HOME", claude.join("sans-hermes"))
        .env("MAXXER_DATA_DIR", donnees)
        .env("MAXXER_API_URL", api_url)
        .output()
        .expect("lancement de maxxer")
}

#[test]
fn rank_local_sans_compte_cursor_et_sous_agents_et_aucune_fuite() {
    let claude = Temp::nouveau("rank-claude");
    let cursor_dir = Temp::nouveau("rank-cursor");
    let donnees = Temp::nouveau("rank-donnees");
    ecrire_claude_avec_sous_agent(&claude.0);
    ecrire_cursor_local(&donnees.0, &cursor_dir.0);

    // Même si un jeton et un state.json existent déjà, `rank` ne les envoie pas
    // et ne modifie rien sur disque.
    let secret_token = "tok_secret_never_send_12345";
    let secret_install = "11111111-2222-4333-8444-555555555555";
    fs::write(donnees.0.join("token"), secret_token).unwrap();
    let etat_initial = format!(
        r#"{{"state_version":1,"installation_id":"{secret_install}","next_seq":1,"last_sent":{{}}}}"#
    );
    fs::write(donnees.0.join("state.json"), &etat_initial).unwrap();

    // Total local attendu : 220_000 (Claude Code + sous-agent) + 280_000 (Cursor) = 500_000.
    // Histogramme : 500 joueurs au total :
    // - 11 au-dessus de la case 500_000 (case 1_000_000 : 10, case 2_000_000 : 1)
    // - 89 dans la case 500_000
    // - 400 dans la case 100_000
    // Rang estimé : 1 + 11 = #12 sur 501 (Top 3%, Diamond I : 501 -> Falcon #1, Apex #2..#6,
    // Diamond #7..#26 (20 places : I=7..12, II=13..19, III=20..26)).
    let corps = histogramme_json(
        "2026-11-21T12:00:00Z",
        &[
            (100_000, 400),
            (500_000, 89),
            (1_000_000, 10),
            (2_000_000, 1),
        ],
    );
    let api = Serveur::nouveau(move |r| match r.route.as_str() {
        "/api/v1/histogram" => Some((200, corps.clone())),
        _ => Some((404, String::new())),
    });
    let cursor_srv = Serveur::nouveau(|_| Some((500, String::new())));

    let sortie = lancer_avec_cursor(
        &claude.0,
        &cursor_dir.0,
        &donnees.0,
        &api.url,
        &cursor_srv.url,
        &["rank"],
    );
    assert!(sortie.status.success(), "{}", texte(&sortie.stderr));
    let out = texte(&sortie.stdout);
    assert!(
        out.contains("Estimated rank: #12 of 501 (Top 3%, Diamond I)"),
        "{out}"
    );
    assert!(out.contains("Piloted tokens: 500K"), "{out}");
    assert!(out.contains("Estimated from the last 30 days."), "{out}");
    assert!(out.contains("Nothing was sent."), "{out}");
    assert!(out.contains("maxxer login"), "{out}");

    // Preuve réseau : un seul GET vers /api/v1/histogram, aucun corps, aucun jeton,
    // aucun en-tête identifiant, aucune requête vers cursor.com.
    let recues = api.recues();
    assert_eq!(recues.len(), 1);
    assert_eq!(recues[0].route, "/api/v1/histogram");
    verifier_requetes_anonymes(
        &recues,
        &[
            secret_token,
            secret_install,
            "SECRET_PROMPT_DO_NOT_LEAK",
            "secret-cursor",
        ],
    );
    assert!(
        cursor_srv.recues().is_empty(),
        "rank ne contacte jamais cursor.com"
    );

    // Aucune écriture sur state.json ni outbox/.
    assert_eq!(
        fs::read_to_string(donnees.0.join("state.json")).unwrap(),
        etat_initial
    );
    assert!(!donnees.0.join("outbox").exists());
}

#[test]
fn rank_compare_devant_derriere_egalite_et_arobase() {
    let claude = Temp::nouveau("cmp-claude");
    let cursor_dir = Temp::nouveau("cmp-cursor");
    let donnees = Temp::nouveau("cmp-donnees");
    // 10 messages humains + 2_000_000 tokens bruts = 2_000_000 tokens pilotés.
    let projet = claude.0.join("projects/p");
    fs::create_dir_all(&projet).unwrap();
    let mut lignes = String::new();
    for i in 0..10 {
        lignes.push_str(&format!(
            "{}\n",
            json!({
                "type": "user",
                "uuid": format!("u-{i}"),
                "sessionId": "s",
                "timestamp": format!("2026-11-21T09:00:{i:02}Z"),
                "message": { "role": "user", "content": "hi" }
            })
        ));
    }
    lignes.push_str(&format!(
        "{}\n",
        json!({
            "type": "assistant",
            "requestId": "r1",
            "timestamp": "2026-11-21T09:05:00Z",
            "message": {
                "id": "m1",
                "model": "claude-opus-4-5",
                "usage": { "input_tokens": 1_500_000, "output_tokens": 500_000 }
            }
        })
    ));
    fs::write(projet.join("s.jsonl"), lignes).unwrap();

    let histo = histogramme_json("2026-11-21T12:00:00Z", &[(1_000_000, 9), (5_000_000, 1)]);
    let api = Serveur::nouveau(move |r| match r.route.as_str() {
        "/api/v1/histogram" => Some((200, histo.clone())),
        "/u/kevin/data" => Some((200, profil_json("Kevin", "ranked", 800_000))),
        "/u/alice/data" => Some((200, profil_json("alice", "ranked", 3_200_000))),
        "/u/sam/data" => Some((200, profil_json("sam", "ranked", 2_000_000))),
        _ => Some((404, String::new())),
    });
    let cursor_srv = Serveur::nouveau(|_| Some((500, String::new())));

    // Devant @kevin de 1.2M (avec @ en tête accepté).
    let sortie = lancer_avec_cursor(
        &claude.0,
        &cursor_dir.0,
        &donnees.0,
        &api.url,
        &cursor_srv.url,
        &["rank", "@kevin"],
    );
    assert!(sortie.status.success(), "{}", texte(&sortie.stderr));
    let out = texte(&sortie.stdout);
    assert!(
        out.contains("You beat @kevin by 1.2M piloted tokens."),
        "{out}"
    );
    assert!(out.contains("Estimated from the last 30 days."), "{out}");
    assert!(out.contains("Nothing was sent."), "{out}");

    // Derrière @alice de 1.2M.
    let sortie = lancer_avec_cursor(
        &claude.0,
        &cursor_dir.0,
        &donnees.0,
        &api.url,
        &cursor_srv.url,
        &["rank", "alice"],
    );
    assert!(sortie.status.success(), "{}", texte(&sortie.stderr));
    assert!(texte(&sortie.stdout).contains("1.2M behind @alice."));

    // Égalité avec @sam.
    let sortie = lancer_avec_cursor(
        &claude.0,
        &cursor_dir.0,
        &donnees.0,
        &api.url,
        &cursor_srv.url,
        &["rank", "sam"],
    );
    assert!(sortie.status.success(), "{}", texte(&sortie.stderr));
    assert!(texte(&sortie.stdout).contains("Tied with @sam on piloted tokens."));

    verifier_requetes_anonymes(&api.recues(), &[]);
}

#[test]
fn rank_tous_les_etats_limites_et_erreurs_sans_texte_serveur() {
    let claude = Temp::nouveau("edge-claude");
    let vide = Temp::nouveau("edge-vide");
    let donnees = Temp::nouveau("edge-donnees");
    ecrire_claude_avec_sous_agent(&claude.0);

    let piege = "INJECTED_SERVER_TEXT_999";
    let histo = histogramme_json("2026-11-21T12:00:00Z", &[(100_000, 5)]);
    let api = Serveur::nouveau(move |r| match r.route.as_str() {
        "/api/v1/histogram" => Some((200, histo.clone())),
        "/u/open-player/data" => Some((200, profil_json("open-player", "open", 9_000_000))),
        "/u/quiet/data" => Some((200, profil_json("quiet", "ranked", 0))),
        "/u/ghost/data" => Some((404, json!({ "error": piege }).to_string())),
        "/u/spoof/data" => Some((200, profil_json(piege, "ranked", 100))),
        _ => Some((500, piege.to_owned())),
    });

    // 1. Pseudo invalide : refusé avant tout appel réseau.
    for bad in [
        "../admin",
        "kevin?x=1",
        "a--b",
        "-kevin",
        "kevin-",
        "@@kevin",
    ] {
        let sortie = maxxer(&claude.0, &donnees.0, Some(&api.url), &["rank", "--", bad]);
        assert!(!sortie.status.success(), "{bad}");
        assert!(
            texte(&sortie.stderr).contains("Invalid handle"),
            "{bad}: {}",
            texte(&sortie.stderr)
        );
    }
    assert!(
        !maxxer(&claude.0, &donnees.0, Some(&api.url), &["rank", "-kevin"])
            .status
            .success()
    );
    assert!(
        api.recues().is_empty(),
        "aucune requête sur pseudo invalide"
    );

    // 2. Joueur inconnu (404) : message simple, aucun texte serveur.
    let sortie = maxxer(&claude.0, &donnees.0, Some(&api.url), &["rank", "ghost"]);
    assert!(!sortie.status.success());
    let err = texte(&sortie.stderr);
    assert!(err.contains("@ghost"), "{err}");
    assert!(!err.contains(piege), "texte serveur affiché : {err}");

    // 3. Joueur Open : ton neutre, ni rang ni comparaison.
    let sortie = maxxer(
        &claude.0,
        &donnees.0,
        Some(&api.url),
        &["rank", "open-player"],
    );
    assert!(sortie.status.success(), "{}", texte(&sortie.stderr));
    let out = texte(&sortie.stdout);
    assert!(out.contains("@open-player is on the Open board"), "{out}");
    assert!(!out.contains("behind @open-player") && !out.contains("beat @open-player"));
    assert!(!out.to_ascii_lowercase().contains("cheat"));

    // 4. Joueur cible sans données sur 30 jours.
    let sortie = maxxer(&claude.0, &donnees.0, Some(&api.url), &["rank", "quiet"]);
    assert!(sortie.status.success(), "{}", texte(&sortie.stderr));
    assert!(texte(&sortie.stdout).contains("@quiet has no ranked data in the last 30 days."));

    // 5. Visiteur sans données locales.
    let sortie = maxxer(&vide.0, &donnees.0, Some(&api.url), &["rank"]);
    assert!(sortie.status.success(), "{}", texte(&sortie.stderr));
    let out = texte(&sortie.stdout);
    assert!(
        out.contains("No local usage found in the last 30 days."),
        "{out}"
    );
    assert!(out.contains("Nothing was sent."), "{out}");

    // 6. Réponse falsifiée (pseudo incohérent / texte injecté) : rejetée sans afficher le texte serveur.
    let sortie = maxxer(&claude.0, &donnees.0, Some(&api.url), &["rank", "spoof"]);
    assert!(!sortie.status.success());
    let tout = texte(&sortie.stdout) + &texte(&sortie.stderr);
    assert!(!tout.contains(piege), "texte serveur affiché : {tout}");

    // 7. Hors ligne : message simple, jamais de panique.
    let sortie = maxxer(&claude.0, &donnees.0, Some("http://127.0.0.1:1"), &["rank"]);
    assert!(!sortie.status.success());
    assert!(texte(&sortie.stderr).contains("Could not reach the server"));

    // 8. Histogramme vide (`players = 0`) : message simple, pas de division par zéro.
    let vide_histo = histogramme_json("2026-11-21T12:00:00Z", &[]);
    let srv_vide = Serveur::nouveau(move |_| Some((200, vide_histo.clone())));
    let sortie = maxxer(&claude.0, &donnees.0, Some(&srv_vide.url), &["rank"]);
    assert!(sortie.status.success(), "{}", texte(&sortie.stderr));
    let out = texte(&sortie.stdout);
    assert!(
        out.contains("No ranked players on the leaderboard yet."),
        "{out}"
    );
    assert!(out.contains("Nothing was sent."), "{out}");

    // 9. Version de schéma ou de formule inconnue : message simple avec `maxxer update`.
    for corps in [
        json!({ "schema_version": 2, "message": piege }).to_string(),
        json!({
            "schema_version": 1,
            "formula": { "version": 2, "quota": 200_000, "divisor": 10 },
            "message": piege
        })
        .to_string(),
    ] {
        let srv = Serveur::nouveau(move |_| Some((200, corps.clone())));
        let sortie = maxxer(&claude.0, &donnees.0, Some(&srv.url), &["rank"]);
        assert!(!sortie.status.success());
        let err = texte(&sortie.stderr);
        assert!(err.contains("maxxer update"), "{err}");
        assert!(!err.contains(piege), "texte serveur affiché : {err}");
    }
}

#[test]
fn rank_deja_inscrit_sans_plus_un_et_sans_ecriture() {
    let claude = Temp::nouveau("rank-inscrit-claude");
    let donnees = Temp::nouveau("rank-inscrit-donnees");
    ecrire_claude_avec_sous_agent(&claude.0);

    // Total local : 220_000 (Claude Code + sous-agent).
    // Histogramme : 500 joueurs -> 11 au-dessus de la case 200_000 (10 dans 1M, 1 dans 2M),
    // 89 dans 200_000, 400 dans 100_000. Déjà inscrit : #12 of 500 (pas 501).
    let corps = histogramme_json(
        "2026-11-21T12:00:00Z",
        &[
            (100_000, 400),
            (200_000, 89),
            (1_000_000, 10),
            (2_000_000, 1),
        ],
    );
    let api = Serveur::nouveau(move |r| match r.route.as_str() {
        "/api/v1/histogram" => Some((200, corps.clone())),
        _ => Some((404, String::new())),
    });

    // Sans outbox/1.json : l'envoi seq=1 a déjà été accepté (pas de trousseau lu).
    let etat_initial = format!(
        r#"{{"state_version":1,"installation_id":"11111111-2222-4333-8444-555555555555","serveur":"{}","next_seq":2,"last_sent":{{}}}}"#,
        api.url
    );
    fs::write(donnees.0.join("state.json"), &etat_initial).unwrap();

    let sortie = maxxer(&claude.0, &donnees.0, Some(&api.url), &["rank"]);
    assert!(sortie.status.success(), "{}", texte(&sortie.stderr));
    let out = texte(&sortie.stdout);
    assert!(out.contains("Estimated rank: #12 of 500"), "{out}");
    assert!(
        out.lines().last() == Some("Next step: run maxxer sync to update your rank."),
        "{out}"
    );
    assert!(!out.contains("maxxer login"), "{out}");
    assert_eq!(
        fs::read_to_string(donnees.0.join("state.json")).unwrap(),
        etat_initial
    );
    verifier_requetes_anonymes(&api.recues(), &[]);

    // Si outbox/1.json est encore en attente, rien n'a été accepté : +1 et maxxer login.
    fs::create_dir_all(donnees.0.join("outbox")).unwrap();
    fs::write(donnees.0.join("outbox/1.json"), "{}").unwrap();
    let sortie = maxxer(&claude.0, &donnees.0, Some(&api.url), &["rank"]);
    assert!(sortie.status.success(), "{}", texte(&sortie.stderr));
    let out = texte(&sortie.stdout);
    assert!(out.contains("Estimated rank: #12 of 501"), "{out}");
    assert!(
        out.lines().last() == Some("Next step: run maxxer login to claim your spot."),
        "{out}"
    );
}

#[test]
fn rank_deja_inscrit_borne_au_total_et_histogramme_vide() {
    let claude = Temp::nouveau("rank-borne-claude");
    let donnees = Temp::nouveau("rank-borne-donnees");
    ecrire_claude_avec_sous_agent(&claude.0);

    // Tous les 10 joueurs sont au-dessus du total local (220_000) :
    // rang brut = 11, borné au total = 10 -> #10 of 10.
    let histo = histogramme_json("2026-11-21T12:00:00Z", &[(1_000_000, 10)]);
    let api = Serveur::nouveau(move |_| Some((200, histo.clone())));
    let etat = format!(
        r#"{{"state_version":1,"serveur":"{}","next_seq":2,"last_sent":{{}}}}"#,
        api.url
    );
    fs::write(donnees.0.join("state.json"), &etat).unwrap();

    let sortie = maxxer(&claude.0, &donnees.0, Some(&api.url), &["rank"]);
    assert!(sortie.status.success(), "{}", texte(&sortie.stderr));
    let out = texte(&sortie.stdout);
    assert!(out.contains("Estimated rank: #10 of 10 (Bronze)"), "{out}");
    assert!(
        out.lines().last() == Some("Next step: run maxxer sync to update your rank."),
        "{out}"
    );

    // Histogramme vide (players = 0) : jamais de panique, message sync conservé.
    let histo_vide = histogramme_json("2026-11-21T12:00:00Z", &[]);
    let api_vide = Serveur::nouveau(move |_| Some((200, histo_vide.clone())));
    let etat_vide = format!(
        r#"{{"state_version":1,"serveur":"{}","next_seq":2,"last_sent":{{}}}}"#,
        api_vide.url
    );
    fs::write(donnees.0.join("state.json"), &etat_vide).unwrap();

    let sortie = maxxer(&claude.0, &donnees.0, Some(&api_vide.url), &["rank"]);
    assert!(sortie.status.success(), "{}", texte(&sortie.stderr));
    let out = texte(&sortie.stdout);
    assert!(
        out.contains("No ranked players on the leaderboard yet."),
        "{out}"
    );
    assert!(
        out.lines().last() == Some("Next step: run maxxer sync to update your rank."),
        "{out}"
    );
}

#[test]
fn aide_et_accueil_mentionnent_rank_en_une_ligne() {
    let claude = Temp::nouveau("help-claude");
    let donnees = Temp::nouveau("help-donnees");

    let accueil = maxxer(&claude.0, &donnees.0, None, &[]);
    assert!(accueil.status.success());
    let texte_accueil = texte(&accueil.stdout);
    let lignes: Vec<&str> = texte_accueil
        .lines()
        .filter(|l| l.contains("maxxer rank"))
        .collect();
    assert_eq!(lignes.len(), 1, "accueil : {texte_accueil}");

    let aide = maxxer(&claude.0, &donnees.0, None, &["--help"]);
    assert!(aide.status.success());
    let out = texte(&aide.stdout);
    let rank_lines: Vec<&str> = out
        .lines()
        .filter(|l| l.trim_start().starts_with("rank "))
        .collect();
    assert_eq!(rank_lines.len(), 1, "aide : {out}");
}

#[test]
fn rank_sur_son_propre_pseudo_ne_compare_pas() {
    let claude = Temp::nouveau("rank-moi-claude");
    let donnees = Temp::nouveau("rank-moi-donnees");
    ecrire_claude_avec_sous_agent(&claude.0);
    // Un profil demandé répondrait 404 : la commande échouerait.
    let histo = histogramme_json("2026-11-21T12:00:00Z", &[(100, 1)]);
    let api =
        Serveur::nouveau(move |r| (r.route == "/api/v1/histogram").then(|| (200, histo.clone())));
    fs::write(
        donnees.0.join("state.json"),
        format!(
            r#"{{"state_version":1,"serveur":"{}","pseudo":"Kevin","next_seq":2,"last_sent":{{}}}}"#,
            api.url
        ),
    )
    .unwrap();
    let sortie = maxxer(&claude.0, &donnees.0, Some(&api.url), &["rank", "@kevin"]);
    assert!(sortie.status.success(), "{}", texte(&sortie.stderr));
    let out = texte(&sortie.stdout);
    assert!(
        out.contains(&format!("@kevin is you. See your rank: {}/me", api.url)),
        "{out}"
    );
    assert!(!out.contains("beat") && !out.contains("behind"), "{out}");
    assert!(
        out.contains("Estimated rank: #1 of 1 (The Falcon)"),
        "{out}"
    );
}

/// Après une synchro, `rank` reprend ses chiffres sans relire l'historique ;
/// `--fresh`, un cache trop vieux ou d'autres dossiers font tout relire.
#[test]
fn rank_reprend_la_derniere_synchro() {
    let donnees = Temp::nouveau("rank-cache");
    let claude = Temp::nouveau("rank-cache-claude");
    ecrire_claude_avec_sous_agent(&claude.0);
    let s = Serveur::nouveau(|r| {
        Some((
            200,
            if r.methode == "POST" {
                let envoi: Value = serde_json::from_slice(&r.corps).unwrap();
                json!({ "accepted_seq": envoi["seq"] }).to_string()
            } else {
                histogramme_json("2026-11-21T12:00:00Z", &[(0, 1)])
            },
        ))
    });
    fs::write(donnees.0.join("token"), "jeton").unwrap();
    fs::write(
        donnees.0.join("state.json"),
        json!({ "state_version": 1, "serveur": s.url }).to_string(),
    )
    .unwrap();
    let lancer = |dossier: &Path, args: &[&str]| {
        let sortie = maxxer(dossier, &donnees.0, Some(&s.url), args);
        assert!(sortie.status.success(), "{}", texte(&sortie.stderr));
        (texte(&sortie.stdout), texte(&sortie.stderr))
    };
    let compte = |sortie: &str| sortie.contains("Piloted tokens: 220K");
    lancer(&claude.0, &["sync"]);
    let cache = donnees.0.join("derniers-releves.json");
    let ecrit = fs::read(&cache).unwrap();
    assert!(!texte(&ecrit).contains("SECRET_PROMPT"));

    // L'historique a disparu : seul le cache peut encore donner ce total.
    fs::remove_dir_all(claude.0.join("projects")).unwrap();
    let (out, err) = lancer(&claude.0, &["rank"]);
    assert!(
        compte(&out) && err.contains("Using your last sync, just now."),
        "{out}{err}"
    );
    let (out, err) = lancer(&claude.0, &["rank", "--fresh"]);
    assert!(!compte(&out) && !err.contains("last sync"), "{out}{err}");
    let ailleurs = Temp::nouveau("rank-cache-ailleurs");
    assert!(!compte(&lancer(&ailleurs.0, &["rank"]).0));
    assert_eq!(fs::read(&cache).unwrap(), ecrit, "rank n'écrit jamais");

    let vieux = std::time::SystemTime::now() - std::time::Duration::from_secs(91 * 60);
    fs::File::options()
        .write(true)
        .open(&cache)
        .unwrap()
        .set_modified(vieux)
        .unwrap();
    assert!(!compte(&lancer(&claude.0, &["rank"]).0));
}
