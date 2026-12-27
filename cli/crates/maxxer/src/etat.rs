//! État local : `state.json`, `sent/`, verrou. Toute écriture est atomique
//! (AD-20) ; `inspect` n'appelle que les fonctions de lecture.
//!
//! Dossier : `$MAXXER_DATA_DIR`, sinon `%APPDATA%\maxxer`,
//! `~/Library/Application Support/maxxer` ou `~/.local/share/maxxer`.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, Permissions, TryLockError};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use releve::{Empreinte128, Jour, Outil, Releve, Sha256Hex};
use serde::{Deserialize, Serialize};

/// Version du format de `state.json` comprise par ce binaire.
pub const STATE_VERSION: u32 = 2;
/// Version écrite sans `reprise` : lisible par les binaires précédents. Avec une
/// `reprise`, la version 2 les empêche de réécrire l'état en la perdant.
const VERSION_SANS_REPRISE: u32 = 1;

pub fn dossier_donnees() -> Option<PathBuf> {
    if let Some(d) = std::env::var_os("MAXXER_DATA_DIR").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(d));
    }
    directories::BaseDirs::new().map(|b| b.data_dir().join("maxxer"))
}

/// `state.json`. Les champs inconnus (ajoutés par des stories suivantes) sont
/// ignorés ; un relevé mémorisé doit, lui, respecter le contrat v1.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Etat {
    pub state_version: u32,
    /// UUIDv4 aléatoire, créé au premier `login` (AD-21).
    #[serde(default)]
    pub installation_id: Option<String>,
    /// Pourquoi plus rien ne part, jusqu'au prochain `login`.
    #[serde(default)]
    pub blocage: Option<Blocage>,
    /// Envoi refusé par un `400` : ses relevés ne sont pas repris au `login`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refuse: Option<u64>,
    /// Adresse du serveur qui a délivré le jeton.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub serveur: Option<String>,
    /// Pseudo du compte connecté, reçu au `login` : sert à `rank`, jamais renvoyé.
    #[serde(
        default,
        deserialize_with = "optional_text",
        skip_serializing_if = "Option::is_none"
    )]
    pub pseudo: Option<String>,
    /// Relevés jamais acceptés par la machine précédente, avec toutes leurs
    /// empreintes : ils partent avec le premier gel de la nouvelle chaîne.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reprise: Vec<Releve>,
    #[serde(default = "seq_initial")]
    pub next_seq: u64,
    #[serde(default)]
    pub last_hash: Option<Sha256Hex>,
    #[serde(
        default,
        deserialize_with = "optional_text",
        skip_serializing_if = "Option::is_none"
    )]
    pub recap: Option<String>,
    #[serde(
        default,
        deserialize_with = "optional_text",
        skip_serializing_if = "Option::is_none"
    )]
    pub announced_recap: Option<String>,
    /// Dernière version publiée de maxxer, dite par le serveur après un envoi.
    #[serde(
        default,
        deserialize_with = "optional_text",
        skip_serializing_if = "Option::is_none"
    )]
    pub latest_cli: Option<String>,
    /// Dernier relevé accepté par (outil, jour).
    #[serde(default)]
    pub last_sent: BTreeMap<Outil, BTreeMap<Jour, Releve>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Blocage {
    /// `409` ou `400` : la chaîne ne peut plus avancer.
    Conflit,
    /// `401` : jeton révoqué.
    Revoque,
}

fn seq_initial() -> u64 {
    1
}

impl Default for Etat {
    fn default() -> Self {
        Etat {
            state_version: VERSION_SANS_REPRISE,
            installation_id: None,
            blocage: None,
            refuse: None,
            serveur: None,
            pseudo: None,
            reprise: Vec::new(),
            next_seq: 1,
            last_hash: None,
            last_sent: BTreeMap::new(),
            recap: None,
            announced_recap: None,
            latest_cli: None,
        }
    }
}

#[derive(Debug)]
pub enum ErreurEtat {
    Lecture(io::Error),
    Ecriture(io::Error),
    Illisible(serde_json::Error),
    VersionInconnue(u32),
    /// Chemin relatif au dossier de données (`sent/<outil>/<jour>.fp`), jamais absolu.
    EmpreintesIllisibles(String),
}

impl std::fmt::Display for ErreurEtat {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ErreurEtat::Lecture(e) => write!(f, "Could not read local data: {e}"),
            ErreurEtat::Ecriture(e) => write!(f, "Could not save local data: {e}"),
            ErreurEtat::Illisible(e) => write!(
                f,
                "Could not read state.json ({e}). Run maxxer login again."
            ),
            ErreurEtat::VersionInconnue(v) => write!(
                f,
                "Your local data uses version {v}. This copy of maxxer supports up to version {STATE_VERSION}. Run maxxer update."
            ),
            ErreurEtat::EmpreintesIllisibles(p) => write!(
                f,
                "Could not read the file of sent fingerprints at {p}. Run maxxer login again."
            ),
        }
    }
}

pub fn lire_etat(dossier: &Path) -> Result<Etat, ErreurEtat> {
    let chemin = dossier.join("state.json");
    let octets = match fs::read(&chemin) {
        Ok(o) => o,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Etat::default()),
        Err(e) => return Err(ErreurEtat::Lecture(e)),
    };
    // La version d'abord : un format plus récent n'est pas un état abîmé.
    #[derive(Deserialize)]
    struct Version {
        state_version: u32,
    }
    if let Ok(v) = serde_json::from_slice::<Version>(&octets)
        && v.state_version > STATE_VERSION
    {
        return Err(ErreurEtat::VersionInconnue(v.state_version));
    }
    serde_json::from_slice(&octets).map_err(ErreurEtat::Illisible)
}

/// Empreintes déjà envoyées pour (outil, jour) : `sent/<outil>/<jour>.fp`,
/// suite binaire d'empreintes de 16 octets.
pub fn empreintes_envoyees(
    dossier: &Path,
    outil: Outil,
    jour: &Jour,
) -> Result<BTreeSet<Empreinte128>, ErreurEtat> {
    let chemin = chemin_empreintes(dossier, outil, jour);
    let octets = match fs::read(&chemin) {
        Ok(o) => o,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(BTreeSet::new()),
        Err(e) => return Err(ErreurEtat::Lecture(e)),
    };
    let (blocs, reste) = octets.as_chunks::<16>();
    if !reste.is_empty() {
        return Err(ErreurEtat::EmpreintesIllisibles(format!(
            "sent/{}/{jour}.fp",
            outil.nom()
        )));
    }
    Ok(blocs.iter().map(|b| Empreinte128(*b)).collect())
}

/// Un fichier de `sent/` est-il abîmé ?
pub fn empreintes_abimees(dossier: &Path) -> bool {
    let Ok(outils) = fs::read_dir(dossier.join("sent")) else {
        return false;
    };
    outils
        .flatten()
        .filter_map(|o| fs::read_dir(o.path()).ok())
        .flat_map(|fichiers| fichiers.flatten())
        .filter(|f| f.path().extension().is_some_and(|e| e == "fp"))
        .any(|f| f.metadata().is_ok_and(|m| m.len() % 16 != 0))
}

fn chemin_empreintes(dossier: &Path, outil: Outil, jour: &Jour) -> PathBuf {
    dossier
        .join("sent")
        .join(outil.nom())
        .join(format!("{jour}.fp"))
}

/// Écrit dans un fichier temporaire voisin, puis renomme : le fichier visé est
/// toujours entier, ancien ou nouveau.
pub fn ecrire_atomique(chemin: &Path, octets: &[u8]) -> io::Result<()> {
    if let Some(parent) = chemin.parent() {
        fs::create_dir_all(parent)?;
    }
    remplacer(&chemin.with_extension("tmp"), chemin, octets, None)
}

/// Écrit `temporaire` puis le renomme en `chemin`. Les `droits` sont posés avant
/// le contenu : il n'est jamais lisible plus largement que prévu.
pub fn remplacer(
    temporaire: &Path,
    chemin: &Path,
    octets: &[u8],
    droits: Option<Permissions>,
) -> io::Result<()> {
    match fs::remove_file(temporaire) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    let mut options = File::options();
    options.write(true).create_new(true);
    #[cfg(unix)]
    if droits.is_some() {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let ecrire = || {
        let mut fichier = options.open(temporaire)?;
        if let Some(d) = droits {
            fichier.set_permissions(d)?;
        }
        fichier.write_all(octets)?;
        fichier.sync_all()?;
        drop(fichier);
        fs::rename(temporaire, chemin)
    };
    ecrire().inspect_err(|_| {
        let _ = fs::remove_file(temporaire);
    })?;
    // Le renommage doit survivre à une coupure de courant. Certains systèmes de
    // fichiers refusent de synchroniser un dossier : rien de plus à faire.
    #[cfg(unix)]
    if let Some(parent) = chemin.parent() {
        let _ = File::open(parent).and_then(|d| d.sync_all());
    }
    Ok(())
}

/// Crée le dossier de données, réservé au compte sous Unix. Celui de
/// l'emplacement par défaut est refermé s'il était plus ouvert.
pub fn preparer_dossier(dossier: &Path) -> io::Result<()> {
    let existait = dossier.is_dir();
    fs::create_dir_all(dossier)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let par_defaut = std::env::var_os("MAXXER_DATA_DIR").is_none_or(|v| v.is_empty());
        if !existait || par_defaut {
            fs::set_permissions(dossier, Permissions::from_mode(0o700))?;
        }
    }
    #[cfg(not(unix))]
    let _ = existait;
    Ok(())
}

pub fn enregistrer(dossier: &Path, etat: &Etat) -> io::Result<()> {
    let etat = Etat {
        state_version: if etat.reprise.is_empty() {
            VERSION_SANS_REPRISE
        } else {
            STATE_VERSION
        },
        ..etat.clone()
    };
    let octets = serde_json::to_vec_pretty(&etat).map_err(io::Error::other)?;
    ecrire_atomique(&dossier.join("state.json"), &octets)
}

/// Ajoute des empreintes à `sent/<outil>/<jour>.fp` (union, donc rejouable).
pub fn ajouter_empreintes(
    dossier: &Path,
    outil: Outil,
    jour: &Jour,
    nouvelles: &[Empreinte128],
) -> Result<(), ErreurEtat> {
    if nouvelles.is_empty() {
        return Ok(());
    }
    let mut toutes = empreintes_envoyees(dossier, outil, jour)?;
    toutes.extend(nouvelles.iter().copied());
    let octets: Vec<u8> = toutes.iter().flat_map(|e| e.0).collect();
    ecrire_atomique(&chemin_empreintes(dossier, outil, jour), &octets).map_err(ErreurEtat::Ecriture)
}

/// Supprime les fichiers d'empreintes non modifiés depuis 35 jours.
pub fn purger_empreintes(dossier: &Path) {
    const RETENTION: Duration = Duration::from_secs(35 * 24 * 3600);
    let Ok(outils) = fs::read_dir(dossier.join("sent")) else {
        return;
    };
    for outil in outils.flatten() {
        let Ok(fichiers) = fs::read_dir(outil.path()) else {
            continue;
        };
        for fichier in fichiers.flatten() {
            let age = fichier
                .metadata()
                .and_then(|m| m.modified())
                .ok()
                .and_then(|m| m.elapsed().ok());
            if age.is_some_and(|a| a > RETENTION) {
                let _ = fs::remove_file(fichier.path());
            }
        }
    }
}

/// Verrou exclusif de `sync` et `login`, relâché à la destruction du fichier.
/// `None` : un autre processus le tient.
pub fn verrouiller(dossier: &Path) -> io::Result<Option<File>> {
    verrouiller_fichier(dossier, "sync.lock")
}

pub fn verrouiller_fichier(dossier: &Path, nom: &str) -> io::Result<Option<File>> {
    preparer_dossier(dossier)?;
    let fichier = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dossier.join(nom))?;
    match fichier.try_lock() {
        Ok(()) => Ok(Some(fichier)),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(e)) => Err(e),
    }
}

// Optional announcements must never prevent an upload or invalidate state.json.
fn optional_text<'de, D: serde::Deserializer<'de>>(input: D) -> Result<Option<String>, D::Error> {
    Ok(serde_json::Value::deserialize(input)?
        .as_str()
        .map(str::to_owned))
}

fn recap_id(path: &str) -> Option<&str> {
    let (handle, day) = path.strip_prefix("/u/")?.split_once("/recap/")?;
    if !crate::rank::pseudo_valide(handle) || !day.is_ascii() || Jour::try_from(day).is_err() {
        return None;
    }
    let year = day[..4].parse().ok()?;
    let month = time::Month::try_from(day[5..7].parse::<u8>().ok()?).ok()?;
    time::Date::from_calendar_date(year, month, day[8..].parse().ok()?).ok()?;
    (year > 0).then_some(day)
}

impl Etat {
    pub fn receive_recap(&mut self, dossier: &Path, value: &serde_json::Value) {
        if let Some(path) = value.as_str()
            && let Some(day) = recap_id(path)
            && self.recap.as_deref() != Some(path)
            && self
                .recap
                .as_deref()
                .and_then(recap_id)
                .is_none_or(|old| day >= old)
        {
            self.recap = Some(path.to_owned());
            let _ = enregistrer(dossier, self);
        }
    }

    pub fn receive_latest(&mut self, dossier: &Path, value: &serde_json::Value) {
        if let Some(v) = value.as_str()
            && crate::maj::version(v).is_some()
            && self.latest_cli.as_deref() != Some(v)
        {
            self.latest_cli = Some(v.to_owned());
            let _ = enregistrer(dossier, self);
        }
    }

    pub fn announce_recap(&mut self, dossier: &Path, server: &str) -> Option<String> {
        let path = self.recap.as_deref()?;
        let day = recap_id(path)?;
        if self.announced_recap.as_deref() == Some(day) {
            return None;
        }
        self.announced_recap = Some(day.to_owned());
        enregistrer(dossier, self).ok()?;
        Some(format!("Your 14-day recap is ready: {server}{path}"))
    }
}

#[test]
fn recap_is_optional_local_and_announced_once() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let mut state = Etat::default();
    for invalid in [
        "https://other.example/u/k/recap/2027-01-04",
        "/u//recap/2027-01-04",
        "/u/k/recap/2027-02-29",
        "/u/k/recap/2027-01-04?s=card",
        "/u/../recap/2027-01-04",
        "/u/k/recap/2027-01-04\n",
        "/u/k/recap/2027-1-4",
        "/u/k/recap/2027-01-04/more",
        "/u/k/recap/2027-01-04#x",
    ] {
        state.receive_recap(dir, &invalid.into());
    }
    assert!(state.recap.is_none());
    for path in ["/u/K-1/recap/2027-01-04", "/u/K-1/recap/2027-01-18"] {
        state.receive_recap(dir, &path.into());
    }
    state.receive_recap(dir, &serde_json::json!({"bad": 1}));
    let mut state = lire_etat(dir).unwrap();
    assert_eq!(
        state.announce_recap(dir, "https://example.test").as_deref(),
        Some("Your 14-day recap is ready: https://example.test/u/K-1/recap/2027-01-18")
    );
    assert!(
        lire_etat(dir)
            .unwrap()
            .announce_recap(dir, "https://example.test")
            .is_none()
    );
    crate::file::repartir_de_zero(dir, &mut state).unwrap();
    assert!(lire_etat(dir).unwrap().recap.is_none());
}
