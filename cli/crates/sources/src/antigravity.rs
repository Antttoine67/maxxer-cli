//! Parser des conversations Antigravity (IDE et CLI) : des bases SQLite dont
//! les colonnes lues sont des messages protobuf. Format non publié par Google,
//! repris des lecteurs open source tokscale et ccusage ; à vérifier sur une
//! vraie installation. Les bases sont ouvertes en lecture seule et seuls des
//! compteurs, un identifiant de modèle et un identifiant de réponse sont lus.

use std::collections::{HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};

use releve::{Empreinte128, Modele, Outil, Releve};
use rusqlite::{Connection, OpenFlags, types::ValueRef};
use sha2::{Digest, Sha256};

use crate::commun::{
    Humain, Instant, Liste, Reponse, Sante, Usage, assembler, dossier_personnel, dossiers_de,
};

/// Version du parser Antigravity (`parser.version`).
pub const PARSER_VERSION: u32 = 1;

/// Type d'étape d'une saisie de l'utilisateur. Hypothèse reprise de la
/// nomenclature Cascade (15 = réponse du modèle, confirmé par tokscale).
const ETAPE_HUMAINE: i64 = 14;

/// Où lire : les dossiers `conversations`.
#[derive(Debug, Clone, Default)]
pub struct Emplacements {
    pub conversations: Vec<PathBuf>,
}

impl Emplacements {
    /// `.gemini/antigravity*/conversations` sous `$GEMINI_CLI_HOME` (plusieurs
    /// dossiers séparés par des virgules), sinon sous le dossier personnel.
    pub fn par_defaut() -> Self {
        let maisons = dossiers_de("GEMINI_CLI_HOME")
            .unwrap_or_else(|| dossier_personnel().into_iter().collect());
        let conversations = maisons
            .iter()
            .flat_map(|m| {
                ["antigravity", "antigravity-cli", "antigravity-ide"]
                    .map(|d| m.join(".gemini").join(d).join("conversations"))
            })
            .collect();
        Emplacements { conversations }
    }

    /// Au moins un dossier de conversations existe.
    pub fn existe(&self) -> bool {
        self.conversations.iter().any(|d| d.is_dir())
    }
}

/// Empreinte Antigravity : 128 premiers bits de
/// SHA-256("maxxer:v1:antigravity:" + responseId) (AD-17).
pub fn empreinte(response_id: &str) -> Empreinte128 {
    let somme = Sha256::digest(format!("maxxer:v1:antigravity:{response_id}"));
    let mut out = [0u8; 16];
    out.copy_from_slice(&somme[..16]);
    Empreinte128(out)
}

/// Un relevé par jour UTC, du plus ancien au plus récent.
pub fn lire(emplacements: &Emplacements) -> io::Result<Vec<Releve>> {
    let mut liste = Liste::default();
    for dossier in &emplacements.conversations {
        liste.ajouter(dossier, &|c| c.extension().is_some_and(|e| e == "db"));
    }
    let mut fichiers = std::mem::take(&mut liste.fichiers);
    fichiers.sort();
    liste.signaler("Antigravity");

    let mut agg = Agregat::default();
    for f in &fichiers {
        agg.lire_base(f);
    }
    let reponses = agg.reponses.into_values().chain(agg.sans_cle);
    let par_jour = assembler(
        Outil::Antigravity,
        PARSER_VERSION,
        &agg.sante,
        reponses,
        &agg.humains,
    );
    Ok(par_jour.into_values().collect())
}

#[derive(Default)]
struct Agregat {
    /// Réponses dédupliquées par identifiant de réponse.
    reponses: HashMap<String, Reponse>,
    sans_cle: Vec<Reponse>,
    humains: Vec<Humain>,
    humains_vus: HashSet<(String, i64)>,
    sante: Sante,
}

const REQUETE_GENERATIONS: &str = "SELECT data FROM gen_metadata ORDER BY idx";

fn ouvrir(chemin: &Path) -> rusqlite::Result<Connection> {
    let base = Connection::open_with_flags(
        chemin,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    base.busy_timeout(std::time::Duration::from_secs(1))?;
    base.prepare(REQUETE_GENERATIONS)?;
    Ok(base)
}

impl Agregat {
    fn lire_base(&mut self, chemin: &Path) {
        let session = chemin
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let defaut = Instant::du_fichier(chemin);
        let jour_fichier = defaut.map(|i| i.jour).unwrap_or((1970, 1, 1));
        let Ok(base) = ouvrir(chemin) else {
            // Base verrouillée, abîmée ou d'un autre format : signalée, sautée.
            let s = self.sante.entry(jour_fichier).or_default();
            s.fichiers = s.fichiers.saturating_add(1);
            s.lignes_ignorees = s.lignes_ignorees.saturating_add(1);
            return;
        };

        let mut jours = std::collections::BTreeSet::new();
        // Date de chaque réponse, d'après l'étape qui la porte.
        let mut dates: HashMap<String, Instant> = HashMap::new();
        let mut req = base
            .prepare(
                "SELECT step_type, metadata FROM steps WHERE metadata IS NOT NULL ORDER BY idx",
            )
            .ok();
        let mut etapes = req.as_mut().and_then(|r| r.query([]).ok());
        while let Some(Ok(l)) = etapes.as_mut().and_then(|e| e.next().transpose()) {
            let (Ok(genre), Ok(ValueRef::Blob(meta))) = (l.get::<_, i64>(0), l.get_ref(1)) else {
                continue;
            };
            let instant = champ_message(meta, 1).and_then(horodatage);
            let Some(instant) = instant else {
                continue;
            };
            if genre == ETAPE_HUMAINE {
                if self.humains_vus.insert((session.clone(), instant.unix)) {
                    self.humains.push(Humain {
                        jour: instant.jour,
                        instant: Some(instant),
                        session: session.clone(),
                    });
                    jours.insert(instant.jour);
                }
            } else if let Some(id) = champ_message(meta, 9).and_then(|u| champ_texte(u, 11)) {
                dates.entry(id.to_owned()).or_insert(instant);
            }
        }

        let mut req = base.prepare(REQUETE_GENERATIONS);
        let mut gens = req.as_mut().ok().and_then(|r| r.query([]).ok());
        let mut echec = gens.is_none();
        while let Some(generations) = gens.as_mut() {
            let l = match generations.next() {
                Ok(Some(l)) => l,
                Ok(None) => break,
                Err(_) => {
                    echec = true;
                    break;
                }
            };
            let lue = match l.get_ref(0) {
                Ok(ValueRef::Blob(d)) => {
                    champ_message(d, 1).and_then(|chat| self.generation(chat, &dates, defaut))
                }
                _ => None,
            };
            let jour = lue.unwrap_or(jour_fichier);
            let s = self.sante.entry(jour).or_default();
            match lue {
                Some(_) => s.lignes_lues = s.lignes_lues.saturating_add(1),
                None => s.lignes_ignorees = s.lignes_ignorees.saturating_add(1),
            }
            jours.insert(jour);
        }
        if echec {
            // Requête ou lecture SQL en échec : fichier compté avec une ligne ignorée.
            let s = self.sante.entry(jour_fichier).or_default();
            s.lignes_ignorees = s.lignes_ignorees.saturating_add(1);
            jours.insert(jour_fichier);
        }
        for j in jours {
            let s = self.sante.entry(j).or_default();
            s.fichiers = s.fichiers.saturating_add(1);
        }
    }

    /// Traite un appel au modèle ; rend son jour, ou `None` s'il est illisible.
    fn generation(
        &mut self,
        chat: &[u8],
        dates: &HashMap<String, Instant>,
        defaut: Option<Instant>,
    ) -> Option<crate::commun::JourCle> {
        let usage = champ_message(chat, 4)?;
        let id = champ_texte(usage, 11);
        let instant = champ_message(chat, 9)
            .and_then(|m| champ_message(m, 4))
            .and_then(horodatage)
            .or_else(|| id.and_then(|i| dates.get(i).copied()))
            .or(defaut)?;
        let modele = champ_texte(chat, 19)
            .and_then(|m| Modele::try_from(m).ok())
            .or_else(|| Modele::try_from("unknown").ok())?;
        let n = |c: u32| champ_entier(usage, c).unwrap_or(0).min(releve::MAX_TOKENS);
        let reflexion = n(9);
        // #3 est la sortie totale (réflexion comprise), #10 la sortie visible.
        let sortie = n(3).max(reflexion.saturating_add(n(10)));
        let reponse = Reponse {
            jour: instant.jour,
            heure: Some(instant.heure),
            unix: instant.unix,
            modele,
            usage: Usage {
                input: n(2),
                output: sortie,
                cache_read: n(5),
                cache_write: n(4),
                reasoning: reflexion,
            },
            sous_agent: false,
            empreinte: id.map(empreinte),
        };
        match id {
            Some(id) => match self.reponses.get_mut(id) {
                Some(r) => r.usage = r.usage.max(reponse.usage),
                None => {
                    self.reponses.insert(id.to_owned(), reponse);
                }
            },
            None => self.sans_cle.push(reponse),
        }
        Some(instant.jour)
    }
}

// ---------------------------------------------------------------------------
// Lecture minimale du format protobuf
// ---------------------------------------------------------------------------

enum Valeur<'a> {
    Entier(u64),
    Octets(&'a [u8]),
}

fn varint(d: &mut &[u8]) -> Option<u64> {
    let mut n = 0u64;
    for decalage in (0..64).step_by(7) {
        let (&o, reste) = d.split_first()?;
        *d = reste;
        n |= u64::from(o & 0x7f) << decalage;
        if o & 0x80 == 0 {
            return Some(n);
        }
    }
    None
}

/// Dernière occurrence du champ `numero`, `None` si absent ou message abîmé.
fn champ(mut d: &[u8], numero: u32) -> Option<Valeur<'_>> {
    let mut trouve = None;
    while !d.is_empty() {
        let cle = varint(&mut d)?;
        let valeur = match cle & 7 {
            0 => Some(Valeur::Entier(varint(&mut d)?)),
            genre @ (1 | 2 | 5) => {
                let taille = match genre {
                    1 => 8,
                    5 => 4,
                    _ => usize::try_from(varint(&mut d)?).ok()?,
                };
                let (octets, reste) = d.split_at_checked(taille)?;
                d = reste;
                (genre == 2).then_some(Valeur::Octets(octets))
            }
            _ => return None,
        };
        if cle >> 3 == u64::from(numero) {
            trouve = valeur;
        }
    }
    trouve
}

fn champ_entier(d: &[u8], numero: u32) -> Option<u64> {
    match champ(d, numero)? {
        Valeur::Entier(n) => Some(n),
        Valeur::Octets(_) => None,
    }
}

fn champ_message(d: &[u8], numero: u32) -> Option<&[u8]> {
    match champ(d, numero)? {
        Valeur::Octets(o) => Some(o),
        Valeur::Entier(_) => None,
    }
}

fn champ_texte(d: &[u8], numero: u32) -> Option<&str> {
    std::str::from_utf8(champ_message(d, numero)?)
        .ok()
        .filter(|s| !s.is_empty())
}

/// `google.protobuf.Timestamp` ; les valeurs absurdes sont refusées.
fn horodatage(d: &[u8]) -> Option<Instant> {
    let secondes = i64::try_from(champ_entier(d, 1)?).ok()?;
    // Entre 2020 et 2100.
    (1_577_836_800..4_102_444_800)
        .contains(&secondes)
        .then(|| Instant::de_unix(secondes))?
}
