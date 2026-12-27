//! Tests du parser Codex sur des rollouts synthétiques (story 1.2).

use std::fs;
use std::path::PathBuf;

use releve::{Outil, PlanSource, Releve};
use sources::codex::{self, Emplacements, empreinte};

struct Temp(PathBuf);

impl Temp {
    fn nouveau(nom: &str) -> Self {
        let d = std::env::temp_dir().join(format!("maxxer-codex-{nom}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(d.join("sessions/2026/11/20")).unwrap();
        fs::create_dir_all(d.join("archived_sessions")).unwrap();
        Temp(d)
    }

    fn ecrire(&self, chemin: &str, lignes: &[String]) {
        let texte = lignes.join("\n") + "\n";
        let octets = if chemin.ends_with(".zst") {
            zstd::stream::encode_all(texte.as_bytes(), 0).unwrap()
        } else {
            texte.into_bytes()
        };
        fs::write(self.0.join(chemin), octets).unwrap();
    }

    fn lire(&self) -> Vec<Releve> {
        codex::lire(&Emplacements {
            racines: vec![self.0.clone()],
        })
        .unwrap()
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn ligne(quand: &str, genre: &str, charge: &str) -> String {
    format!(r#"{{"timestamp":"{quand}","type":"{genre}","payload":{charge}}}"#)
}

fn meta(quand: &str, id: &str, extra: &str) -> String {
    ligne(
        quand,
        "session_meta",
        &format!(r#"{{"id":"{id}","cli_version":"0.80.0"{extra}}}"#),
    )
}

fn contexte(quand: &str) -> String {
    ligne(quand, "turn_context", r#"{"model":"gpt-5-codex"}"#)
}

fn humain(quand: &str) -> String {
    ligne(
        quand,
        "event_msg",
        r#"{"type":"user_message","message":"secret"}"#,
    )
}

/// `total` et `dernier` : (entrée, cache, sortie, réflexion).
fn jetons(quand: &str, total: [u64; 4], dernier: [u64; 4]) -> String {
    let u = |[e, c, s, r]: [u64; 4]| {
        format!(
            r#"{{"input_tokens":{e},"cached_input_tokens":{c},"output_tokens":{s},"reasoning_output_tokens":{r},"total_tokens":{}}}"#,
            e + s
        )
    };
    ligne(
        quand,
        "event_msg",
        &format!(
            r#"{{"type":"token_count","info":{{"total_token_usage":{},"last_token_usage":{}}},"rate_limits":{{"primary":{{"used_percent":12.5,"window_minutes":300,"resets_at":1795170000}},"secondary":null,"plan_type":"plus"}}}}"#,
            u(total),
            u(dernier)
        ),
    )
}

fn parente(q: [&str; 6]) -> Vec<String> {
    vec![
        meta(q[0], "parente", ""),
        contexte(q[1]),
        humain(q[2]),
        jetons(q[3], [100, 40, 10, 2], [100, 40, 10, 2]),
        // Répétition sans nouveauté : ne compte pas.
        jetons(q[3], [100, 40, 10, 2], [100, 40, 10, 2]),
        humain(q[4]),
        jetons(q[5], [300, 140, 30, 5], [200, 100, 20, 3]),
    ]
}

const DATES: [&str; 6] = [
    "2026-11-20T09:00:00.000Z",
    "2026-11-20T09:00:01.000Z",
    "2026-11-20T09:00:02.000Z",
    "2026-11-20T09:00:10.000Z",
    "2026-11-20T09:05:00.000Z",
    "2026-11-20T09:05:09.000Z",
];

fn compteurs(r: &Releve) -> (u64, u64, u64, u64, u32) {
    let m = &r.models[0];
    assert_eq!(m.model.as_str(), "gpt-5-codex");
    (
        m.input_tokens,
        m.output_tokens,
        m.cache_read_tokens,
        m.reasoning_tokens,
        m.assistant_messages,
    )
}

#[test]
fn deltas_du_cumul_limites_et_plan() {
    let t = Temp::nouveau("deltas");
    t.ecrire("sessions/2026/11/20/rollout-a.jsonl", &parente(DATES));
    let r = t.lire();
    assert_eq!(r.len(), 1);
    assert_eq!(r[0].tool, Outil::Codex);
    // Entrée hors cache : 300 − 140.
    assert_eq!(compteurs(&r[0]), (160, 30, 140, 5, 2));
    assert_eq!((r[0].human_messages, r[0].subagent_messages), (2, 0));
    assert_eq!(r[0].tool_versions[0].as_str(), "0.80.0");
    assert!(r[0].fingerprints.new.contains(&empreinte("parente", 110)));
    let plan = r[0].plan.as_ref().unwrap();
    assert_eq!(plan.source, PlanSource::CodexRateLimits);
    assert_eq!(plan.value.as_str(), "plus");
    let fenetre = r[0].rate_limits.as_ref().unwrap();
    assert_eq!(fenetre.primary.as_ref().unwrap().window_minutes, 300);
    assert!(fenetre.secondary.is_none());
}

#[test]
fn fork_compresse_et_archive_comptes_une_fois() {
    let t = Temp::nouveau("fork");
    t.ecrire("sessions/2026/11/20/rollout-a.jsonl.zst", &parente(DATES));
    // La même session aussi dans les archives.
    t.ecrire("archived_sessions/rollout-a.jsonl", &parente(DATES));
    // Un fork recopie la parente à la date de la copie, puis continue.
    let mut fork = vec![meta(
        "2026-11-21T08:00:00.000Z",
        "fork",
        r#","forked_from_id":"parente""#,
    )];
    fork.extend(parente(["2026-11-21T08:00:00.000Z"; 6]));
    fork.push(humain("2026-11-21T08:01:00.000Z"));
    fork.push(jetons(
        "2026-11-21T08:01:30.000Z",
        [350, 150, 45, 5],
        [50, 10, 15, 0],
    ));
    t.ecrire("sessions/2026/11/20/rollout-b.jsonl", &fork);

    let r = t.lire();
    assert_eq!(r.len(), 2);
    assert_eq!(compteurs(&r[0]), (160, 30, 140, 5, 2));
    assert_eq!(r[0].human_messages, 2);
    assert_eq!(compteurs(&r[1]), (40, 15, 10, 0, 1));
    assert_eq!(r[1].human_messages, 1);
}

#[test]
fn sous_agent_sans_message_humain_et_lignes_abimees() {
    let t = Temp::nouveau("agent");
    t.ecrire(
        "sessions/2026/11/20/rollout-c.jsonl",
        &[
            meta(
                DATES[0],
                "agent",
                r#","source":{"subagent":{"thread_spawn":{"parent_thread_id":"x","depth":1}}}"#,
            ),
            contexte(DATES[1]),
            humain(DATES[2]),
            "pas du json".to_owned(),
            // Premier événement avec un cumul hérité : seul le dernier compte.
            jetons(DATES[3], [900, 0, 90, 0], [10, 0, 5, 0]),
        ],
    );
    let r = t.lire();
    assert_eq!(compteurs(&r[0]), (10, 5, 0, 0, 1));
    assert_eq!((r[0].human_messages, r[0].subagent_messages), (0, 1));
    assert_eq!(r[0].parser.lines_skipped, 1);
}

#[test]
fn sans_codex() {
    let e = Emplacements {
        racines: vec![PathBuf::from("/nulle/part")],
    };
    assert!(!e.existe());
    assert!(codex::lire(&e).unwrap().is_empty());
}

#[test]
fn premiere_ligne_corrompue_sans_jour_fantome() {
    let t = Temp::nouveau("premiere-corrompue");
    let chemin = t.0.join("sessions/2026/11/20/rollout-corrompu.jsonl");
    let mut octets = Vec::new();
    octets.extend_from_slice(b"{pas du json\n");
    octets.extend_from_slice(b"\xff\xfe\xfd\n");
    octets.extend_from_slice(
        br#"{"type":"session_meta","payload":{"id":"sans-date-meta","cli_version":"0.80.0"}}"#,
    );
    octets.push(b'\n');
    octets.extend_from_slice(contexte(DATES[1]).as_bytes());
    octets.push(b'\n');
    octets.extend_from_slice(jetons(DATES[3], [100, 40, 10, 2], [100, 40, 10, 2]).as_bytes());
    octets.push(b'\n');
    fs::write(&chemin, &octets).unwrap();

    let r = t.lire();
    // Aucun jour fantôme à la date de modification du fichier.
    assert_eq!(r.len(), 1);
    assert_eq!(r[0].day.as_str(), "2026-11-20");
    assert_eq!(compteurs(&r[0]), (60, 10, 40, 2, 1));
    assert_eq!(
        (
            r[0].parser.files_read,
            r[0].parser.lines_parsed,
            r[0].parser.lines_skipped
        ),
        (1, 3, 2)
    );
    assert_eq!(r[0].tool_versions[0].as_str(), "0.80.0");
    assert!(
        r[0].fingerprints
            .new
            .contains(&empreinte("sans-date-meta", 110))
    );
}

#[test]
fn fichier_sans_aucune_date_ne_produit_rien() {
    let t = Temp::nouveau("sans-date");
    t.ecrire(
        "sessions/2026/11/20/rollout-sans-date.jsonl",
        &[
            "pas du json".to_owned(),
            r#"{"type":"session_meta","payload":{"id":"vide","cli_version":"0.80.0"}}"#.to_owned(),
            r#"{"type":"event_msg","payload":{"type":"token_count"}}"#.to_owned(),
        ],
    );
    // Archive zst abîmée avant toute date : ne crée pas non plus de jour fantôme.
    fs::write(
        t.0.join("sessions/2026/11/20/rollout-casse.jsonl.zst"),
        b"pas un flux zstd valide",
    )
    .unwrap();
    assert!(t.lire().is_empty());
}

#[test]
fn ligne_geante_valide_de_plusieurs_mo() {
    let t = Temp::nouveau("geante");
    let gros = "x".repeat(4 * 1024 * 1024);
    t.ecrire(
        "sessions/2026/11/20/rollout-geante.jsonl",
        &[
            meta(DATES[0], "geante", ""),
            contexte(DATES[1]),
            format!(
                r#"{{"timestamp":"{}","type":"response_item","payload":{{"type":"function_call_output","output":"{gros}"}}}}"#,
                DATES[2]
            ),
            jetons(DATES[3], [50, 10, 20, 0], [50, 10, 20, 0]),
        ],
    );
    let r = t.lire();
    assert_eq!(r.len(), 1);
    assert_eq!(compteurs(&r[0]), (40, 20, 10, 0, 1));
    assert_eq!(
        (r[0].parser.lines_parsed, r[0].parser.lines_skipped),
        (4, 0)
    );
}

#[test]
fn ligne_depassant_plafond_et_sans_fin_en_clair_et_zst() {
    use std::io::Write;
    let t = Temp::nouveau("plafond");
    let bloc = vec![b'a'; 1024 * 1024];
    let debut = format!("{}\n{}\n", meta(DATES[0], "p", ""), contexte(DATES[1]));
    let fin = format!("{}\n", jetons(DATES[3], [80, 20, 10, 0], [80, 20, 10, 0]));

    // 1. En clair : ligne > 64 Mio terminée par '\n', puis ligne valide.
    let clair = t.0.join("sessions/2026/11/20/rollout-clair.jsonl");
    {
        let mut f = std::io::BufWriter::new(fs::File::create(&clair).unwrap());
        f.write_all(debut.as_bytes()).unwrap();
        for _ in 0..65 {
            f.write_all(&bloc).unwrap();
        }
        f.write_all(b"\n").unwrap();
        f.write_all(fin.as_bytes()).unwrap();
    }
    let r = t.lire();
    assert_eq!(r.len(), 1);
    assert_eq!(compteurs(&r[0]), (60, 10, 20, 0, 1));
    assert_eq!(
        (r[0].parser.lines_parsed, r[0].parser.lines_skipped),
        (3, 1)
    );

    // 2. En clair : ligne sans fin (> 64 Mio sans '\n').
    {
        let mut f = std::io::BufWriter::new(fs::File::create(&clair).unwrap());
        f.write_all(debut.as_bytes()).unwrap();
        f.write_all(fin.as_bytes()).unwrap();
        for _ in 0..65 {
            f.write_all(&bloc).unwrap();
        }
    }
    let r = t.lire();
    assert_eq!(r.len(), 1);
    assert_eq!(compteurs(&r[0]), (60, 10, 20, 0, 1));
    assert_eq!(
        (r[0].parser.lines_parsed, r[0].parser.lines_skipped),
        (3, 1)
    );
    fs::remove_file(&clair).unwrap();

    // 3. Compressé .zst : ligne > 64 Mio décompressée + suite valide.
    let zst = t.0.join("sessions/2026/11/20/rollout-zst.jsonl.zst");
    {
        let mut enc = zstd::stream::write::Encoder::new(fs::File::create(&zst).unwrap(), 1)
            .unwrap()
            .auto_finish();
        enc.write_all(debut.as_bytes()).unwrap();
        for _ in 0..65 {
            enc.write_all(&bloc).unwrap();
        }
        enc.write_all(b"\n").unwrap();
        enc.write_all(fin.as_bytes()).unwrap();
    }
    let r = t.lire();
    assert_eq!(r.len(), 1);
    assert_eq!(compteurs(&r[0]), (60, 10, 20, 0, 1));
    assert_eq!(
        (r[0].parser.lines_parsed, r[0].parser.lines_skipped),
        (3, 1)
    );

    // 4. Compressé .zst : ligne sans fin (> 64 Mio décompressée sans '\n').
    {
        let mut enc = zstd::stream::write::Encoder::new(fs::File::create(&zst).unwrap(), 1)
            .unwrap()
            .auto_finish();
        enc.write_all(debut.as_bytes()).unwrap();
        enc.write_all(fin.as_bytes()).unwrap();
        for _ in 0..65 {
            enc.write_all(&bloc).unwrap();
        }
    }
    let r = t.lire();
    assert_eq!(r.len(), 1);
    assert_eq!(compteurs(&r[0]), (60, 10, 20, 0, 1));
    assert_eq!(
        (r[0].parser.lines_parsed, r[0].parser.lines_skipped),
        (3, 1)
    );

    // 5. Compressé .zst tronqué après une ligne datée : garde ce qui a été lu.
    let mut tronc = zstd::stream::encode_all(format!("{debut}{fin}").as_bytes(), 1).unwrap();
    tronc.extend_from_slice(b"octets-corrompus-apres-trame");
    fs::write(&zst, &tronc).unwrap();
    let r = t.lire();
    assert_eq!(r.len(), 1);
    assert_eq!(r[0].day.as_str(), "2026-11-20");
    assert_eq!(compteurs(&r[0]), (60, 10, 20, 0, 1));
    assert_eq!(r[0].parser.lines_skipped, 1);
}

/// Comme dans les tests de Codex : les 100 tokens d'entrée contiennent déjà les
/// 40 relus du cache et les 55 qui y sont écrits.
#[test]
fn les_ecritures_de_cache_sont_dans_l_entree() {
    let t = Temp::nouveau("ecritures");
    let usage = r#"{"input_tokens":100,"cached_input_tokens":40,"cache_write_input_tokens":55,"output_tokens":10,"reasoning_output_tokens":5,"total_tokens":110}"#;
    t.ecrire(
        "sessions/2026/11/20/rollout-e.jsonl",
        &[
            meta("2026-11-20T09:00:00Z", "e", ""),
            contexte("2026-11-20T09:00:01Z"),
            ligne(
                "2026-11-20T09:00:02Z",
                "event_msg",
                &format!(
                    r#"{{"type":"token_count","info":{{"total_token_usage":{usage},"last_token_usage":{usage}}}}}"#
                ),
            ),
        ],
    );
    let m = &t.lire()[0].models[0];
    assert_eq!(
        (
            m.input_tokens,
            m.cache_read_tokens,
            m.cache_write_tokens,
            m.output_tokens
        ),
        (5, 40, 55, 10)
    );
}
