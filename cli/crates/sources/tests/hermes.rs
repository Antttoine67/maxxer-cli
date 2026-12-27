//! Tests du parser Hermes : une vraie base réduite, puis des bases synthétiques.

use std::fs;
use std::path::{Path, PathBuf};

use releve::{Outil, Releve};
use rusqlite::{Connection, params};
use sources::hermes::{Emplacements, Repartition, empreinte, lire};

const REELLE: &str = include_str!("fixtures/hermes/reelle.sql");
/// 2026-12-20T12:00:00Z.
const MIDI: f64 = 1_797_768_000.0;
const JOUR: f64 = 86_400.0;

struct Dossier(PathBuf);

impl Dossier {
    fn nouveau(nom: &str) -> Self {
        let d = std::env::temp_dir().join(format!("maxxer-hermes-{}-{nom}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        Dossier(d)
    }
}

impl Drop for Dossier {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Base vide au schéma de la vraie.
fn base(dossier: &Path) -> Connection {
    fs::create_dir_all(dossier).unwrap();
    let b = Connection::open(dossier.join("state.db")).unwrap();
    for l in REELLE.lines().filter(|l| l.starts_with("CREATE")) {
        b.execute_batch(l).unwrap();
    }
    b
}

fn session(b: &Connection, id: &str, source: &str, creation: Option<&str>, parent: Option<&str>) {
    b.execute(
        "INSERT INTO sessions VALUES (?1, ?2, ?3, ?4, '{}')",
        params![id, source, creation, parent],
    )
    .unwrap();
}

/// Remplace les cumuls d'une session, comme Hermes après chaque appel.
fn cumul(b: &Connection, id: &str, modele: &str, appels: i64, entree: i64, dates: (f64, f64)) {
    b.execute(
        "DELETE FROM session_model_usage WHERE session_id = ?1 AND model = ?2",
        [id, modele],
    )
    .unwrap();
    b.execute(
        "INSERT INTO session_model_usage VALUES (?1, ?2, '', '', ?3, ?4, 0, 0, 0, 0, ?5, ?6)",
        params![id, modele, appels, entree, dates.0, dates.1],
    )
    .unwrap();
}

fn message(b: &Connection, id: &str, role: &str, date: f64, uid: &str, genre: Option<&str>) {
    b.execute(
        "INSERT INTO messages VALUES (NULL, ?1, ?2, ?3, ?4, ?5, NULL, 0)",
        params![id, role, date, uid, genre],
    )
    .unwrap();
}

fn lire_dossier(d: &Dossier, r: &mut Repartition) -> Vec<Releve> {
    lire(&Emplacements::sous(std::slice::from_ref(&d.0)), r).unwrap()
}

fn entrees(releves: &[Releve]) -> Vec<(&str, u64)> {
    releves
        .iter()
        .map(|r| {
            let total = r.models.iter().map(|m| m.input_tokens).sum();
            (r.day.as_str(), total)
        })
        .collect()
}

#[test]
fn vraie_base_branche_sous_agent_et_question_unique() {
    let d = Dossier::nouveau("reelle");
    Connection::open(d.0.join("state.db"))
        .unwrap()
        .execute_batch(REELLE)
        .unwrap();
    let r = lire_dossier(&d, &mut Repartition::default());
    assert_eq!(r.len(), 1);
    let r = &r[0];
    assert_eq!((r.tool, r.day.as_str()), (Outil::Hermes, "2026-12-23"));
    // Conversation (4 appels), sous-agent (1), branche (1) ; ni la question
    // `oneshot`, ni le titre automatique, ni les messages recopiés par la branche.
    let m = r.models.iter().fold([0; 5], |mut t, m| {
        for (t, n) in t.iter_mut().zip([
            m.input_tokens,
            m.output_tokens,
            m.cache_read_tokens,
            m.cache_write_tokens,
            m.reasoning_tokens,
        ]) {
            *t += n;
        }
        t
    });
    assert_eq!(m, [2400, 300, 3600, 0, 120]);
    assert_eq!((r.assistant_messages, r.subagent_messages), (6, 1));
    // « bonjour deux », la délégation, « apres la branche ».
    assert_eq!(r.human_messages, 3);
    assert_eq!(r.fingerprints.new.len(), 6);
}

#[test]
fn un_jour_deja_compte_ne_bouge_plus() {
    let d = Dossier::nouveau("jours");
    let b = base(&d.0);
    session(&b, "s", "cli", None, None);
    message(&b, "s", "user", MIDI, "u1", None);
    message(&b, "s", "assistant", MIDI + 1.0, "a1", None);
    cumul(&b, "s", "claude-opus-4.6", 1, 1000, (MIDI, MIDI + 1.0));
    let mut suivi = Repartition::default();
    let premiere = lire_dossier(&d, &mut suivi);
    assert_eq!(entrees(&premiere), [("2026-12-20", 1000)]);

    // Le lendemain, la même session consomme beaucoup plus.
    let demain = MIDI + JOUR;
    message(&b, "s", "assistant", demain, "a2", None);
    cumul(&b, "s", "claude-opus-4.6", 2, 50_000, (MIDI, demain));
    let attendu = [("2026-12-20", 1000), ("2026-12-21", 49_000)];
    assert_eq!(entrees(&lire_dossier(&d, &mut suivi)), attendu);
    // Relire sans rien de nouveau ne change rien, même après un passage par le disque.
    let mut relu: Repartition =
        serde_json::from_slice(&serde_json::to_vec(&suivi).unwrap()).unwrap();
    assert_eq!(entrees(&lire_dossier(&d, &mut relu)), attendu);
    assert_eq!(relu, suivi);
}

#[test]
fn premiere_lecture_repartie_selon_les_reponses_sans_perte() {
    let d = Dossier::nouveau("premiere");
    let b = base(&d.0);
    session(&b, "s", "tui", None, None);
    for (i, jour) in [0.0, 0.0, 2.0].iter().enumerate() {
        message(
            &b,
            "s",
            "assistant",
            MIDI + jour * JOUR,
            &format!("a{i}"),
            None,
        );
    }
    cumul(&b, "s", "gpt-5.5", 3, 1000, (MIDI, MIDI + 2.0 * JOUR));
    assert_eq!(
        entrees(&lire_dossier(&d, &mut Repartition::default())),
        [("2026-12-20", 666), ("2026-12-22", 334)]
    );
    // Totaux d'avant les compteurs par modèle : une seule date, celle du début.
    cumul(&b, "s", "gpt-5.5", 3, 1000, (MIDI, MIDI));
    assert_eq!(
        entrees(&lire_dossier(&d, &mut Repartition::default())),
        [("2026-12-20", 666), ("2026-12-22", 334)]
    );
}

#[test]
fn seules_les_conversations_suivies_comptent() {
    let d = Dossier::nouveau("surfaces");
    let b = base(&d.0);
    for (i, (source, creation, parent)) in [
        ("cli", None, None),
        ("local", Some("gui"), None),
        ("acp", Some("acp"), None),
        // À partir d'ici, rien ne compte.
        ("telegram", Some("telegram"), None),
        ("telegram", Some("cli"), None),
        ("cron", None, None),
        ("oneshot", Some("oneshot"), None),
        ("local", None, None),
        ("claude", None, None),
        ("subagent", Some("subagent"), Some("s3")),
        ("subagent", None, Some("disparue")),
        ("subagent", None, Some("s11")),
    ]
    .into_iter()
    .enumerate()
    {
        let id = format!("s{i}");
        session(&b, &id, source, creation, parent);
        cumul(&b, &id, "gpt-5.5", 1, 1, (MIDI, MIDI));
        message(&b, &id, "user", MIDI, &format!("u{i}"), None);
    }
    // Codex dans Hermes : déjà lu chez Codex, même quand le fil a été remis à zéro.
    session(&b, "codex", "cli", None, None);
    b.execute_batch(
        "UPDATE sessions SET model_config = '{\"codex_thread_id\": null}' WHERE id = 'codex'",
    )
    .unwrap();
    cumul(&b, "codex", "gpt-5.5", 1, 1, (MIDI, MIDI));
    let r = lire_dossier(&d, &mut Repartition::default());
    assert_eq!(entrees(&r), [("2026-12-20", 3)]);
    assert_eq!(r[0].human_messages, 3);
}

#[test]
fn messages_humains_et_modeles() {
    let d = Dossier::nouveau("messages");
    let b = base(&d.0);
    session(&b, "s", "cli", None, None);
    message(&b, "s", "user", MIDI, "u1", None);
    message(&b, "s", "user", MIDI + 5.0, "u2", Some("steer"));
    message(&b, "s", "user", MIDI + 6.0, "u3", Some("hidden"));
    b.execute(
        "INSERT INTO messages VALUES (NULL, 's', 'user', ?1, 'u4', NULL, '{\"presentation\": \"notice\"}', 0),
                                     (NULL, 's', 'user', ?1, 'u5', NULL, NULL, 1)",
        [MIDI + 7.0],
    )
    .unwrap();
    // Deux modèles : chaque réponse va à celui qui tournait à ce moment.
    message(&b, "s", "assistant", MIDI + 10.0, "a1", None);
    message(&b, "s", "assistant", MIDI + 100.0, "a2", None);
    message(&b, "s", "assistant", MIDI + 110.0, "a3", None);
    let opus = "anthropic/claude-opus-4.6:thinking";
    cumul(&b, "s", opus, 1, 10, (MIDI + 10.0, MIDI + 10.0));
    cumul(
        &b,
        "s",
        "openai/gpt-5.5",
        2,
        20,
        (MIDI + 100.0, MIDI + 110.0),
    );
    let r = lire_dossier(&d, &mut Repartition::default());
    assert_eq!(r[0].human_messages, 2);
    let mut modeles: Vec<_> = r[0]
        .models
        .iter()
        .map(|m| (m.model.as_str(), m.input_tokens, m.assistant_messages))
        .collect();
    modeles.sort_unstable();
    assert_eq!(modeles, [("claude-opus-4.6", 10, 1), ("gpt-5.5", 20, 2)]);
    assert!(r[0].fingerprints.new.contains(&empreinte("a1")));
}

#[test]
fn profils_lus_et_copies_comptees_une_fois() {
    let d = Dossier::nouveau("profils");
    for (dossier, id) in [("", "s"), ("profiles/copie", "s"), ("profiles/autre", "t")] {
        let b = base(&d.0.join(dossier));
        session(&b, id, "cli", None, None);
        message(&b, id, "assistant", MIDI, id, None);
        cumul(&b, id, "gpt-5.5", 1, 100, (MIDI, MIDI));
    }
    let r = lire_dossier(&d, &mut Repartition::default());
    assert_eq!(entrees(&r), [("2026-12-20", 200)]);
    assert_eq!(r[0].assistant_messages, 2);
}

#[test]
fn base_ancienne_lue_et_base_abimee_signalee() {
    let d = Dossier::nouveau("ancienne");
    let b = Connection::open(d.0.join("state.db")).unwrap();
    b.execute_batch(&format!(
        "CREATE TABLE sessions (id TEXT, source TEXT);
         CREATE TABLE session_model_usage (session_id TEXT, model TEXT, api_call_count INTEGER,
            input_tokens INTEGER, output_tokens INTEGER, cache_read_tokens INTEGER,
            cache_write_tokens INTEGER, reasoning_tokens INTEGER, first_seen REAL, last_seen REAL);
         CREATE TABLE messages (session_id TEXT, role TEXT, timestamp REAL);
         INSERT INTO sessions VALUES ('s', 'cli');
         INSERT INTO session_model_usage VALUES ('s', 'gpt-5.5', 1, 7, 0, 0, 0, 0, {MIDI}, {MIDI});
         INSERT INTO messages VALUES ('s', 'user', {MIDI}), ('s', 'assistant', {MIDI});"
    ))
    .unwrap();
    let r = lire_dossier(&d, &mut Repartition::default());
    assert_eq!(entrees(&r), [("2026-12-20", 7)]);
    assert_eq!((r[0].human_messages, r[0].assistant_messages), (1, 1));

    let abimee = d.0.join("profiles/x");
    fs::create_dir_all(&abimee).unwrap();
    fs::write(abimee.join("state.db"), b"pas une base sqlite").unwrap();
    let mut suivi = Repartition::default();
    assert!(lire(&Emplacements::sous(std::slice::from_ref(&d.0)), &mut suivi).is_err());
    // Rien n'est rangé d'après une lecture incomplète.
    assert_eq!(suivi, Repartition::default());
}
