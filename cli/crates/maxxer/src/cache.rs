//! Relevés comptés par la dernière synchro, relus par `rank` : relire tout
//! l'historique peut être long. Seule `sync` écrit ici ; `rank` n'écrit jamais.
//! Sans empreintes : ces chiffres ne servent qu'à l'affichage, jamais à un envoi.

use std::path::{Path, PathBuf};
use std::time::Duration;

use releve::Releve;
use serde::{Deserialize, Serialize};

/// Un peu plus que l'intervalle de la synchro automatique.
const FRAICHEUR: Duration = Duration::from_secs(90 * 60);

#[derive(Serialize, Deserialize)]
struct Contenu {
    version: String,
    /// Dossiers lus : d'autres réglages donneraient d'autres chiffres.
    sources: Vec<Option<String>>,
    releves: Vec<Releve>,
}

fn chemin(dossier: &Path) -> PathBuf {
    dossier.join("derniers-releves.json")
}

fn sources(dossier: &Path) -> Vec<Option<String>> {
    crate::planification::DOSSIERS
        .iter()
        .map(|v| std::env::var(v).ok().filter(|v| !v.is_empty()))
        .chain([crate::cursor::active(dossier).then(|| "cursor".to_owned())])
        .collect()
}

/// Au mieux : sans ce fichier, `rank` relit tout.
pub fn garder(dossier: &Path, releves: &[Releve]) {
    let mut releves = releves.to_vec();
    for r in &mut releves {
        r.fingerprints.new.clear();
    }
    let contenu = Contenu {
        version: env!("CARGO_PKG_VERSION").to_owned(),
        sources: sources(dossier),
        releves,
    };
    if let Ok(octets) = serde_json::to_vec(&contenu) {
        let _ = crate::etat::ecrire_atomique(&chemin(dossier), &octets);
    }
}

pub fn oublier(dossier: &Path) {
    let _ = std::fs::remove_file(chemin(dossier));
}

/// Relevés récents et leur âge en minutes.
pub fn lire(dossier: &Path) -> Option<(Vec<Releve>, u64)> {
    let chemin = chemin(dossier);
    let age = std::fs::metadata(&chemin)
        .and_then(|m| m.modified())
        .ok()?
        .elapsed()
        .ok()
        .filter(|a| *a < FRAICHEUR)?;
    let contenu: Contenu = serde_json::from_slice(&std::fs::read(&chemin).ok()?).ok()?;
    (contenu.version == env!("CARGO_PKG_VERSION") && contenu.sources == sources(dossier))
        .then_some((contenu.releves, age.as_secs() / 60))
}
