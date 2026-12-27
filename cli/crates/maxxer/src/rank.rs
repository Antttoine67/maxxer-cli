//! `maxxer rank [handle]` : rang estimé local contre l'histogramme public
//! (AD-7, AD-23) et comparaison avec un joueur public, sans rien envoyer.

use releve::Releve;
use serde::Deserialize;
use serde_json::Value;
use time::{Date, Duration, Month};

use crate::abrege;
use crate::reseau::Serveur;

const SCHEMA_VERSION: u64 = 1;
const FORMULA_VERSION: u64 = 1;
const PERIOD_DAYS: u64 = 30;
const NB_CASES: usize = 47;
/// `$defs/count` dans `contracts/histogramme.v1.schema.json`.
const MAX_COUNT: u64 = 9_007_199_254_740_991;
/// Plafond serveur par (jour, outil) (`web/modules/score.ts`).
const MAX_TOKENS_JOUR: u128 = 1_000_000_000_000_000;

const DIVISIONS: [&str; 7] = [
    "The Falcon",
    "Apex",
    "Diamond",
    "Platinum",
    "Gold",
    "Silver",
    "Bronze",
];
const LIMITES: [u128; 5] = [5, 15, 35, 65, 100];

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Formule {
    pub version: u64,
    pub quota: u64,
    pub divisor: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Case {
    pub min: u64,
    pub count: u64,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct HistogrammeBrut {
    schema_version: u64,
    generated_at: String,
    period_days: u64,
    formula: Formule,
    players: u64,
    bins: Vec<Case>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Histogramme {
    pub jour: Date,
    pub formule: Formule,
    pub players: u64,
    pub bins: Vec<Case>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ProfilPublic {
    Classe(u128),
    Open,
    SansDonnees,
}

/// Pseudo GitHub : 1 à 39 caractères ASCII alphanumériques ou tirets simples,
/// sans tiret en début ni en fin. Le site donne aussi `github_<id>` à un joueur
/// dont un autre a repris le pseudo (`web/modules/auth.ts`).
pub(crate) fn pseudo_valide(pseudo: &str) -> bool {
    if let Some(id) = pseudo.strip_prefix("github_") {
        return (1..=20).contains(&id.len()) && id.bytes().all(|c| c.is_ascii_digit());
    }
    (1..=39).contains(&pseudo.len())
        && pseudo
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-')
        && !pseudo.starts_with('-')
        && !pseudo.ends_with('-')
        && !pseudo.contains("--")
}

/// Retire un `@` en tête au plus, puis valide strictement le pseudo.
pub(crate) fn normaliser_pseudo(brut: &str) -> Result<&str, String> {
    let pseudo = brut.strip_prefix('@').unwrap_or(brut);
    if pseudo_valide(pseudo) {
        Ok(pseudo)
    } else {
        Err(
            "Invalid handle. Use letters, digits, and single hyphens (1 to 39 characters)."
                .to_owned(),
        )
    }
}

/// `AAAA-MM-JJTHH:MM:SSZ` strict, date et heure réelles (>= 2000).
fn date_histogramme(texte: &str) -> Option<Date> {
    let b = texte.as_bytes();
    if b.len() != 20
        || b[4] != b'-'
        || b[7] != b'-'
        || b[10] != b'T'
        || b[13] != b':'
        || b[16] != b':'
        || b[19] != b'Z'
    {
        return None;
    }
    let date = date_jour(&texte[..10])?;
    let heure = deux_chiffres(&texte[11..13])?;
    let minute = deux_chiffres(&texte[14..16])?;
    let seconde = deux_chiffres(&texte[17..19])?;
    (heure <= 23 && minute <= 59 && seconde <= 59).then_some(date)
}

fn deux_chiffres(s: &str) -> Option<u8> {
    (s.len() == 2 && s.bytes().all(|c| c.is_ascii_digit()))
        .then(|| s.parse().ok())
        .flatten()
}

fn date_jour(s: &str) -> Option<Date> {
    let b = s.as_bytes();
    if b.len() != 10
        || b[4] != b'-'
        || b[7] != b'-'
        || !b[..4].iter().all(u8::is_ascii_digit)
        || !b[5..7].iter().all(u8::is_ascii_digit)
        || !b[8..10].iter().all(u8::is_ascii_digit)
    {
        return None;
    }
    let annee: i32 = s[..4].parse().ok()?;
    if annee < 2000 {
        return None;
    }
    let mois = Month::try_from(s[5..7].parse::<u8>().ok()?).ok()?;
    let jour: u8 = s[8..10].parse().ok()?;
    Date::from_calendar_date(annee, mois, jour).ok()
}

/// Valide le corps de `GET /api/v1/histogram` contre `contracts/histogramme.v1.schema.json`.
/// N'affiche jamais aucun texte venu du serveur.
pub(crate) fn lire_histogramme(corps: &[u8]) -> Result<Histogramme, String> {
    let valeur: Value = serde_json::from_slice(corps)
        .map_err(|_| "Unexpected response from the server. Run maxxer update, then try again.")?;
    let Some(objet) = valeur.as_object() else {
        return Err(
            "Unexpected response from the server. Run maxxer update, then try again.".to_owned(),
        );
    };
    if let Some(v) = objet.get("schema_version").and_then(Value::as_u64)
        && v != SCHEMA_VERSION
    {
        return Err(
            "This copy of maxxer does not support this ranking format. Run maxxer update."
                .to_owned(),
        );
    }
    if let Some(v) = objet
        .get("formula")
        .and_then(|f| f.get("version"))
        .and_then(Value::as_u64)
        && v != FORMULA_VERSION
    {
        return Err(
            "This copy of maxxer does not support the server's scoring formula. Run maxxer update."
                .to_owned(),
        );
    }
    let brut: HistogrammeBrut = serde_json::from_value(valeur)
        .map_err(|_| "Unexpected response from the server. Run maxxer update, then try again.")?;
    let jour = date_histogramme(&brut.generated_at).ok_or_else(|| {
        "Unexpected response from the server. Run maxxer update, then try again.".to_owned()
    })?;
    if brut.schema_version != SCHEMA_VERSION
        || brut.period_days != PERIOD_DAYS
        || brut.formula.version != FORMULA_VERSION
        || brut.formula.quota == 0
        || brut.formula.quota > MAX_COUNT
        || brut.formula.divisor == 0
        || brut.formula.divisor > MAX_COUNT
        || brut.players > MAX_COUNT
        || brut.bins.len() != NB_CASES
        || brut.bins[0].min != 0
    {
        return Err(
            "Unexpected response from the server. Run maxxer update, then try again.".to_owned(),
        );
    }
    let mut somme = 0u64;
    for (i, case) in brut.bins.iter().enumerate() {
        if case.min > MAX_COUNT || case.count > MAX_COUNT {
            return Err(
                "Unexpected response from the server. Run maxxer update, then try again."
                    .to_owned(),
            );
        }
        if i > 0 && case.min <= brut.bins[i - 1].min {
            return Err(
                "Unexpected response from the server. Run maxxer update, then try again."
                    .to_owned(),
            );
        }
        somme = somme.checked_add(case.count).ok_or_else(|| {
            "Unexpected response from the server. Run maxxer update, then try again.".to_owned()
        })?;
    }
    if somme != brut.players {
        return Err(
            "Unexpected response from the server. Run maxxer update, then try again.".to_owned(),
        );
    }
    Ok(Histogramme {
        jour,
        formule: brut.formula,
        players: brut.players,
        bins: brut.bins,
    })
}

/// Valide le corps de `GET /u/{handle}/data`. Aucun texte du serveur n'est affiché.
pub(crate) fn lire_profil(corps: &[u8], pseudo_demande: &str) -> Result<ProfilPublic, String> {
    let invalide =
        || "Unexpected response from the server. Run maxxer update, then try again.".to_owned();
    let valeur: Value = serde_json::from_slice(corps).map_err(|_| invalide())?;
    let objet = valeur.as_object().ok_or_else(invalide)?;

    let pseudo = objet
        .get("pseudo")
        .and_then(Value::as_str)
        .ok_or_else(invalide)?;
    if !pseudo_valide(pseudo) || !pseudo.eq_ignore_ascii_case(pseudo_demande) {
        return Err(invalide());
    }
    let install = match objet.get("install") {
        None => false,
        Some(Value::Bool(b)) => *b,
        Some(_) => return Err(invalide()),
    };
    let etat = match objet.get("found").ok_or_else(invalide)? {
        Value::Null => None,
        Value::Object(f) => {
            let genre = f
                .get("standing")
                .and_then(Value::as_object)
                .and_then(|s| s.get("kind"))
                .and_then(Value::as_str)
                .ok_or_else(invalide)?;
            if !matches!(genre, "ranked" | "open" | "unranked") {
                return Err(invalide());
            }
            Some(genre)
        }
        _ => return Err(invalide()),
    };
    let jours = objet
        .get("days")
        .and_then(Value::as_array)
        .ok_or_else(invalide)?;
    if jours.len() != PERIOD_DAYS as usize {
        return Err(invalide());
    }
    let mut total = 0u128;
    for j in jours {
        let n = j.as_u64().ok_or_else(invalide)?;
        if n > MAX_COUNT {
            return Err(invalide());
        }
        total += u128::from(n);
    }
    if etat == Some("open") {
        return Ok(ProfilPublic::Open);
    }
    if install || etat.is_none() || total == 0 {
        return Ok(ProfilPublic::SansDonnees);
    }
    Ok(ProfilPublic::Classe(total))
}

/// Tokens pilotés d'un relevé `(jour, outil)`, même formule que `web/modules/score.ts`.
pub(crate) fn tokens_pilotes_releve(releve: &Releve, formule: &Formule) -> u128 {
    let brut: u128 = releve
        .models
        .iter()
        .map(|m| {
            u128::from(m.input_tokens)
                + u128::from(m.output_tokens)
                + u128::from(m.cache_write_tokens)
        })
        .sum::<u128>()
        .min(MAX_TOKENS_JOUR);
    let franchise = u128::from(releve.human_messages) * u128::from(formule.quota);
    brut.min(franchise) + brut.saturating_sub(franchise) / u128::from(formule.divisor)
}

/// Somme des tokens pilotés locaux sur `[J - 29, J]` UTC, et présence d'activité.
pub(crate) fn total_local(releves: &[Releve], jour_fin: Date, formule: &Formule) -> (u128, bool) {
    let Some(jour_debut) = jour_fin.checked_sub(Duration::days((PERIOD_DAYS - 1) as i64)) else {
        return (0, false);
    };
    let mut total = 0u128;
    let mut actif = false;
    for r in releves {
        let Some(jour) = date_jour(r.day.as_str()) else {
            continue;
        };
        if jour < jour_debut || jour > jour_fin {
            continue;
        }
        let brut_present = r
            .models
            .iter()
            .any(|m| m.input_tokens > 0 || m.output_tokens > 0 || m.cache_write_tokens > 0);
        if brut_present || r.human_messages > 0 {
            actif = true;
        }
        total += tokens_pilotes_releve(r, formule);
    }
    (total, actif)
}

/// Rang estimé : 1 + somme des `count` des cases strictement au-dessus de celle
/// du visiteur (`contracts/histogramme.v1.schema.json`).
pub(crate) fn rang_estime(total: u128, bins: &[Case]) -> u64 {
    let idx = bins
        .partition_point(|b| u128::from(b.min) <= total)
        .saturating_sub(1);
    let devant: u64 = bins
        .get(idx + 1..)
        .into_iter()
        .flatten()
        .map(|b| b.count)
        .sum();
    1 + devant
}

/// Pourcentage affiché (`web/modules/share.ts` : `Math.max(1, Math.ceil(100 * rank / of))`).
pub(crate) fn pourcentage(rang: u64, total: u64) -> u64 {
    ((u128::from(rang) * 100).div_ceil(u128::from(total)) as u64).max(1)
}

fn places_apex(total: u64) -> u64 {
    if total < 2 {
        0
    } else {
        total.div_ceil(5).min(4).max((total / 100).min(10))
    }
}

/// Division et niveau (`web/modules/snapshots.ts` et `web/components/divisions.ts`).
pub(crate) fn division(rang: u64, total: u64) -> String {
    let titre = u64::from(total > 0);
    let mut fins = [0u64; 8];
    fins[1] = titre;
    fins[2] = titre + places_apex(total);
    for (i, &limite) in LIMITES.iter().enumerate() {
        let seuil = (u128::from(total) * limite).div_ceil(100) as u64;
        // Sous 100 classés, chaque division garde au moins une place, depuis le haut.
        let plancher = fins[i + 2] + u64::from(total < 100);
        fins[i + 3] = fins[i + 2].max(plancher.min(total)).max(seuil);
    }
    for (i, nom) in DIVISIONS.iter().enumerate() {
        let debut = fins[i] + 1;
        let fin = fins[i + 1];
        if rang >= debut && rang <= fin {
            if i < 2 || fin.saturating_sub(debut) < 5 {
                return (*nom).to_owned();
            }
            let nombre = u128::from(fin - debut + 1);
            let un = u128::from(debut - 1) + nombre / 3;
            let deux = u128::from(debut - 1) + (2 * nombre) / 3;
            let niveau = if u128::from(rang) <= un {
                "I"
            } else if u128::from(rang) <= deux {
                "II"
            } else {
                "III"
            };
            return format!("{nom} {niveau}");
        }
    }
    DIVISIONS[DIVISIONS.len() - 1].to_owned()
}

/// `1234` -> `1,234`.
fn entier(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// Déduit de l'état local (lecture seule, sans trousseau) si cet ordinateur a
/// déjà envoyé un relevé accepté au serveur configuré.
fn deja_envoye(serveur_url: &str) -> bool {
    let Some(dossier) = crate::etat::dossier_donnees() else {
        return false;
    };
    let Ok(etat) = crate::etat::lire_etat(&dossier) else {
        return false;
    };
    if etat.serveur.as_deref().is_some_and(|s| s != serveur_url) {
        return false;
    }
    if etat.next_seq > 1 {
        return matches!(
            std::fs::metadata(dossier.join("outbox/1.json")),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound
        );
    }
    crate::file::dernier_accepte(&dossier).is_some()
}

/// Le pseudo demandé est-il celui du compte connecté sur cet ordinateur ?
fn est_moi(pseudo: &str, serveur_url: &str) -> bool {
    crate::etat::dossier_donnees()
        .and_then(|d| crate::etat::lire_etat(&d).ok())
        .filter(|e| e.serveur.as_deref() == Some(serveur_url))
        .and_then(|e| e.pseudo)
        .is_some_and(|p| p.eq_ignore_ascii_case(pseudo))
}

/// Point d'entrée de `maxxer rank [handle]`.
pub(crate) fn executer(cible: Option<&str>, relire: bool) -> Result<(), String> {
    let pseudo = match cible {
        Some(brut) => Some(normaliser_pseudo(brut)?),
        None => None,
    };
    let serveur = Serveur::configure()?;
    let reponse = crate::anime::avec("Loading rankings", || serveur.get("/api/v1/histogram"))?;
    if reponse.statut != 200 {
        return Err(format!(
            "Could not load the public ranking distribution (HTTP {}).",
            reponse.statut
        ));
    }
    let hist = lire_histogramme(&reponse.corps)?;
    let garde = crate::etat::dossier_donnees()
        .filter(|_| !relire)
        .and_then(|d| crate::cache::lire(&d));
    let releves = if let Some((releves, minutes)) = garde {
        eprintln!(
            "Using your last sync, {}. Run maxxer rank --fresh to count again.",
            match minutes {
                0 => "just now".to_owned(),
                1 => "1 minute ago".to_owned(),
                n => format!("{n} minutes ago"),
            }
        );
        releves
    } else {
        crate::lire_releves(true, false).0.unwrap_or_default()
    };
    let (local, actif) = total_local(&releves, hist.jour, &hist.formule);
    let inscrit = deja_envoye(serveur.adresse());
    let etape = if inscrit {
        "Next step: run maxxer sync to update your rank."
    } else {
        "Next step: run maxxer login to claim your spot."
    };

    let mut deja_dit_vide = false;
    // Se comparer à soi-même n'a pas de sens : le site ne compte que depuis l'inscription.
    let moi = pseudo.filter(|p| est_moi(p, serveur.adresse()));
    if let Some(pseudo) = moi {
        println!("@{pseudo} is you. See your rank: {}/me", serveur.adresse());
    } else if let Some(pseudo) = pseudo {
        let rep = crate::anime::avec("Loading profile", || {
            serveur.get(&format!("/u/{pseudo}/data"))
        })?;
        match rep.statut {
            200 => match lire_profil(&rep.corps, pseudo)? {
                ProfilPublic::Open => {
                    println!("@{pseudo} is on the Open board and is not ranked.");
                }
                ProfilPublic::SansDonnees => {
                    println!("@{pseudo} has no ranked data in the last 30 days.");
                }
                ProfilPublic::Classe(cible) if !actif => {
                    let _ = cible;
                    println!("No local usage found in the last 30 days to compare with @{pseudo}.");
                    deja_dit_vide = true;
                }
                ProfilPublic::Classe(cible) if local > cible => {
                    crate::anime::duel(local, pseudo, cible);
                    let ecart = local - cible;
                    println!(
                        "You beat @{pseudo} by {} piloted {}.",
                        abrege(ecart),
                        if ecart == 1 { "token" } else { "tokens" }
                    );
                }
                ProfilPublic::Classe(cible) if local < cible => {
                    crate::anime::duel(local, pseudo, cible);
                    let ecart = cible - local;
                    println!("{} behind @{pseudo}.", abrege(ecart));
                }
                ProfilPublic::Classe(_) => {
                    println!("Tied with @{pseudo} on piloted tokens.");
                }
            },
            404 => return Err(format!("No public profile found for @{pseudo}.")),
            s => return Err(format!("Could not load profile data (HTTP {s}).")),
        }
    }

    if !actif {
        if !deja_dit_vide {
            println!("No local usage found in the last 30 days.");
        }
        println!("Estimated from the last 30 days. Nothing was sent.");
        println!("{etape}");
        return Ok(());
    }

    if hist.players == 0 {
        println!("Piloted tokens: {}", abrege(local));
        println!("No ranked players on the leaderboard yet.");
        println!("Estimated from the last 30 days. Nothing was sent.");
        println!("{etape}");
        return Ok(());
    }

    let total_joueurs = if inscrit {
        hist.players
    } else {
        hist.players + 1
    };
    let rang = rang_estime(local, &hist.bins).min(total_joueurs);
    let top = pourcentage(rang, total_joueurs);
    let div = division(rang, total_joueurs);
    // Comme sur le site, « Top % » ne dit rien sous 100 classés, ni en bas du classement.
    let top = if top <= 50 && total_joueurs >= 100 {
        format!("Top {top}%, ")
    } else {
        String::new()
    };
    println!(
        "Estimated rank: #{} of {} ({top}{div})",
        entier(rang),
        entier(total_joueurs)
    );
    println!("Piloted tokens: {}", abrege(local));
    println!("Estimated from the last 30 days. The same days count when you sign up.");
    println!("Nothing was sent.");
    println!("{etape}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use releve::{Jour, Modele, Outil, UsageModele};
    use serde_json::json;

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

    fn histo_json(counts: &[(u64, u64)]) -> Vec<u8> {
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
            "generated_at": "2026-11-21T12:00:00Z",
            "period_days": 30,
            "formula": { "version": 1, "quota": 200_000, "divisor": 10 },
            "players": players,
            "bins": bins,
        })
        .to_string()
        .into_bytes()
    }

    #[test]
    fn validation_pseudo_stricte() {
        assert_eq!(normaliser_pseudo("kevin").unwrap(), "kevin");
        assert_eq!(normaliser_pseudo("@Kevin-1").unwrap(), "Kevin-1");
        assert_eq!(normaliser_pseudo("github_42").unwrap(), "github_42");
        for mauvais in [
            "",
            "@",
            "github_",
            "github_4a",
            "a_b",
            "@@kevin",
            "-kevin",
            "kevin-",
            "a--b",
            "../admin",
            "kevin?x=1",
            "kevin#x",
            "kevin/data",
            "kevin\n",
            "kevin space",
            "é",
            &"a".repeat(40),
        ] {
            assert!(normaliser_pseudo(mauvais).is_err(), "{mauvais:?}");
        }
    }

    #[test]
    fn formule_pilote_identique_au_serveur() {
        let formule = Formule {
            version: 1,
            quota: 200_000,
            divisor: 10,
        };
        let releve = |jour: &str, outil: Outil, humains: u32, modeles: &[UsageModele]| {
            let mut r = Releve::vide(Jour::try_from(jour).unwrap(), outil, 1);
            r.human_messages = humains;
            r.models = modeles.to_vec();
            r
        };
        let m = |nom: &str, i: u64, o: u64, cr: u64, cw: u64, reas: u64| UsageModele {
            model: Modele::try_from(nom).unwrap(),
            input_tokens: i,
            output_tokens: o,
            cache_read_tokens: cr,
            cache_write_tokens: cw,
            reasoning_tokens: reas,
            assistant_messages: 1,
        };

        // Vecteurs comparés aux valeurs produites par `web/modules/score.ts` (`recompute`).
        // 1. Sous la franchise (1 msg, 150k brut, cache_read et reasoning ignorés) -> 150_000.
        let r1 = releve(
            "2026-11-21",
            Outil::ClaudeCode,
            1,
            &[m(
                "claude-opus-4-5",
                100_000,
                30_000,
                9_000_000,
                20_000,
                50_000,
            )],
        );
        assert_eq!(tokens_pilotes_releve(&r1, &formule), 150_000);

        // 2. Au-dessus de la franchise (1 msg, 250_009 brut) -> 200_000 + floor(50_009 / 10) = 205_000.
        let r2 = releve(
            "2026-11-21",
            Outil::Codex,
            1,
            &[m("gpt-5-codex", 200_000, 50_009, 500_000, 0, 40_000)],
        );
        assert_eq!(tokens_pilotes_releve(&r2, &formule), 205_000);

        // 3. Agent sans message humain (0 msg, 1_000_000 brut) -> 100_000.
        let r3 = releve(
            "2026-11-20",
            Outil::Cursor,
            0,
            &[m(
                "claude-sonnet-4-5",
                700_000,
                200_000,
                1_000_000,
                100_000,
                0,
            )],
        );
        assert_eq!(tokens_pilotes_releve(&r3, &formule), 100_000);

        // 4. Plafond 10^15 par (jour, outil) : 2 modèles sommant au-delà de 10^15, 0 msg -> 10^14.
        let r4 = releve(
            "2026-11-19",
            Outil::ClaudeCode,
            0,
            &[
                m("m1", 800_000_000_000_000, 0, 0, 0, 0),
                m("m2", 800_000_000_000_000, 0, 0, 0, 0),
            ],
        );
        assert_eq!(tokens_pilotes_releve(&r4, &formule), 100_000_000_000_000);

        // Fenêtre 30 jours [2026-10-23, 2026-11-21] : J-29 inclus, J-30 et J+1 exclus.
        let j_29 = releve(
            "2026-10-23",
            Outil::ClaudeCode,
            1,
            &[m("m", 10_000, 0, 0, 0, 0)],
        );
        let j_30 = releve(
            "2026-10-22",
            Outil::ClaudeCode,
            1,
            &[m("m", 99_000, 0, 0, 0, 0)],
        );
        let j_plus_1 = releve(
            "2026-11-22",
            Outil::ClaudeCode,
            1,
            &[m("m", 88_000, 0, 0, 0, 0)],
        );
        let (total, actif) = total_local(
            &[r1, r2, r3, j_29, j_30, j_plus_1],
            date_jour("2026-11-21").unwrap(),
            &formule,
        );
        assert!(actif);
        assert_eq!(total, 150_000 + 205_000 + 100_000 + 10_000);
    }

    #[test]
    fn divisions_et_niveaux_identiques_au_site() {
        // Total = 100 : Falcon #1, Apex #2..#5 (4), Diamond #6..#5 (vide), Platinum #6..#15 (10: I=6..8, II=9..11, III=12..15)
        assert_eq!(division(1, 100), "The Falcon");
        assert_eq!(division(2, 100), "Apex");
        assert_eq!(division(5, 100), "Apex");
        assert_eq!(division(6, 100), "Platinum I");
        assert_eq!(division(8, 100), "Platinum I");
        assert_eq!(division(9, 100), "Platinum II");
        assert_eq!(division(11, 100), "Platinum II");
        assert_eq!(division(12, 100), "Platinum III");
        assert_eq!(division(15, 100), "Platinum III");
        assert_eq!(division(16, 100), "Gold I");
        assert_eq!(division(35, 100), "Gold III");
        assert_eq!(division(36, 100), "Silver I");
        assert_eq!(division(65, 100), "Silver III");
        assert_eq!(division(66, 100), "Bronze I");
        assert_eq!(division(100, 100), "Bronze III");

        // Total = 500 : Falcon #1, Apex #2..#6 (5 seats), Diamond #7..#25 (19: I=7..12, II=13..18, III=19..25)
        assert_eq!(division(1, 500), "The Falcon");
        assert_eq!(division(6, 500), "Apex");
        assert_eq!(division(7, 500), "Diamond I");
        assert_eq!(division(13, 500), "Diamond II");
        assert_eq!(division(19, 500), "Diamond III");

        // Petit tableau (total = 2) : Falcon #1, Apex #2.
        assert_eq!(division(1, 2), "The Falcon");
        assert_eq!(division(2, 2), "Apex");

        // Total = 4 : #3 Diamond, #4 Platinum. Total = 20 : Apex #2..#5, puis une place chacun.
        assert_eq!(division(3, 4), "Diamond");
        assert_eq!(division(4, 4), "Platinum");
        assert_eq!(division(6, 20), "Diamond");
        assert_eq!(division(7, 20), "Platinum");
        assert_eq!(division(8, 20), "Gold");
        assert_eq!(division(9, 20), "Silver");

        // Pourcentage identique à `rankedCard`.
        assert_eq!(pourcentage(1, 1000), 1);
        assert_eq!(pourcentage(12, 501), 3);
        assert_eq!(pourcentage(501, 501), 100);
    }

    #[test]
    fn rang_estime_et_validation_histogramme() {
        let hist = lire_histogramme(&histo_json(&[(100, 5), (200, 3), (500, 2)])).unwrap();
        assert_eq!(hist.players, 10);
        // Case 200 (borne incluse) : seuls les 2 de la case 500 sont au-dessus -> rang #3.
        assert_eq!(rang_estime(200, &hist.bins), 3);
        assert_eq!(rang_estime(499, &hist.bins), 3);
        // Case 500 : personne au-dessus -> rang #1.
        assert_eq!(rang_estime(500, &hist.bins), 1);
        // Case 0 : tous les 10 au-dessus -> rang #11.
        assert_eq!(rang_estime(0, &hist.bins), 11);
        // Histogramme vide : jamais de panique.
        assert_eq!(rang_estime(100, &[]), 1);

        // Versions inconnues.
        let v2 = json!({ "schema_version": 2, "extra": "ignored" })
            .to_string()
            .into_bytes();
        assert!(lire_histogramme(&v2).unwrap_err().contains("maxxer update"));

        let f2 = json!({
            "schema_version": 1,
            "formula": { "version": 2, "quota": 1, "divisor": 1 }
        })
        .to_string()
        .into_bytes();
        assert!(lire_histogramme(&f2).unwrap_err().contains("maxxer update"));

        // Date impossible (30 février).
        let mut mauvais: Value = serde_json::from_slice(&histo_json(&[])).unwrap();
        mauvais["generated_at"] = json!("2026-02-30T00:00:00Z");
        assert!(lire_histogramme(&mauvais.to_string().into_bytes()).is_err());

        // Somme incohérente avec `players`.
        let mut mauvais: Value = serde_json::from_slice(&histo_json(&[(100, 2)])).unwrap();
        mauvais["players"] = json!(5);
        assert!(lire_histogramme(&mauvais.to_string().into_bytes()).is_err());
    }

    #[test]
    fn validation_profil_public() {
        let days = vec![10_000u64; 30];
        let valide = json!({
            "pseudo": "Kevin",
            "install": false,
            "found": { "standing": { "kind": "ranked" } },
            "days": days,
            "extra_field": "ok"
        })
        .to_string()
        .into_bytes();
        assert_eq!(
            lire_profil(&valide, "kevin").unwrap(),
            ProfilPublic::Classe(300_000)
        );

        let open = json!({
            "pseudo": "kevin",
            "found": { "standing": { "kind": "open" } },
            "days": vec![500u64; 30]
        })
        .to_string()
        .into_bytes();
        assert_eq!(lire_profil(&open, "kevin").unwrap(), ProfilPublic::Open);

        // Pseudo différent ou injecté : refusé.
        let autre = json!({
            "pseudo": "other",
            "found": { "standing": { "kind": "ranked" } },
            "days": vec![0u64; 30]
        })
        .to_string()
        .into_bytes();
        assert!(lire_profil(&autre, "kevin").is_err());

        // Mauvais nombre de jours ou nombre négatif : refusé.
        let court = json!({
            "pseudo": "kevin",
            "found": { "standing": { "kind": "ranked" } },
            "days": [1, 2, 3]
        })
        .to_string()
        .into_bytes();
        assert!(lire_profil(&court, "kevin").is_err());
    }
}
