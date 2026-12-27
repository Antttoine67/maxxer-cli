//! `maxxer` sans commande : où en est cette machine et la prochaine chose à faire.
//! Lecture seule, sans réseau ni trousseau.

use std::path::Path;

use crate::etat::{self, Etat};
use crate::{chemin_echec, file, maj, planification};

const COMMANDES: &str = "\
Commands
  maxxer sync        Send your new usage now
  maxxer auto on     Sync every hour (auto off to stop)
  maxxer rank        Estimate your rank, nothing is sent
  maxxer inspect     See exactly what would be sent
  maxxer cursor on   Count Cursor too
  maxxer update      Install the latest version
  maxxer help        Every option
Docs: https://usemaxxer.com/docs";

pub fn afficher() {
    let dossier = etat::dossier_donnees();
    let etat = match dossier.as_deref().map(etat::lire_etat) {
        Some(Ok(etat)) => etat,
        // Le message dit déjà quelle commande lancer.
        Some(Err(e)) => {
            println!("{e}\n\n{COMMANDES}");
            return;
        }
        None => Etat::default(),
    };
    match dossier.as_deref().filter(|_| etat.serveur.is_some()) {
        Some(d) => println!("{}\n\n{COMMANDES}", situation(d, &etat)),
        None => println!(
            "Welcome to maxxer! To get your rank, run:\n\n  \
             maxxer login\n\n\
             It links this computer with GitHub, then offers to send your usage.\n\n\
             Want to look first? Neither of these sends your usage:\n  \
             maxxer inspect     See exactly what would be sent\n  \
             maxxer rank        Estimate your rank\n\n\
             Docs: https://usemaxxer.com/docs"
        ),
    }
}

fn situation(dossier: &Path, etat: &Etat) -> String {
    let auto = planification::active(dossier);
    let envoi = file::dernier_accepte(dossier);
    let echec = std::fs::read_to_string(chemin_echec(dossier)).ok();
    let compte = etat
        .pseudo
        .as_ref()
        .map_or_else(|| "yes".to_owned(), |p| format!("@{p}"));
    let on = |oui| if oui { "on" } else { "off" };
    let mut lignes = vec![
        format!("Signed in          {compte}"),
        format!(
            "Last upload        {}",
            envoi.as_deref().unwrap_or("none yet")
        ),
        format!("Automatic sync     {}", on(auto)),
        format!("Automatic updates  {}", on(maj::auto_active(dossier))),
    ];
    if let Some(raison) = &echec {
        lignes.push(format!("Last sync failed   {}", raison.trim()));
    }
    let suite = if etat.blocage.is_some() {
        "Next step: run maxxer login to link this computer again."
    } else if let Some(raison) = &echec {
        if raison.contains("Run maxxer") {
            "Next step: follow the message above."
        } else {
            "Next step: run maxxer sync to try again."
        }
    } else if envoi.is_none() {
        "Next step: run maxxer sync to send your usage and publish your profile."
    } else if !auto {
        "Next step: run maxxer auto on to sync every hour without thinking about it."
    } else {
        "You're all set. Nothing to do."
    };
    format!("{}\n\n{suite}", lignes.join("\n"))
}
