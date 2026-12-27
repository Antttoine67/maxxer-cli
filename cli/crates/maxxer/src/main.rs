//! maxxer : capteur de l'usage des outils IA de code.
//! N'envoie que des chiffres agrégés, jamais de contenu.

mod accueil;
mod anime;
mod cache;
mod cursor;
mod envoi;
mod etat;
#[cfg(test)]
#[path = "../tests/serveur/mod.rs"]
#[allow(dead_code)]
mod faux_serveur;
mod file;
mod jeton;
mod login;
mod maj;
mod planification;
mod rank;
mod reseau;

use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use releve::{Jour, Outil, Releve};
use sources::{antigravity, claude_code, codex, cursor as cursor_local, hermes};

use crate::etat::{Blocage, ErreurEtat};
use crate::jeton::Magasin;
use crate::reseau::Serveur;

#[derive(Parser)]
#[command(
    name = "maxxer",
    version,
    about = "Track your AI coding usage. maxxer sends only numbers, never content.",
    after_help = "New here? Run maxxer login. Run maxxer alone to see where you stand and what to do next.",
    color = clap::ColorChoice::Never
)]
struct Cli {
    #[command(subcommand)]
    commande: Option<Commande>,
}

#[derive(Subcommand)]
enum Commande {
    /// Link this computer to your account, then send your usage.
    Login,
    /// Send your new usage now.
    Sync {
        /// Preview the next upload without sending or saving anything.
        #[arg(long)]
        dry_run: bool,
        /// Show only errors.
        #[arg(long)]
        quiet: bool,
    },
    /// Sync automatically every hour: maxxer auto on, maxxer auto off.
    Auto {
        /// `on` or `off`. Leave it out to see the current setting.
        #[arg(value_name = "STATE", value_parser = ["on", "off"])]
        etat: Option<String>,
    },
    /// Estimate your rank locally without sending any data.
    Rank {
        /// Public handle to compare against.
        #[arg(value_name = "HANDLE")]
        handle: Option<String>,
        /// Count everything again instead of reusing your last sync.
        #[arg(long)]
        fresh: bool,
    },
    /// Show exactly what would be sent, without sending anything.
    Inspect {
        /// Show only one UTC day (YYYY-MM-DD).
        #[arg(long, value_parser = jour)]
        day: Option<Jour>,
        /// Show only one tool: claude_code, codex, antigravity, cursor, or hermes.
        #[arg(long, value_parser = outil)]
        tool: Option<Outil>,
    },
    /// Count Cursor too: maxxer cursor on, maxxer cursor off (off by default).
    Cursor {
        /// `on` sends your Cursor session token only to cursor.com to download
        /// your usage data. `off` deletes the downloaded data.
        #[arg(value_name = "STATE", value_parser = ["on", "off"])]
        etat: String,
    },
    /// Install the latest signed version now.
    #[command(alias = "self-update")]
    Update {
        /// Turn automatic updates `on` or `off` instead (on by default).
        #[arg(value_name = "STATE", value_parser = ["on", "off"])]
        etat: Option<String>,
    },
    /// Choose between an hourly task and a Claude Code hook.
    #[command(hide = true)]
    Schedule {
        /// `install` asks before adding each one. `remove` removes both.
        #[arg(value_parser = ["install", "remove"])]
        action: String,
    },
    /// Used by the hourly task and the hook.
    #[command(hide = true)]
    Planifie {
        #[arg(long)]
        detache: bool,
        #[arg(value_name = "FOLDER")]
        dossier: PathBuf,
    },
}

fn jour(s: &str) -> Result<Jour, String> {
    Jour::try_from(s).map_err(|_| "Enter a date in YYYY-MM-DD format.".to_owned())
}

fn outil(s: &str) -> Result<Outil, String> {
    [
        Outil::ClaudeCode,
        Outil::Codex,
        Outil::Antigravity,
        Outil::Cursor,
        Outil::Hermes,
    ]
    .into_iter()
    .find(|o| o.nom() == s)
    .ok_or_else(|| "Choose claude_code, codex, antigravity, cursor, or hermes.".to_owned())
}

fn main() -> ExitCode {
    let Some(commande) = Cli::parse().commande else {
        anime::afficher_logo();
        accueil::afficher();
        maj::annoncer();
        return ExitCode::SUCCESS;
    };
    if matches!(
        commande,
        Commande::Inspect { .. }
            | Commande::Cursor { .. }
            | Commande::Auto { .. }
            | Commande::Schedule { .. }
            | Commande::Sync { dry_run: true, .. }
    ) {
        rappeler_echec();
    }
    let prevenir = !matches!(
        commande,
        Commande::Planifie { .. } | Commande::Update { .. } | Commande::Sync { quiet: true, .. }
    );
    // Seules ces commandes parlent déjà au serveur : les autres restent hors ligne.
    let en_ligne = match commande {
        Commande::Login => Some(false),
        Commande::Sync {
            dry_run: false,
            quiet,
        } => Some(quiet),
        _ => None,
    };
    let resultat = match commande {
        Commande::Planifie { detache, dossier } => {
            return planification::lancer(&dossier, detache);
        }
        Commande::Schedule { action } => planifier(&action),
        Commande::Inspect { day, tool } => inspect(day.as_ref(), tool),
        Commande::Rank { handle, fresh } => rank::executer(handle.as_deref(), fresh),
        Commande::Cursor { etat } => option_cursor(&etat),
        Commande::Login => connexion(),
        Commande::Sync { dry_run: true, .. } => inspect(None, None),
        Commande::Sync { quiet, .. } => sync(quiet).inspect(|()| {
            if !quiet {
                conseiller_auto();
            }
        }),
        Commande::Auto { etat } => automatique(etat.as_deref()),
        Commande::Update { etat: None } => maj::mettre_a_jour(),
        Commande::Update { etat: Some(etat) } => {
            dossier().and_then(|d| maj::regler_auto(&d, etat == "on"))
        }
    };
    let code = match resultat {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("maxxer: {e}");
            ExitCode::FAILURE
        }
    };
    let a_jour = en_ligne.is_some_and(maj::automatique);
    if prevenir && !a_jour {
        maj::annoncer();
    }
    code
}

/// Relevés recalculés de tous les outils présents (`None` si aucun) et lectures
/// ratées, déjà affichées.
fn lire_releves(charger: bool, garder: bool) -> (Option<Vec<Releve>>, Vec<String>) {
    let (releves, rates) =
        anime::avec_si(charger, "Reading your usage", || lire_releves_brut(garder));
    for raison in &rates {
        eprintln!("maxxer: {raison}");
    }
    (releves, rates)
}

fn lire_releves_brut(garder: bool) -> (Option<Vec<Releve>>, Vec<String>) {
    let mut releves = Vec::new();
    let mut rates = Vec::new();
    let mut trouve = false;
    // Un outil illisible n'empêche pas les autres de partir.
    let mut ajouter = |nom: &str, lus: std::io::Result<Vec<Releve>>| {
        trouve = true;
        match lus {
            Ok(r) => releves.extend(r),
            Err(e) => rates.push(format!("Could not read {nom} data: {e}")),
        }
    };
    let e = claude_code::Emplacements::par_defaut();
    if e.existe() {
        ajouter("Claude Code", claude_code::lire(&e));
    }
    let e = codex::Emplacements::par_defaut();
    if e.existe() {
        ajouter("Codex", codex::lire(&e));
    }
    let e = antigravity::Emplacements::par_defaut();
    if e.existe() {
        ajouter("Antigravity", antigravity::lire(&e));
    }
    let e = hermes::Emplacements::par_defaut();
    if e.existe() {
        ajouter("Hermes", lire_hermes(&e, garder));
    }
    if let Some(d) = etat::dossier_donnees()
        && cursor::active(&d)
    {
        let bases = cursor_local::bases_par_defaut();
        ajouter(
            "Cursor",
            cursor_local::lire(&cursor::chemin_cache(&d), &bases),
        );
    }
    (trouve.then_some(releves), rates)
}

/// Hermes ne garde que des cumuls : `hermes.json` retient les jours déjà comptés.
/// Seule `sync` l'écrit (`garder`).
fn lire_hermes(e: &hermes::Emplacements, garder: bool) -> std::io::Result<Vec<Releve>> {
    let chemin = etat::dossier_donnees().map(|d| d.join("hermes.json"));
    // Absent ou abîmé : tout est rangé de nouveau, d'après les dates des messages.
    let mut repartition = chemin
        .as_deref()
        .and_then(|c| std::fs::read(c).ok())
        .and_then(|o| serde_json::from_slice(&o).ok())
        .unwrap_or_default();
    let releves = hermes::lire(e, &mut repartition)?;
    if let Some(c) = chemin.filter(|_| garder) {
        etat::ecrire_atomique(&c, &serde_json::to_vec(&repartition)?)?;
    }
    Ok(releves)
}

fn dossier() -> Result<PathBuf, String> {
    etat::dossier_donnees().ok_or_else(|| "Could not find the data folder.".to_owned())
}

fn afficher(octets: &[u8]) -> Result<(), String> {
    let mut sortie = std::io::stdout().lock();
    sortie
        .write_all(octets)
        .and_then(|()| sortie.flush())
        .map_err(|e| format!("Could not display the upload: {e}"))
}

fn inspect(jour: Option<&Jour>, outil: Option<Outil>) -> Result<(), String> {
    // Un envoi en file est le prochain à partir : ce sont ses octets qu'on montre.
    if let (None, None, Some(d)) = (jour, outil, etat::dossier_donnees()) {
        let etat = etat::lire_etat(&d).map_err(|e| e.to_string())?;
        if let Some(octets) = file::prochain(&d, &etat).map_err(|e| e.to_string())? {
            eprintln!("Queued upload awaiting confirmation:");
            return afficher(&octets);
        }
    }
    let dossier = etat::dossier_donnees();
    let etat = match dossier.as_deref() {
        Some(d) => etat::lire_etat(d).map_err(|e| e.to_string())?,
        None => etat::Etat::default(),
    };
    let (lus, _) = lire_releves(false, false);
    if lus.is_none() && etat.reprise.is_empty() {
        eprintln!(
            "No usage data found for Claude Code, Codex, Antigravity, Cursor, or Hermes. Nothing to send. Use one of them on this computer, then try again."
        );
        return Ok(());
    }
    if jour.is_some() || outil.is_some() {
        eprintln!("Filtered preview. maxxer sync sends all days and tools together.");
    }
    if dossier.as_deref().is_some_and(cursor::active) {
        eprintln!(
            "This preview uses saved Cursor data. maxxer sync downloads the latest data first."
        );
    }
    let envoi = envoi::construire(
        lus.unwrap_or_default(),
        &etat,
        dossier.as_deref(),
        envoi::Filtre { jour, outil },
        envoi::client()?,
    )
    .map_err(|e| e.to_string())?;
    match envoi {
        None => eprintln!("Nothing new to send."),
        Some(envoi) => {
            afficher(&releve::serialiser(&envoi))?;
            eprintln!("\n{}", resume(&envoi.releves));
        }
    }
    Ok(())
}

/// Ce que dit l'aperçu, en une phrase : le JSON exact reste au-dessus.
fn resume(releves: &[Releve]) -> String {
    let jours: std::collections::BTreeSet<_> = releves.iter().map(|r| &r.day).collect();
    let messages: u64 = releves.iter().map(|r| u64::from(r.human_messages)).sum();
    let tokens: u64 = releves
        .iter()
        .flat_map(|r| &r.models)
        .map(|m| m.input_tokens + m.output_tokens + m.cache_write_tokens)
        .sum();
    format!(
        "In short: {} {}, {messages} {}, {} raw tokens. Nothing was sent.\nNo prompts, replies, code or file paths are in this report.",
        jours.len(),
        if jours.len() == 1 { "day" } else { "days" },
        if messages == 1 { "message" } else { "messages" },
        abrege(u128::from(tokens)),
    )
}

/// 1234567 -> 1.2M, comme sur le site.
pub(crate) fn abrege(n: u128) -> String {
    for (seuil, unite) in [
        (1_000_000_000_000, "T"),
        (1_000_000_000, "B"),
        (1_000_000, "M"),
        (1_000, "K"),
    ] {
        if n >= seuil {
            let dixiemes = n / (seuil / 10);
            return if dixiemes.is_multiple_of(10) {
                format!("{}{unite}", dixiemes / 10)
            } else {
                format!("{}.{}{unite}", dixiemes / 10, dixiemes % 10)
            };
        }
    }
    n.to_string()
}

fn option_cursor(etat: &str) -> Result<(), String> {
    let dossier = dossier()?;
    let Some(_verrou) =
        etat::verrouiller(&dossier).map_err(|e| format!("Could not lock the data folder: {e}"))?
    else {
        return Err("A sync is already in progress. Try again shortly.".to_owned());
    };
    if etat == "off" {
        cursor::desactiver(&dossier)?;
        cache::oublier(&dossier);
        eprintln!("Cursor tracking is off. Downloaded usage data has been deleted.");
        return Ok(());
    }
    eprintln!("Reading your Cursor session token. It goes only to cursor.com, never to maxxer.");
    let nouveaux = cursor::telecharger(&dossier)?;
    eprintln!(
        "Cursor tracking is on. Events downloaded: {nouveaux}. Run maxxer sync to refresh your data or maxxer cursor off to stop tracking."
    );
    Ok(())
}

fn planifier(action: &str) -> Result<(), String> {
    let dossier = dossier()?;
    if action == "remove" {
        return planification::retirer(&dossier);
    }
    Serveur::configure()?;
    if jeton::Systeme::nouveau(&dossier).lire()?.is_none() {
        return Err("Run maxxer login first.".to_owned());
    }
    planification::installer(&dossier)
}

fn automatique(etat: Option<&str>) -> Result<(), String> {
    let dossier = dossier()?;
    match etat {
        Some("off") => planification::retirer(&dossier),
        Some(_) => {
            Serveur::configure()?;
            if jeton::Systeme::nouveau(&dossier).lire()?.is_none() {
                return Err(
                    "This computer isn't linked yet. Run maxxer login, then maxxer auto on."
                        .to_owned(),
                );
            }
            planification::activer(&dossier)
        }
        None => {
            println!(
                "{}",
                if planification::active(&dossier) {
                    "Automatic sync is on. Turn it off with maxxer auto off."
                } else {
                    "Automatic sync is off. Turn it on with maxxer auto on."
                }
            );
            Ok(())
        }
    }
}

/// Après une synchro à la main : comment ne plus avoir à la refaire.
fn conseiller_auto() {
    if let Some(d) = etat::dossier_donnees()
        && !planification::active(&d)
        && etat::lire_etat(&d).is_ok_and(|e| e.serveur.is_some())
    {
        eprintln!("Next step: run maxxer auto on to sync every hour without thinking about it.");
    }
}

fn connexion() -> Result<(), String> {
    let serveur = Serveur::configure()?;
    let dossier = dossier()?;
    let magasin = jeton::Systeme::nouveau(&dossier);
    let nouveau = login::connecter(&dossier, &serveur, &magasin, &envoi::client()?)?;
    if nouveau {
        let _ = std::fs::remove_file(chemin_echec(&dossier));
    }
    planification::suivre_serveur(&dossier, serveur.adresse())?;
    if !nouveau {
        return Ok(());
    }
    // Sans personne pour répondre, rien ne part et rien ne s'installe.
    if !(std::io::stdin().is_terminal() && std::io::stderr().is_terminal()) {
        println!("Next step: run maxxer sync to send your usage and publish your profile.");
        return Ok(());
    }
    eprintln!();
    let envoi =
        if planification::demander("Send your usage now? This makes your profile public.", true) {
            sync(false)
        } else {
            eprintln!("Nothing sent. Run maxxer sync when you're ready.");
            return Ok(());
        };
    if !planification::active(&dossier) {
        eprintln!();
        if planification::demander("Keep it up to date automatically, every hour?", true) {
            if let Err(e) = planification::activer(&dossier) {
                eprintln!("maxxer: {e}");
            }
        } else {
            eprintln!(
                "Run maxxer sync to update it by hand, or maxxer auto on to change your mind."
            );
        }
    }
    envoi
}

fn message_blocage(blocage: Blocage) -> String {
    match blocage {
        Blocage::Conflit => "An upload is blocking sync. Run maxxer login again to register this device as a new one.",
        Blocage::Revoque => "This device is no longer authorized. Run maxxer login again.",
    }
    .to_owned()
}

/// Trace du dernier échec de `sync`, effacée par la synchro réussie suivante.
fn chemin_echec(dossier: &Path) -> PathBuf {
    dossier.join("dernier-echec")
}

/// La synchro automatique échoue sans témoin : on le dit à la commande suivante.
fn rappeler_echec() {
    let Some(d) = etat::dossier_donnees() else {
        return;
    };
    if let Ok(raison) = std::fs::read_to_string(chemin_echec(&d)) {
        eprintln!("maxxer: Last sync failed: {}", raison.trim());
        if !raison.contains("Run maxxer") {
            eprintln!("Run maxxer sync to try again.");
        }
        if let Some(jour) = file::dernier_accepte(&d) {
            eprintln!("Last upload accepted on {jour}.");
        }
    }
}

/// Synchronise et garde la trace d'un échec.
fn sync(quiet: bool) -> Result<(), String> {
    let resultat = synchroniser(quiet);
    let echec = match &resultat {
        Ok(Bilan::Reussi) => None,
        Ok(Bilan::SansEffet) => return Ok(()),
        Ok(Bilan::Remis(raison) | Bilan::Incomplet(raison)) => Some(raison),
        Err(raison) => Some(raison),
    };
    // Au mieux : une trace manquante ne change pas le résultat de la synchro.
    if let Some(d) = etat::dossier_donnees().filter(|d| d.is_dir()) {
        let chemin = chemin_echec(&d);
        let _ = match echec {
            Some(raison) => etat::ecrire_atomique(&chemin, raison.as_bytes()),
            None => std::fs::remove_file(&chemin),
        };
    }
    resultat.map(|_| ())
}

enum Bilan {
    Reussi,
    /// Rien à faire ici : pas de jeton ou synchro déjà en cours.
    SansEffet,
    /// Envoyé, mais sans les chiffres d'un outil.
    Incomplet(String),
    /// Panne passagère, la file attend.
    Remis(String),
}

/// Un fichier d'empreintes abîmé bloque la chaîne, pour que `login` répare.
fn noter_abime(dossier: &Path, etat: &mut etat::Etat, erreur: ErreurEtat) -> String {
    if matches!(erreur, ErreurEtat::EmpreintesIllisibles(_)) {
        etat.blocage = Some(Blocage::Conflit);
        if let Err(e) = etat::enregistrer(dossier, etat) {
            return ErreurEtat::Ecriture(e).to_string();
        }
    }
    erreur.to_string()
}

fn synchroniser(quiet: bool) -> Result<Bilan, String> {
    let dire = |message: &str| {
        if !quiet {
            eprintln!("{message}");
        }
    };
    let serveur = Serveur::configure()?;
    let dossier = dossier()?;
    let magasin = jeton::Systeme::nouveau(&dossier);
    if magasin.lire()?.is_none() {
        if !quiet {
            inspect(None, None)?;
        }
        dire("Nothing sent: this computer isn't linked yet. Run maxxer login.");
        return Ok(Bilan::SansEffet);
    }
    let Some(_verrou) =
        etat::verrouiller(&dossier).map_err(|e| format!("Could not lock the data folder: {e}"))?
    else {
        dire("Another sync is in progress. Nothing to do: it sends the same usage.");
        return Ok(Bilan::SansEffet);
    };
    // Relu sous le verrou : un `login` a pu changer le jeton entre-temps.
    let jeton = magasin
        .lire()?
        .ok_or("Token not found. Run maxxer login again.")?;
    let mut etat = etat::lire_etat(&dossier).map_err(|e| e.to_string())?;
    if let Some(blocage) = etat.blocage {
        return Err(message_blocage(blocage));
    }
    match &etat.serveur {
        Some(s) if s != serveur.adresse() => {
            return Err(format!(
                "Nothing sent. This device is signed in to {s}, which differs from MAXXER_API_URL. Run maxxer login again to switch servers."
            ));
        }
        Some(_) => {}
        None => {
            return Err("Nothing sent. Unknown token issuer. Run maxxer login again.".to_owned());
        }
    }
    if let Err(e) = file::reprendre(&dossier, &mut etat) {
        return Err(noter_abime(&dossier, &mut etat, e));
    }
    if let Some(blocage) = etat.blocage {
        return Err(message_blocage(blocage));
    }
    etat::purger_empreintes(&dossier);
    // Ce qui manque à cette synchro sans l'arrêter.
    let mut problemes = Vec::new();
    // En cas d'échec, les chiffres déjà téléchargés partent quand même.
    if cursor::active(&dossier)
        && let Err(e) = anime::avec_si(!quiet, "Reading your usage", || {
            cursor::telecharger(&dossier)
        })
    {
        let raison = format!("Cursor: {e}");
        eprintln!("maxxer: {raison}");
        problemes.push(raison);
    }
    let client = envoi::client()?;
    let (releves, rates) = lire_releves(!quiet, true);
    problemes.extend(rates);
    // Des chiffres incomplets fausseraient `rank` jusqu'à la synchro suivante.
    match &releves {
        Some(r) if problemes.is_empty() => cache::garder(&dossier, r),
        _ => cache::oublier(&dossier),
    }
    let fige = envoi::decouper(
        releves.unwrap_or_default(),
        &etat,
        Some(&dossier),
        envoi::Filtre::default(),
        &client,
    )
    .and_then(|lots| file::figer(&dossier, &mut etat, lots, &client));
    if let Err(e) = fige {
        return Err(noter_abime(&dossier, &mut etat, e));
    }
    let issue = anime::avec_si(!quiet, "Sending", || {
        file::envoyer(&dossier, &mut etat, &serveur, &jeton)
    });
    if !quiet && let Some(message) = etat.announce_recap(&dossier, serveur.adresse()) {
        dire(&message);
    }
    match issue.map_err(|e| e.to_string())? {
        file::Issue::Vide(0) => dire("Nothing new to send."),
        file::Issue::Vide(_) => dire(&format!(
            "Your usage is in. See your profile: {}/me\nRanks update at midnight UTC.",
            serveur.adresse()
        )),
        file::Issue::Remise(raison) => {
            dire(&format!(
                "{raison}. Your usage is saved. Run maxxer sync to try again."
            ));
            return Ok(Bilan::Remis(raison));
        }
        file::Issue::Refus(statut) => {
            return Err(format!(
                "The server rejected the upload ({statut}). Your usage is saved. Run maxxer update, then maxxer sync."
            ));
        }
        file::Issue::Bloque(blocage) => return Err(message_blocage(blocage)),
    }
    if problemes.is_empty() {
        Ok(Bilan::Reussi)
    } else {
        Ok(Bilan::Incomplet(problemes.join(" ; ")))
    }
}

#[test]
fn aide_et_erreurs_sans_accents_francais() {
    use clap::CommandFactory;

    let verifier = |texte: &str| {
        assert!(
            !texte.chars().any(|c| c.is_alphabetic() && !c.is_ascii()),
            "{texte}"
        );
    };
    let mut cli = Cli::command();
    cli.build();
    for mut commande in std::iter::once(&cli).chain(cli.get_subcommands()).cloned() {
        verifier(&commande.render_long_help().to_string());
    }
    verifier(&jour("x").unwrap_err());
    verifier(&outil("x").unwrap_err());
    verifier(&rank::normaliser_pseudo("../bad").unwrap_err());
    verifier(&message_blocage(Blocage::Conflit));
    verifier(&message_blocage(Blocage::Revoque));
}

#[test]
fn nombres_abreges() {
    for (n, attendu) in [
        (999, "999"),
        (1_000, "1K"),
        (2_213_570, "2.2M"),
        (3_000_000_000, "3B"),
    ] {
        assert_eq!(abrege(n), attendu);
    }
}

#[cfg(test)]
mod tests_anime {
    use std::io::{self, Write};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use crate::anime::{self, Couleur};

    #[derive(Clone, Default)]
    struct Tampon(Arc<Mutex<Vec<u8>>>);
    impl Write for Tampon {
        fn write(&mut self, b: &[u8]) -> io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    fn eval(tty: bool, win: bool, vars: &[(&str, &str)]) -> Option<anime::Reglage> {
        anime::evaluer(tty, win, |k| {
            vars.iter().find(|(n, _)| *n == k).map(|(_, s)| (*s).into())
        })
    }

    #[test]
    fn conditions_de_desactivation() {
        let base = [
            ("TERM", "xterm-256color"),
            ("COLORTERM", "truecolor"),
            ("LANG", "en_US.UTF-8"),
        ];
        let ok = eval(true, false, &base).unwrap();
        assert_eq!(ok.couleur, Couleur::Vrai);
        assert!(ok.utf8 && ok.logo && ok.animer && ok.chargement);
        for (tty, win, vars) in [
            (false, false, &base[..]),
            (true, true, &[("NO_COLOR", "1")][..]),
            (true, true, &[("CI", "true")][..]),
            (false, true, &[][..]),
            (true, false, &[("NO_COLOR", "")][..]),
            (true, false, &[("CI", "true")][..]),
            (true, false, &[("TERM", "dumb")][..]),
        ] {
            assert!(eval(tty, win, vars).is_none());
        }
        // Windows n'a ni TERM ni LANG : tout est permis une fois la console préparée.
        let fenetre = eval(true, true, &[]).unwrap();
        assert_eq!(fenetre.couleur, Couleur::Vrai);
        assert!(fenetre.utf8 && fenetre.logo && fenetre.chargement);
        assert_eq!(
            eval(true, false, &[("COLORTERM", "24bit")])
                .unwrap()
                .couleur,
            Couleur::Vrai
        );
        assert_eq!(
            eval(true, false, &[("TERM", "xterm-256color")])
                .unwrap()
                .couleur,
            Couleur::C256
        );
        assert_eq!(
            eval(true, false, &[("TERM", "xterm")]).unwrap().couleur,
            Couleur::Simple
        );
        assert!(
            !eval(true, false, &[("LANG", "C.UTF-8"), ("COLUMNS", "20")])
                .unwrap()
                .logo
        );
        assert!(
            !eval(true, false, &[("LC_ALL", "C"), ("LANG", "en_US.UTF-8")])
                .unwrap()
                .logo
        );
        let fixe = eval(
            true,
            false,
            &[("LANG", "C.UTF-8"), ("MAXXER_NO_ANIMATION", "1")],
        )
        .unwrap();
        assert!(fixe.logo && !fixe.animer && !fixe.chargement);
    }

    #[test]
    fn logo_dimensions_couleurs_et_curseur() {
        assert!(anime::PAUSE_MS * anime::DERNIERE as u64 <= 600);
        let logo = anime::rendre_logo(Couleur::Vrai, anime::DERNIERE);
        assert_eq!(logo.lines().count(), anime::LIGNES);
        assert!(logo.contains("\x1b[0m\x1b[1mM"));
        assert!(logo.contains("38;2;240;176;46m"));
        assert!(!logo.contains("\x1b[?25l"));
        // Jamais plus large que la place vérifiée avant l'affichage.
        for ligne in logo.lines() {
            let mut visible = 0usize;
            let mut esc = false;
            for ch in ligne.chars() {
                if ch == '\x1b' {
                    esc = true;
                } else if esc {
                    if ch == 'm' {
                        esc = false;
                    }
                } else {
                    visible += 1;
                }
            }
            assert!(visible <= 28, "{visible}");
        }
    }

    #[test]
    fn duel_deux_lignes_a_l_echelle_du_gagnant() {
        let r = eval(true, false, &[("COLORTERM", "24bit"), ("LANG", "C.UTF-8")]).unwrap();
        let (plein, vide) = if cfg!(windows) {
            ('■', ' ')
        } else {
            ('▰', '▱')
        };
        let compte = |t: f32, moi, lui| {
            let d = anime::rendre_duel(r, moi, "un-pseudo-vraiment-tres-long-de-39-car", lui, t);
            assert_eq!(d.lines().count(), 2);
            if plein == '▰' {
                assert!(d.lines().all(|l| l.matches([plein, vide]).count() == 24));
            }
            d.lines()
                .map(|l| l.matches(plein).count())
                .collect::<Vec<_>>()
        };
        assert_eq!(compte(0.0, 100, 50), [0, 0]);
        assert_eq!(compte(1.0, 100, 50), [24, 12]);
        assert_eq!(compte(1.0, 1, u128::from(u64::MAX)), [1, 24]);
        let fin = anime::rendre_duel(r, 46_200_000, "noe", 1_200, 1.0);
        assert!(fin.contains("46.2M") && fin.contains("1.2K"));
    }

    #[test]
    fn chargement_efface_en_cas_d_erreur_et_sans_delai() {
        let r = eval(true, false, &[("COLORTERM", "24bit"), ("LANG", "C.UTF-8")]).unwrap();
        // Travail rapide (< 150 ms) : rien écrit et aucun délai ajouté.
        let rapide = Tampon::default();
        let t0 = Instant::now();
        drop(anime::demarrer(
            rapide.clone(),
            "Sending".into(),
            r,
            Duration::from_millis(150),
        ));
        assert!(t0.elapsed() < Duration::from_millis(80));
        assert!(rapide.0.lock().unwrap().is_empty());

        // Travail lent qui échoue : la ligne apparaît puis est entièrement effacée.
        let lent = Tampon::default();
        let echoue = || -> Result<(), &'static str> {
            let _g = anime::demarrer(lent.clone(), "Sending".into(), r, Duration::from_millis(10));
            std::thread::sleep(Duration::from_millis(45));
            Err("boom")?;
            Ok(())
        };
        assert_eq!(echoue(), Err("boom"));
        let sortie = String::from_utf8(lent.0.lock().unwrap().clone()).unwrap();
        assert!(sortie.contains("Sending"));
        assert!(sortie.contains(if cfg!(windows) { '■' } else { '▰' }));
        assert!(!sortie.contains("\x1b[?25l"));
        assert!(sortie.ends_with("\r\x1b[2K"), "{sortie:?}");
    }
}
