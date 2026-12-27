//! `maxxer update` (et après une synchro, sauf refus) : remplace le binaire par la dernière release, seulement
//! si sa signature minisign vérifie contre une clé compilée ici (AD-22).

use std::io::Write;
use std::path::Path;

use minisign_verify::{PublicKey, Signature};

use crate::reseau::Depot;

/// Cible de ce binaire, fournie par `build.rs`.
const CIBLE: &str = env!("MAXXER_CIBLE");
const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Les quatre cibles publiées par la CI de release.
const PUBLIEES: [&str; 4] = [
    "x86_64-unknown-linux-gnu",
    "x86_64-pc-windows-msvc",
    "aarch64-apple-darwin",
    "x86_64-apple-darwin",
];

const DEPOT: &str = "https://github.com/Antttoine67/maxxer-releases";
/// Clé principale, puis clé de secours gardée hors ligne.
const CLES: [&str; 2] = [
    include_str!("../maxxer.pub"),
    include_str!("../maxxer-secours.pub"),
];

const LIMITE_SIGNATURE: u64 = 4 * 1024;
const LIMITE_BINAIRE: u64 = 64 * 1024 * 1024;

/// Nom du binaire publié pour `cible` ; `None` si elle n'est pas publiée.
fn nom_publie(cible: &str) -> Option<String> {
    PUBLIEES.contains(&cible).then(|| {
        let ext = if cible.contains("windows") {
            ".exe"
        } else {
            ""
        };
        format!("maxxer-{cible}{ext}")
    })
}

/// Où chercher et avec quelles clés vérifier.
struct Source {
    depot: String,
    cles: Vec<String>,
    /// `http` vers la machine elle-même permis (binaire de test).
    local: bool,
}

impl Source {
    /// `MAXXER_UPDATE_URL` et `MAXXER_UPDATE_PUBKEY` ne comptent que si
    /// `surcharge_permise`, c'est-à-dire dans un binaire de test.
    fn choisir(surcharge_permise: bool, lire: impl Fn(&str) -> Option<String>) -> Source {
        let lire = |nom| lire(nom).filter(|v: &String| surcharge_permise && !v.is_empty());
        let url = lire("MAXXER_UPDATE_URL");
        Source {
            local: url.is_some(),
            depot: url.unwrap_or_else(|| DEPOT.to_owned()),
            cles: lire("MAXXER_UPDATE_PUBKEY")
                .map_or_else(|| CLES.map(str::to_owned).to_vec(), |c| vec![c]),
        }
    }
}

/// `x.y.z` en trois entiers.
pub(crate) fn version(texte: &str) -> Option<(u64, u64, u64)> {
    let mut parties = texte.split('.').map(|p| {
        (!p.is_empty() && p.bytes().all(|o| o.is_ascii_digit()))
            .then(|| p.parse().ok())
            .flatten()
    });
    let v = (parties.next()??, parties.next()??, parties.next()??);
    parties.next().is_none().then_some(v)
}

/// Clé publique : fichier `.pub` complet ou sa seule ligne base64.
fn cle(texte: &str) -> Result<PublicKey, String> {
    let texte = texte.trim();
    if texte.contains('\n') {
        PublicKey::decode(texte)
    } else {
        PublicKey::from_base64(texte)
    }
    .map_err(|e| format!("Could not read the public key: {e}"))
}

/// Vérifie `binaire` contre l'une des clés et rend le commentaire signé.
fn verifier(binaire: &[u8], signature: &[u8], cles: &[String]) -> Result<String, String> {
    let signature = std::str::from_utf8(signature)
        .ok()
        .and_then(|s| Signature::decode(s).ok())
        .ok_or("Could not read the signature. Update canceled.")?;
    let mut cle_connue = false;
    for texte in cles {
        let cle = cle(texte)?;
        // `false` : refuse l'ancien mode non prehashed.
        match cle.verify(binaire, &signature, false) {
            Ok(()) => return Ok(signature.trusted_comment().to_owned()),
            Err(minisign_verify::Error::UnexpectedKeyId) => {}
            Err(_) => cle_connue = true,
        }
    }
    Err(if cle_connue {
        "Invalid signature for this file. Update canceled."
    } else {
        "This file was signed with an unknown key. Update canceled."
    }
    .to_owned())
}

/// Le commentaire signé doit être exactement `maxxer <tag sans v> <cible>`.
fn controler_commentaire(commentaire: &str, tag: &str, cible: &str) -> Result<(), String> {
    let attendu = format!("maxxer {} {cible}", &tag[1..]);
    if commentaire == attendu {
        return Ok(());
    }
    Err(format!(
        "The signature says '{commentaire}', expected '{attendu}'. Update canceled."
    ))
}

/// Lance le nouveau binaire avec `--version` : il doit répondre
/// `maxxer <version>` en quelques secondes (système trop ancien, sinon).
fn essayer(chemin: &Path, version: &str) -> Result<(), String> {
    use std::io::Read;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};
    let refus = |detail: String| {
        format!(
            "The new version won't start on this system ({detail}). Your current version is unchanged. Get help: https://github.com/Antttoine67/maxxer-releases/issues"
        )
    };
    let mut enfant = Command::new(chemin)
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| refus(e.to_string()))?;
    let debut = Instant::now();
    let statut = loop {
        match enfant.try_wait() {
            Ok(Some(statut)) => break statut,
            Ok(None) if debut.elapsed() < Duration::from_secs(10) => {
                std::thread::sleep(Duration::from_millis(50));
            }
            Ok(None) => {
                let _ = enfant.kill();
                let _ = enfant.wait();
                return Err(refus("No response after 10 seconds".to_owned()));
            }
            Err(e) => return Err(refus(e.to_string())),
        }
    };
    let mut sortie = String::new();
    if let Some(mut flux) = enfant.stdout.take() {
        let _ = flux.read_to_string(&mut sortie);
    }
    let attendu = format!("maxxer {version}");
    if !statut.success() || sortie.trim() != attendu {
        return Err(refus(format!("{statut}, '{}'", sortie.trim())));
    }
    Ok(())
}

/// Écrit le binaire vérifié à côté de l'actuel, l'essaie, puis le remplace.
fn remplacer(binaire: &[u8], version: &str) -> Result<(), String> {
    let actuel = std::env::current_exe()
        .and_then(|p| p.canonicalize())
        .map_err(|e| format!("Could not locate maxxer: {e}"))?;
    let dossier = actuel.parent().ok_or("Could not locate maxxer.")?;
    let protege = |e: std::io::Error| droits_manquants(&e);
    // Création exclusive : jamais un fichier préparé par un autre.
    let mut fichier = tempfile::Builder::new()
        .prefix(".maxxer-maj-")
        .tempfile_in(dossier)
        .map_err(protege)?;
    fichier
        .write_all(binaire)
        .and_then(|()| fichier.as_file().sync_all())
        .map_err(protege)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fichier
            .as_file()
            .set_permissions(std::fs::Permissions::from_mode(0o755))
            .map_err(protege)?;
    }
    // Fermé avant le remplacement ; supprimé à la fin, réussite ou échec.
    let temporaire = fichier.into_temp_path();
    essayer(&temporaire, version)?;
    self_replace::self_replace(&temporaire).map_err(|e| {
        // Sous Windows, l'ancien binaire est déplacé avant la copie du nouveau.
        if actuel.exists() {
            protege(e)
        } else {
            let commande = if cfg!(windows) {
                "irm https://usemaxxer.com/install.ps1 | iex"
            } else {
                "curl -fsSL https://usemaxxer.com/install.sh | sh"
            };
            format!("Update interrupted: {e}. maxxer is missing. Reinstall it with {commande}")
        }
    })
}

fn droits_manquants(e: &std::io::Error) -> String {
    let conseil = if e.kind() == std::io::ErrorKind::PermissionDenied {
        " You need permission to write to this folder. Try again as the file owner or reinstall maxxer in a folder you own."
    } else {
        ""
    };
    format!(
        "Could not replace maxxer in the installation folder: {e}. Your current version is unchanged.{conseil}"
    )
}

/// Prévient si le serveur a parlé d'une version plus récente. Aucun accès réseau.
pub fn annoncer() {
    let Some(etat) = crate::etat::dossier_donnees().and_then(|d| crate::etat::lire_etat(&d).ok())
    else {
        return;
    };
    if let Some(publiee) = etat.latest_cli.filter(|v| version(v) > version(VERSION)) {
        eprintln!(
            "\nmaxxer {publiee} is available. You have {VERSION}. Run maxxer update to install it."
        );
    }
}

/// Met maxxer à jour depuis la dernière release signée.
pub fn mettre_a_jour() -> Result<(), String> {
    let dossier = crate::etat::dossier_donnees();
    // Au mieux : sans dossier de données, aucune mise à jour automatique ne tourne.
    let _verrou = match dossier.as_deref().filter(|d| d.is_dir()) {
        Some(d) => match crate::etat::verrouiller_fichier(d, VERROU) {
            Ok(None) => {
                return Err(
                    "Another update is already running. Wait a minute, then run maxxer update again."
                        .to_owned(),
                );
            }
            Ok(v) => v,
            Err(_) => None,
        },
        None => None,
    };
    match mettre_a_jour_depuis(&source(), CIBLE, true)? {
        Some(v) => println!("Updated maxxer from {VERSION} to {v}."),
        None => println!("maxxer {VERSION} is already up to date."),
    }
    Ok(())
}

fn source() -> Source {
    Source::choisir(cfg!(debug_assertions), |n| std::env::var(n).ok())
}

const VERROU: &str = "maj.lock";
/// Un échec n'est retenté qu'après ce délai, ou pour une version plus récente.
const NOUVEL_ESSAI: std::time::Duration = std::time::Duration::from_secs(24 * 3600);

/// Présent si le joueur a choisi `maxxer update off`.
fn chemin_refus(dossier: &Path) -> std::path::PathBuf {
    dossier.join("maj-manuelle")
}

pub fn auto_active(dossier: &Path) -> bool {
    !chemin_refus(dossier).exists()
}

/// `maxxer update on` et `maxxer update off`.
pub fn regler_auto(dossier: &Path, active: bool) -> Result<(), String> {
    let chemin = chemin_refus(dossier);
    let ecrit = if active {
        match std::fs::remove_file(&chemin) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    } else {
        crate::etat::preparer_dossier(dossier).and_then(|()| std::fs::write(&chemin, b""))
    };
    ecrit.map_err(|e| format!("Could not save this setting: {e}"))?;
    println!(
        "{}",
        if active {
            "Automatic updates are on. maxxer installs new signed versions after a sync."
        } else {
            "Automatic updates are off. Run maxxer update when you want the latest version."
        }
    );
    Ok(())
}

/// Après une synchro : installe la version annoncée par le serveur, avec les mêmes
/// contrôles que `maxxer update`. Rend `true` si elle est en place. Un échec ne change
/// jamais le résultat de la synchro : `annoncer` dit ensuite quoi faire.
pub fn automatique(quiet: bool) -> bool {
    let source = source();
    // Un binaire de test ne va jamais chercher les vraies releases.
    if (cfg!(debug_assertions) && !source.local) || nom_publie(CIBLE).is_none() {
        return false;
    }
    let Some(dossier) = crate::etat::dossier_donnees().filter(|d| d.is_dir() && auto_active(d))
    else {
        return false;
    };
    let Some(publiee) = crate::etat::lire_etat(&dossier)
        .ok()
        .and_then(|e| e.latest_cli)
        .filter(|v| version(v) > version(VERSION))
    else {
        return false;
    };
    let Ok(Some(_verrou)) = crate::etat::verrouiller_fichier(&dossier, VERROU) else {
        return false;
    };
    // Une version déjà installée par un autre maxxer se voit aussi à cette trace.
    let essai = dossier.join("maj-essai");
    let recent = std::fs::metadata(&essai)
        .and_then(|m| m.modified())
        .is_ok_and(|m| m.elapsed().is_ok_and(|a| a < NOUVEL_ESSAI));
    if recent && std::fs::read_to_string(&essai).is_ok_and(|v| v == publiee) {
        return false;
    }
    if crate::etat::ecrire_atomique(&essai, publiee.as_bytes()).is_err() {
        return false;
    }
    match mettre_a_jour_depuis(&source, CIBLE, !quiet) {
        Ok(Some(v)) => {
            if !quiet {
                eprintln!(
                    "\nmaxxer updated itself from {VERSION} to {v}. To update by hand instead, run maxxer update off."
                );
            }
            true
        }
        Ok(None) => false,
        Err(e) => {
            if !quiet {
                eprintln!("\nmaxxer: Automatic update failed: {e}");
            }
            false
        }
    }
}

/// Rend la version installée, ou `None` si celle-ci est déjà la dernière.
fn mettre_a_jour_depuis(
    source: &Source,
    cible: &str,
    bavard: bool,
) -> Result<Option<String>, String> {
    // 1. Avant tout accès réseau.
    let nom = nom_publie(cible).ok_or_else(|| {
        format!(
            "No download available for {cible}. Updates are unavailable. Get help: https://github.com/Antttoine67/maxxer-releases/issues"
        )
    })?;
    let actuelle = version(VERSION).ok_or("Could not read the current version of maxxer.")?;
    // 2. Tag résolu une seule fois : signature et binaire viennent de la même release.
    let depot = Depot::nouveau(&source.depot, source.local)?;
    let tag = crate::anime::avec_si(bavard, "Checking for updates", || depot.dernier_tag())?;
    let publiee = tag
        .strip_prefix('v')
        .and_then(version)
        .ok_or_else(|| format!("Unexpected release tag: {tag}"))?;
    if publiee <= actuelle {
        return Ok(None);
    }
    if bavard {
        eprintln!("Downloading maxxer {tag} for {cible}...");
    }
    // 3. En mémoire.
    let (signature, binaire) =
        crate::anime::avec_si(bavard, "Downloading update", || -> Result<_, String> {
            let signature = depot.telecharger(&tag, &format!("{nom}.minisig"), LIMITE_SIGNATURE)?;
            let binaire = depot.telecharger(&tag, &nom, LIMITE_BINAIRE)?;
            Ok((signature, binaire))
        })?;
    // 4. et 5. Le commentaire n'est lu qu'une fois la signature vérifiée.
    let commentaire = verifier(&binaire, &signature, &source.cles)?;
    controler_commentaire(&commentaire, &tag, cible)?;
    // 6. et 7.
    remplacer(&binaire, &tag[1..])?;
    Ok(Some(tag[1..].to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quatre_cibles_publiees() {
        assert_eq!(
            nom_publie("x86_64-pc-windows-msvc").as_deref(),
            Some("maxxer-x86_64-pc-windows-msvc.exe")
        );
        assert_eq!(
            nom_publie("aarch64-apple-darwin").as_deref(),
            Some("maxxer-aarch64-apple-darwin")
        );
        assert_eq!(nom_publie("x86_64-unknown-linux-musl"), None);
        assert_eq!(nom_publie("aarch64-unknown-linux-gnu"), None);
    }

    #[test]
    fn cible_non_publiee_refusee_avant_le_reseau() {
        // Adresse injoignable : une requête donnerait une autre erreur.
        let source = Source {
            depot: "https://0.0.0.0:1".to_owned(),
            cles: Vec::new(),
            local: false,
        };
        let e = mettre_a_jour_depuis(&source, "x86_64-unknown-linux-musl", true).unwrap_err();
        assert!(
            e.contains("No download available for x86_64-unknown-linux-musl"),
            "{e}"
        );
    }

    #[test]
    fn versions_en_trois_entiers() {
        assert_eq!(version("0.10.2"), Some((0, 10, 2)));
        assert!(version("0.10.2") > version("0.9.9"));
        assert_eq!(version("1.2"), None);
        assert_eq!(version("1.2.3.4"), None);
        assert_eq!(version("1.2.x"), None);
        assert_eq!(version("1.2.+3"), None);
        assert_eq!(version("1.2.3-rc1"), None);
        assert_eq!(version(""), None);
    }

    #[test]
    fn binaire_de_production_sans_surcharge() {
        let env = |n: &str| match n {
            "MAXXER_UPDATE_URL" => Some("http://127.0.0.1:1".to_owned()),
            "MAXXER_UPDATE_PUBKEY" => Some("RWQ-autre".to_owned()),
            _ => None,
        };
        let prod = Source::choisir(false, env);
        assert_eq!(prod.depot, DEPOT);
        assert_eq!(prod.cles, CLES.map(str::to_owned).to_vec());
        assert!(!prod.local);
        let test = Source::choisir(true, env);
        assert_eq!(test.depot, "http://127.0.0.1:1");
        assert_eq!(test.cles, vec!["RWQ-autre".to_owned()]);
    }

    #[test]
    fn cles_compilees_lisibles_et_distinctes() {
        let a = cle(CLES[0]).unwrap();
        let b = cle(CLES[1]).unwrap();
        assert_ne!(a, b);
    }

    #[test]
    fn commentaire_exact() {
        let cible = "x86_64-unknown-linux-gnu";
        assert!(
            controler_commentaire("maxxer 0.2.0 x86_64-unknown-linux-gnu", "v0.2.0", cible).is_ok()
        );
        for faux in [
            "maxxer 0.2.0 x86_64-pc-windows-msvc",
            "maxxer 0.1.9 x86_64-unknown-linux-gnu",
            "maxxer 0.2.0 x86_64-unknown-linux-gnu ",
            "timestamp:1\tfile:maxxer",
        ] {
            assert!(
                controler_commentaire(faux, "v0.2.0", cible).is_err(),
                "{faux}"
            );
        }
    }
}
