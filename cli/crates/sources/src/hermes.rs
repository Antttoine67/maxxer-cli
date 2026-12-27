//! Usage Hermes Agent (Nous Research), lu dans ses bases SQLite `state.db`,
//! ouvertes en lecture seule. Seuls des compteurs, des dates, des noms de modèle
//! et des identifiants sont lus : jamais le texte des messages.
//!
//! Hermes garde des cumuls par session, pas par jour. Ce qui s'ajoute depuis la
//! lecture précédente est rangé une fois pour toutes dans un jour ([`Repartition`]) :
//! le serveur garde le maximum de chaque jour, un jour ne doit donc plus bouger.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};

use releve::{Empreinte128, MAX_TOKENS, Modele, Outil, Releve};
use rusqlite::{Connection, OpenFlags};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::commun::{
    Humain, Instant, Reponse, Sante, Usage, assembler, dossier_personnel, dossiers_de,
};

/// Version du parser Hermes (`parser.version`).
pub const PARSER_VERSION: u32 = 1;

/// Surfaces où une personne suit la réponse en direct. Les messageries, les tâches
/// planifiées, `oneshot` et les sessions importées d'un autre outil ne comptent pas.
const SURFACES: [&str; 5] = ["cli", "tui", "desktop", "gui", "acp"];

/// Entrée, sortie, cache lu, cache écrit, raisonnement.
type Compteurs = [u64; 5];

/// Où lire : les bases `state.db`.
#[derive(Debug, Clone, Default)]
pub struct Emplacements {
    pub bases: Vec<PathBuf>,
}

impl Emplacements {
    /// `state.db` et `profiles/*/state.db` sous `$HERMES_HOME`, sinon sous le
    /// dossier par défaut de Hermes.
    pub fn par_defaut() -> Self {
        let dossiers = dossiers_de("HERMES_HOME").unwrap_or_else(|| {
            let local = std::env::var_os("LOCALAPPDATA").filter(|v| cfg!(windows) && !v.is_empty());
            local
                .map(|l| PathBuf::from(l).join("hermes"))
                .or_else(|| dossier_personnel().map(|h| h.join(".hermes")))
                .into_iter()
                .collect()
        });
        Self::sous(&dossiers)
    }

    pub fn sous(dossiers: &[PathBuf]) -> Self {
        let mut bases = BTreeSet::new();
        for d in dossiers {
            bases.insert(d.join("state.db"));
            let profils = std::fs::read_dir(d.join("profiles"));
            for p in profils.into_iter().flatten().flatten() {
                bases.insert(p.path().join("state.db"));
            }
        }
        bases.retain(|b| b.is_file());
        Emplacements {
            bases: bases.into_iter().collect(),
        }
    }

    /// Au moins une base existe.
    pub fn existe(&self) -> bool {
        !self.bases.is_empty()
    }
}

/// Ce qui est déjà rangé par jour, par empreinte de (session, modèle).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Repartition(BTreeMap<String, Suivi>);

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
struct Suivi {
    /// Date Unix du dernier appel déjà rangé.
    jusqua: f64,
    /// Tokens par jour, en jours depuis 1970 (UTC).
    jours: BTreeMap<i64, Compteurs>,
}

/// Empreinte Hermes : 128 premiers bits de
/// SHA-256("maxxer:v1:hermes:" + `message_uid`) (AD-17).
pub fn empreinte(message_uid: &str) -> Empreinte128 {
    let somme = Sha256::digest(format!("maxxer:v1:hermes:{message_uid}"));
    let mut out = [0u8; 16];
    out.copy_from_slice(&somme[..16]);
    Empreinte128(out)
}

fn jour_unix(secondes: f64) -> i64 {
    (secondes as i64).div_euclid(86_400)
}

/// Une ligne d'usage : une session, un modèle.
#[derive(Clone)]
struct Ligne {
    appels: u64,
    compteurs: Compteurs,
    premier: f64,
    dernier: f64,
}

struct Message {
    session: String,
    humain: bool,
    date: f64,
    uid: String,
}

#[derive(Default)]
struct Lu {
    /// Sessions retenues ; `true` pour un sous-agent.
    sessions: HashMap<String, bool>,
    lignes: BTreeMap<(String, String), Ligne>,
    messages: Vec<Message>,
}

/// Un relevé par jour UTC, du plus ancien au plus récent. `repartition` est mise à
/// jour : à garder pour la lecture suivante.
pub fn lire(emplacements: &Emplacements, repartition: &mut Repartition) -> io::Result<Vec<Releve>> {
    let mut lu = Lu::default();
    let mut sante = Sante::new();
    let mut echec = None;
    for base in &emplacements.bases {
        match lire_base(base) {
            Ok(b) => lu.ajouter(b),
            Err(e) => echec = Some(e),
        }
    }
    // Une base occupée ou d'un autre format : l'appelant le signale et réessaiera.
    if let Some(e) = echec {
        return Err(io::Error::other(e));
    }

    // Une branche ou une compaction recopie des messages avec leur identifiant.
    let mut vus = HashSet::new();
    lu.messages.sort_by(|a, b| a.date.total_cmp(&b.date));
    lu.messages.retain(|m| vus.insert(m.uid.clone()));

    let mut modeles: HashMap<&str, Vec<(&str, &Ligne)>> = HashMap::new();
    for ((session, modele), ligne) in &lu.lignes {
        modeles
            .entry(session)
            .or_default()
            .push((modele.as_str(), ligne));
    }
    let mut humains = Vec::new();
    // Dates et identifiants des réponses, par (session, modèle).
    let mut reponses_de: HashMap<(&str, &str), Vec<&Message>> = HashMap::new();
    for m in &lu.messages {
        let Some(i) = Instant::de_unix(m.date as i64) else {
            continue;
        };
        if m.humain {
            humains.push(Humain {
                jour: i.jour,
                instant: Some(i),
                session: m.session.clone(),
            });
        } else if let Some(modele) = modeles
            .get(m.session.as_str())
            .and_then(|l| modele_a(l, m.date))
        {
            reponses_de
                .entry((m.session.as_str(), modele))
                .or_default()
                .push(m);
        }
    }

    let mut reponses = Vec::new();
    for ((session, modele), ligne) in &lu.lignes {
        let sous_agent = lu.sessions[session];
        let messages = reponses_de
            .remove(&(session.as_str(), modele.as_str()))
            .unwrap_or_default();
        let dates: Vec<f64> = messages.iter().map(|m| m.date).collect();
        let cle = empreinte(&format!("{session}\n{modele}")).to_string();
        let suivi = repartition.0.entry(cle).or_default();
        suivi.ranger(ligne, &dates);

        let Some(nom) = nom_modele(modele) else {
            continue;
        };
        let mut restants = suivi.jours.clone();
        for m in messages {
            let Some(i) = Instant::de_unix(m.date as i64) else {
                continue;
            };
            reponses.push(Reponse {
                jour: i.jour,
                heure: Some(i.heure),
                unix: i.unix,
                modele: nom.clone(),
                usage: usage(restants.remove(&jour_unix(m.date)).unwrap_or_default()),
                sous_agent,
                empreinte: Some(empreinte(&m.uid)),
            });
        }
        // Des tokens un jour sans réponse enregistrée (tour interrompu).
        for (jour, compteurs) in restants {
            let Some(i) = Instant::de_unix(jour * 86_400) else {
                continue;
            };
            reponses.push(Reponse {
                jour: i.jour,
                heure: None,
                unix: i.unix,
                modele: nom.clone(),
                usage: usage(compteurs),
                sous_agent,
                empreinte: None,
            });
        }
    }

    for jour in reponses
        .iter()
        .map(|r| r.jour)
        .chain(humains.iter().map(|h| h.jour))
    {
        let s = sante.entry(jour).or_default();
        s.fichiers = 1;
        s.lignes_lues = s.lignes_lues.saturating_add(1);
    }
    let par_jour = assembler(Outil::Hermes, PARSER_VERSION, &sante, reponses, &humains);
    Ok(par_jour.into_values().collect())
}

fn usage(c: Compteurs) -> Usage {
    let [input, output, cache_read, cache_write, reasoning] = c.map(|n| n.min(MAX_TOKENS));
    Usage {
        input,
        output,
        cache_read,
        cache_write,
        reasoning,
    }
}

/// `anthropic/claude-opus-4.6:free` : seul le nom du modèle est gardé.
fn nom_modele(brut: &str) -> Option<Modele> {
    let nom = brut.rsplit('/').next().unwrap_or(brut);
    let nom = [
        ":free",
        ":thinking",
        ":nitro",
        ":floor",
        ":exacto",
        ":online",
    ]
    .iter()
    .find_map(|s| nom.strip_suffix(s))
    .unwrap_or(nom);
    Modele::try_from(nom)
        .or_else(|_| Modele::try_from("unknown"))
        .ok()
}

/// Modèle utilisé à cette date : celui dont la période est la plus proche, puis la
/// plus courte (un retour au premier modèle couvre aussi la période du second).
fn modele_a<'a>(lignes: &[(&'a str, &Ligne)], date: f64) -> Option<&'a str> {
    let ecart = |l: &Ligne| (l.premier - date).max(date - l.dernier).max(0.0);
    lignes
        .iter()
        .min_by(|(_, a), (_, b)| {
            // À la seconde près : la réponse et ses tokens ne sont pas écrits ensemble.
            (ecart(a) as i64)
                .cmp(&(ecart(b) as i64))
                .then((a.dernier - a.premier).total_cmp(&(b.dernier - b.premier)))
        })
        .map(|(m, _)| *m)
}

impl Suivi {
    /// Range ce qui s'est ajouté depuis la dernière fois ; le reste ne bouge plus.
    fn ranger(&mut self, ligne: &Ligne, reponses: &[f64]) {
        let mut ajout = ligne.compteurs;
        for deja in self.jours.values() {
            for (a, d) in ajout.iter_mut().zip(deja) {
                *a = a.saturating_sub(*d);
            }
        }
        let nouveau = self.jours.is_empty();
        let debut = if nouveau { ligne.premier } else { self.jusqua };
        // Hermes date les totaux d'avant ses compteurs par modèle du seul début de
        // la session : les réponses disent mieux quels jours elle a duré.
        let date_douteuse = nouveau && ligne.premier == ligne.dernier && ligne.appels > 1;
        let mut poids: BTreeMap<i64, u64> = BTreeMap::new();
        if date_douteuse || jour_unix(debut) != jour_unix(ligne.dernier) {
            for d in reponses {
                if nouveau || (*d > self.jusqua && *d <= ligne.dernier) {
                    *poids.entry(jour_unix(*d)).or_default() += 1;
                }
            }
        }
        if poids.is_empty() {
            poids.insert(jour_unix(ligne.dernier), 1);
        }
        self.jusqua = self.jusqua.max(ligne.dernier);
        if ajout == [0; 5] {
            return;
        }
        let total: u64 = poids.values().sum();
        let part =
            |n: u64, cumul: u64| (u128::from(n) * u128::from(cumul) / u128::from(total)) as u64;
        let mut cumul = 0;
        for (jour, p) in poids {
            let c = self.jours.entry(jour).or_default();
            for (c, a) in c.iter_mut().zip(ajout) {
                *c = c.saturating_add(part(a, cumul + p) - part(a, cumul));
            }
            cumul += p;
        }
    }
}

impl Lu {
    /// Une session présente dans deux bases (profil copié) ne compte qu'une fois.
    fn ajouter(&mut self, autre: Lu) {
        self.sessions.extend(autre.sessions);
        self.messages.extend(autre.messages);
        for (cle, l) in autre.lignes {
            let e = self.lignes.entry(cle).or_insert_with(|| l.clone());
            for (a, b) in e.compteurs.iter_mut().zip(l.compteurs) {
                *a = (*a).max(b);
            }
            e.appels = e.appels.max(l.appels);
            e.premier = e.premier.min(l.premier);
            e.dernier = e.dernier.max(l.dernier);
        }
    }
}

fn colonnes(base: &Connection, table: &str) -> rusqlite::Result<HashSet<String>> {
    let mut requete = base.prepare("SELECT name FROM pragma_table_info(?1)")?;
    let noms = requete.query_map([table], |l| l.get(0))?;
    noms.collect()
}

fn lire_base(chemin: &Path) -> rusqlite::Result<Lu> {
    let mut base = Connection::open_with_flags(
        chemin,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    base.busy_timeout(std::time::Duration::from_secs(2))?;
    // Un seul instantané : Hermes peut écrire pendant la lecture.
    let base = base.transaction()?;
    let mut lu = Lu::default();

    // Les bases plus anciennes n'ont pas toutes les colonnes.
    let presentes = colonnes(&base, "sessions")?;
    if presentes.is_empty() {
        // Base neuve, encore vide.
        return Ok(lu);
    }
    let ou = |presentes: &HashSet<String>, colonne: &str, defaut: &str| {
        if presentes.contains(colonne) {
            colonne.to_owned()
        } else {
            defaut.to_owned()
        }
    };

    // Codex tourne parfois dans Hermes : maxxer lit déjà ces tokens chez Codex.
    let config = ou(&presentes, "model_config", "NULL");
    let requete = format!(
        "SELECT id, source, {}, {},
                CASE WHEN json_valid({config})
                     THEN json_type({config}, '$.codex_thread_id') IS NOT NULL ELSE 0 END
         FROM sessions",
        ou(&presentes, "created_source", "NULL"),
        ou(&presentes, "parent_session_id", "NULL"),
    );
    struct Session {
        source: String,
        creation: Option<String>,
        parent: Option<String>,
        codex: bool,
    }
    let mut sessions: HashMap<String, Session> = HashMap::new();
    let mut r = base.prepare(&requete)?;
    let mut lignes = r.query([])?;
    while let Some(l) = lignes.next()? {
        let s = Session {
            source: l.get(1)?,
            creation: l.get(2)?,
            parent: l.get(3)?,
            codex: l.get(4)?,
        };
        sessions.insert(l.get(0)?, s);
    }
    // Un terminal relié au service de Hermes a la source `local`.
    let suivie = |s: &Session| {
        let connue = |n: &str| SURFACES.contains(&n);
        (connue(&s.source) || s.source == "local")
            && connue(s.creation.as_deref().unwrap_or(&s.source))
    };
    for (id, s) in &sessions {
        let mut origine = s;
        // Un sous-agent compte si la conversation qui l'a lancé compte.
        for _ in 0..32 {
            if origine.source != "subagent" {
                break;
            }
            let Some(p) = origine.parent.as_ref().and_then(|p| sessions.get(p)) else {
                break;
            };
            origine = p;
        }
        if suivie(origine) && !s.codex {
            lu.sessions.insert(id.clone(), s.source == "subagent");
        }
    }

    let presentes = colonnes(&base, "session_model_usage")?;
    // `task` vide : la conversation, sans les titres ni les résumés automatiques.
    let requete = format!(
        "SELECT session_id, model, SUM(api_call_count), SUM(input_tokens), SUM(output_tokens),
                SUM(cache_read_tokens), SUM(cache_write_tokens), SUM(reasoning_tokens),
                MIN(COALESCE(first_seen, last_seen)), MAX(COALESCE(last_seen, first_seen))
         FROM session_model_usage WHERE {} = '' GROUP BY session_id, model",
        ou(&presentes, "task", "''"),
    );
    let mut r = base.prepare(&requete)?;
    let mut lignes = r.query([])?;
    while let Some(l) = lignes.next()? {
        let session: String = l.get(0)?;
        let (Some(premier), Some(dernier)) = (l.get(8)?, l.get(9)?) else {
            continue;
        };
        if !lu.sessions.contains_key(&session) {
            continue;
        }
        let n = |i| l.get::<_, i64>(i).map(|n| n.max(0) as u64);
        let ligne = Ligne {
            appels: n(2)?,
            compteurs: [n(3)?, n(4)?, n(5)?, n(6)?, n(7)?],
            premier,
            dernier,
        };
        lu.lignes.insert((session, l.get(1)?), ligne);
    }

    let presentes = colonnes(&base, "messages")?;
    let meta = ou(&presentes, "display_metadata", "NULL");
    // `steer` : un message tapé pendant que Hermes travaille.
    let requete = format!(
        "SELECT session_id, role, timestamp, {} FROM messages
         WHERE role = 'assistant'
            OR (role = 'user' AND COALESCE({}, 'steer') = 'steer' AND {} = 0
                AND COALESCE(CASE WHEN json_valid({meta})
                                  THEN json_extract({meta}, '$.presentation') END, '') <> 'notice')",
        ou(&presentes, "message_uid", "NULL"),
        ou(&presentes, "display_kind", "NULL"),
        ou(&presentes, "_compressed_summary", "0"),
    );
    let mut r = base.prepare(&requete)?;
    let mut lignes = r.query([])?;
    while let Some(l) = lignes.next()? {
        let session: String = l.get(0)?;
        let Some(sous_agent) = lu.sessions.get(&session) else {
            continue;
        };
        let humain = l.get::<_, String>(1)? == "user";
        // La consigne d'un sous-agent est écrite par l'agent, pas par la personne.
        if humain && *sous_agent {
            continue;
        }
        let date: f64 = l.get(2)?;
        let uid = l
            .get::<_, Option<String>>(3)?
            .unwrap_or_else(|| format!("{session}:{date}"));
        lu.messages.push(Message {
            session,
            humain,
            date,
            uid,
        });
    }
    Ok(lu)
}
